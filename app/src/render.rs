//! Draws the measurement view for one eye with a single full-screen shader pass.
//!
//! Each pixel's direction comes from the eye's raw projection tangents, rotated into head space
//! by the eye-to-head transform, so the indicator sits at its true angle from straight ahead
//! even on canted displays. Everything is at infinity and head-locked: no poses needed.
//! Menus replace the measurement view with a text panel straight ahead.

use glow::HasContext;
use serde::{Deserialize, Serialize};

use crate::fov::{AZIMUTHS, POINT_COUNT};
use crate::openvr::Matrix34;
use crate::text;

const VERTEX: &str = r#"#version 330 core
out vec2 vUv;
void main() {
    // Full-screen triangle.
    vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
    vUv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAGMENT: &str = r#"#version 330 core
in vec2 vUv;
out vec4 outColor;
uniform vec4 uTan;      // left, right, top, bottom (OpenVR GetProjectionRaw)
uniform sampler2D uText;
uniform int uContent;   // 0 measurement, 1 text panel
uniform float uIndicator; // 1: this eye sees the flashing indicator
uniform vec2 uPanel;    // half extents of the text panel, as tangents
uniform mat3 uEyeRot;   // eye to head rotation
uniform float uAngle;
uniform float uAzimuth;
uniform float uActive;
uniform float uTime;
uniform float uValues[16];
uniform float uAzimuths[16];
uniform vec3 uFg;
uniform vec3 uBg;

vec2 azimuthDir(float deg) {
    float a = radians(deg);
    return vec2(sin(a), cos(a));
}

// Angular distance (deg) of d from the great circle through forward and azimuth t.
float offLine(vec3 d, vec2 t) {
    vec3 n = normalize(cross(vec3(0.0, 0.0, -1.0), vec3(t, 0.0)));
    return degrees(asin(clamp(abs(dot(d, n)), 0.0, 1.0)));
}

void main() {
    // Same mapping GetProjectionMatrix uses for OpenGL: top row of the image is uTan.w.
    vec3 eyeDir = vec3(mix(uTan.x, uTan.y, vUv.x), mix(uTan.z, uTan.w, vUv.y), -1.0);
    vec3 d = normalize(uEyeRot * eyeDir);
    float theta = degrees(acos(clamp(-d.z, -1.0, 1.0)));
    float a = 0.0;

    if (uContent == 1) {
        // Flat panel at infinity straight ahead; the mask's top row is the panel's top.
        if (d.z < 0.0) {
            vec2 p = d.xy / -d.z / uPanel;
            if (all(lessThanEqual(abs(p), vec2(1.0)))) a = texture(uText, vec2(p.x, -p.y) * 0.5 + 0.5).r;
        }
        outColor = vec4(mix(uBg, uFg, a), 1.0);
        return;
    }

    // Center marker: dot plus ring, marking straight ahead.
    a = max(a, 1.0 - smoothstep(0.25, 0.35, theta));
    a = max(a, 1.0 - smoothstep(0.06, 0.1, abs(theta - 1.2)));

    // Short bars near the center for every registered point.
    for (int i = 0; i < 16; i++) {
        if (uValues[i] >= 0.0) {
            vec2 t = azimuthDir(uAzimuths[i]);
            if (dot(d.xy, t) > 0.0 && theta > 2.0 && theta < 5.0 && offLine(d, t) < 0.15) a = max(a, 0.6);
        }
    }

    if (uActive > 0.5) {
        vec2 t = azimuthDir(uAzimuth);
        bool sameSide = dot(d.xy, t) > 0.0;
        float off = offLine(d, t);
        // Short beam showing the indicator's direction; short so it gives no cue to its angle.
        if (sameSide && theta > 1.6 && theta < min(10.0, uAngle) && off < 0.08) a = max(a, 0.8);
        // Flashing indicator: its inner edge is exactly the current angle, and it extends
        // outward only, so seeing any of it means that angle is visible. Kept narrow (±0.75°
        // across) so its sides cannot stay visible past an edge that curves outward nearby.
        // 1 s cycle: off 0.4 s, then on 0.6 s (on 50% longer than off).
        float flash = step(0.4, fract(uTime));
        if (uIndicator > 0.5 && sameSide && theta >= uAngle && off < 0.75) a = max(a, flash);
    }

    outColor = vec4(mix(uBg, uFg, a), 1.0);
}
"#;

/// Background brightness; the foreground takes the contrasting extreme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Background {
    White,
    Gray,
    DarkGray,
    #[default]
    Black,
}

impl Background {
    pub const ALL: [Background; 4] = [
        Background::White,
        Background::Gray,
        Background::DarkGray,
        Background::Black,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Background::White => "White",
            Background::Gray => "Gray",
            Background::DarkGray => "Dark gray",
            Background::Black => "Black",
        }
    }

    /// Next (or previous, for a negative step) brightness, wrapping around.
    pub fn cycled(self, step: i32) -> Self {
        let i = Self::ALL.iter().position(|&b| b == self).unwrap_or(0) as i32;
        Self::ALL[(i + step).rem_euclid(Self::ALL.len() as i32) as usize]
    }

    /// Background and foreground RGB.
    fn colors(self) -> ([f32; 3], [f32; 3]) {
        match self {
            Background::White => ([1.0; 3], [0.0; 3]),
            // Black on mid gray contrasts more than white does.
            Background::Gray => ([0.5; 3], [0.0; 3]),
            Background::DarkGray => ([0.2; 3], [1.0; 3]),
            Background::Black => ([0.0; 3], [1.0; 3]),
        }
    }
}

/// What one eye shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    /// Center marker, registered-point bars, the direction beam and (see `View::indicator`)
    /// the flashing indicator.
    Measurement = 0,
    /// The text panel (last `set_text`).
    Text = 1,
}

/// What the shader draws this frame.
pub struct View<'a> {
    /// Current indicator angle and direction; None when no point is being measured.
    pub active: Option<(f32, f32)>,
    /// Registered angles; negative = not set.
    pub values: &'a [f32; POINT_COUNT],
    pub time: f32,
    pub background: Background,
    pub content: Content,
    /// Whether this eye sees the flashing indicator: only the measured eye does.
    pub indicator: bool,
}

pub struct EyeTarget {
    pub texture: glow::Texture,
    framebuffer: glow::Framebuffer,
    tan: [f32; 4],
    rotation: [f32; 9],
}

pub struct Renderer {
    program: glow::Program,
    vao: glow::VertexArray,
    text: glow::Texture,
    pub width: i32,
    pub height: i32,
}

/// Half width of the text panel: tan 25°, so the panel spans 50° across.
const PANEL_HALF_WIDTH: f32 = 0.466;

impl Renderer {
    pub fn new(gl: &glow::Context, width: u32, height: u32) -> Result<Self, String> {
        unsafe {
            let program = gl.create_program()?;
            for (kind, src) in [
                (glow::VERTEX_SHADER, VERTEX),
                (glow::FRAGMENT_SHADER, FRAGMENT),
            ] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, src);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    return Err(gl.get_shader_info_log(shader));
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                return Err(gl.get_program_info_log(program));
            }
            let vao = gl.create_vertex_array()?;
            gl.use_program(Some(program));
            gl.uniform_1_f32_slice(
                gl.get_uniform_location(program, "uAzimuths").as_ref(),
                &AZIMUTHS,
            );
            gl.uniform_2_f32(
                gl.get_uniform_location(program, "uPanel").as_ref(),
                PANEL_HALF_WIDTH,
                PANEL_HALF_WIDTH * text::HEIGHT as f32 / text::WIDTH as f32,
            );
            let text = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(text));
            for (param, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, param, value as i32);
            }
            Ok(Renderer {
                program,
                vao,
                text,
                width: width as i32,
                height: height as i32,
            })
        }
    }

    /// Uploads a `text::rasterize` mask for the text panel.
    pub fn set_text(&self, gl: &glow::Context, mask: &[u8]) {
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.text));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R8 as i32,
                text::WIDTH,
                text::HEIGHT,
                0,
                glow::RED,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(mask)),
            );
        }
    }

    pub fn eye_target(
        &self,
        gl: &glow::Context,
        tan: [f32; 4],
        eye_to_head: &Matrix34,
    ) -> Result<EyeTarget, String> {
        let m = &eye_to_head.m;
        let rotation = [
            m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2],
        ];
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                self.width,
                self.height,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            let framebuffer = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return Err("eye framebuffer incomplete".into());
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            Ok(EyeTarget {
                texture,
                framebuffer,
                tan,
                rotation,
            })
        }
    }

    pub fn draw(&self, gl: &glow::Context, eye: &EyeTarget, view: &View) {
        let loc = |name: &str| unsafe { gl.get_uniform_location(self.program, name) };
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(eye.framebuffer));
            gl.viewport(0, 0, self.width, self.height);
            gl.use_program(Some(self.program));
            let [l, r, t, b] = eye.tan;
            gl.uniform_4_f32(loc("uTan").as_ref(), l, r, t, b);
            // OpenVR matrices are row-major.
            gl.uniform_matrix_3_f32_slice(loc("uEyeRot").as_ref(), true, &eye.rotation);
            let (angle, azimuth) = view.active.unwrap_or((0.0, 0.0));
            gl.uniform_1_f32(loc("uAngle").as_ref(), angle);
            gl.uniform_1_f32(loc("uAzimuth").as_ref(), azimuth);
            gl.uniform_1_f32(
                loc("uActive").as_ref(),
                if view.active.is_some() { 1.0 } else { 0.0 },
            );
            gl.uniform_1_f32(loc("uTime").as_ref(), view.time);
            gl.uniform_1_f32_slice(loc("uValues").as_ref(), view.values);
            let (bg, fg) = view.background.colors();
            gl.uniform_3_f32_slice(loc("uFg").as_ref(), &fg);
            gl.uniform_3_f32_slice(loc("uBg").as_ref(), &bg);
            gl.uniform_1_i32(loc("uContent").as_ref(), view.content as i32);
            gl.uniform_1_f32(
                loc("uIndicator").as_ref(),
                if view.indicator { 1.0 } else { 0.0 },
            );
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.text));
            gl.uniform_1_i32(loc("uText").as_ref(), 0);
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }

    /// Copies an eye image to the desktop window.
    pub fn mirror(
        &self,
        gl: &glow::Context,
        eye: &EyeTarget,
        window_width: i32,
        window_height: i32,
    ) {
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(eye.framebuffer));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.blit_framebuffer(
                0,
                0,
                self.width,
                self.height,
                0,
                0,
                window_width,
                window_height,
                glow::COLOR_BUFFER_BIT,
                glow::LINEAR,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
    }
}
