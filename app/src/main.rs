//! VR FOV: measures the field of view you see in a SteamVR headset.
//!
//! A keyboard-driven menu in the headset starts a session: straight-ahead FOV (look at the
//! center marker) followed by angular FOV (head still, look at the indicator), or
//! straight-ahead only. For each of 16 directions, move the flashing indicator out until it
//! disappears, back in until it is just visible, and confirm: the value is the last angle you
//! still see, so it never exceeds the visible area. Results go to `VR_FOV_<headset model>.json` next
//! to the executable in the WIMFOV format; the menu submits saved entries to the database.

mod fov;
mod frustum;
mod openvr;
mod render;
mod session;
mod store;
mod text;

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use glutin::config::ConfigTemplateBuilder;
use glutin::context::{
    ContextApi, ContextAttributesBuilder, GlProfile, PossiblyCurrentContext, Version,
};
use glutin::display::GetGlDisplay;
use glutin::prelude::*;
use glutin::surface::{Surface, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use fov::{AZIMUTHS, Eyes, Gaze, POINT_COUNT};
use frustum::{Frustum, theoretical_max};
use openvr::{Eye, OpenVr};
use render::{Content, EyeTarget, Renderer, View};
use session::{Confirmed, Session};
use store::{Config, Record, Status};
use text::{Line, Style};

/// Outcome of one submission attempt: record id and remote id or error.
type SubmitResult = (String, Result<Option<String>, String>);

const FORWARD_AND_ANGULAR: [Gaze; 2] = [Gaze::Fixed, Gaze::Follow];
const FORWARD_ONLY: [Gaze; 1] = [Gaze::Fixed];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuItem {
    MeasureBoth,
    MeasureForward,
    FastMeasure,
    Background,
    Submit,
    ResetSettings,
    OpenWebpage,
    Exit,
}

const MENU: [MenuItem; 8] = [
    MenuItem::MeasureBoth,
    MenuItem::MeasureForward,
    MenuItem::FastMeasure,
    MenuItem::Background,
    MenuItem::Submit,
    MenuItem::ResetSettings,
    MenuItem::OpenWebpage,
    MenuItem::Exit,
];

/// Saved sessions listed at once on the submit screen.
const SUBMIT_ROWS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Menu,
    /// Pick a saved session to send to the database.
    Submit,
    /// Instructions before each method of the session.
    Intro,
    Measuring,
}

struct Gfx {
    window: Window,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    gl: glow::Context,
    renderer: Renderer,
    eyes: [EyeTarget; 2],
    /// Text currently in the panel texture.
    shown_text: Vec<Line>,
}

struct App {
    vr: OpenVr,
    model: String,
    /// Optional renamed display name (from `vr_fov_config.json` alias or renamed results file).
    display_model: Option<String>,
    config: Config,
    /// This headset's results file and its sessions, oldest first.
    results_path: PathBuf,
    records: Vec<Record>,
    submit_tx: Sender<SubmitResult>,
    submit_rx: Receiver<SubmitResult>,
    /// Record id being sent, if any.
    sending: Option<String>,
    gfx: Option<Gfx>,
    started: Instant,
    modifiers: ModifiersState,
    screen: Screen,
    menu_index: usize,
    /// Selection on the submit screen, 0 = newest session.
    submit_index: usize,
    session: Option<Session>,
    status: String,
}

impl App {
    fn ipd_meters(&self) -> f32 {
        let l = self.vr.eye_to_head(Eye::Left).m;
        let r = self.vr.eye_to_head(Eye::Right).m;
        let d = [l[0][3] - r[0][3], l[1][3] - r[1][3], l[2][3] - r[2][3]];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
    }

    fn save_results(&mut self) {
        if let Err(e) = store::save_results(&self.results_path, &self.records) {
            self.status = format!("Could not save results: {e}");
            eprintln!("{}", self.status);
        }
    }

    fn save_config(&mut self) {
        if let Err(e) = store::save_config(&self.config) {
            self.status = format!("Could not save settings: {e}");
        }
    }

    /// Records newest first, as the submit screen lists them.
    fn newest_first(&self) -> impl Iterator<Item = &Record> {
        self.records.iter().rev()
    }

    fn submit_selected(&mut self) {
        let Some(record) = self.newest_first().nth(self.submit_index) else {
            return;
        };
        if store::SUBMIT_ENDPOINT.is_empty() {
            self.status = "Submitting is not set up yet: no database address configured".into();
            return;
        }
        if self.sending.is_some() {
            self.status = "Still sending the previous entry".into();
            return;
        }
        if record.submission.status == Status::Submitted {
            self.status = "This entry is already in the database".into();
            return;
        }
        let (id, payloads) = (record.id.clone(), record.payloads.clone());
        let upload_token = std::env::var("VR_FOV_UPLOAD_TOKEN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.config.upload_token.clone());
        self.sending = Some(id.clone());
        self.status = "Sending...".into();
        let tx = self.submit_tx.clone();
        std::thread::spawn(move || {
            let res = store::submit(
                store::SUBMIT_ENDPOINT,
                &id,
                &payloads,
                upload_token.as_deref(),
            );
            let _ = tx.send((id, res));
        });
    }

    fn apply_submissions(&mut self) {
        let mut changed = false;
        while let Ok((id, result)) = self.submit_rx.try_recv() {
            self.sending = None;
            let Some(record) = self.records.iter_mut().find(|r| r.id == id) else {
                continue;
            };
            let s = &mut record.submission;
            s.updated_at = Some(store::now_rfc3339());
            match result {
                Ok(remote_id) => {
                    s.status = Status::Submitted;
                    s.error = None;
                    s.remote_id = remote_id;
                    self.status = "Entry submitted".into();
                }
                Err(e) => {
                    s.status = Status::Failed;
                    self.status = format!("Submission failed: {e}");
                    s.error = Some(e);
                }
            }
            changed = true;
        }
        if changed {
            self.save_results();
        }
    }

    /// Saves a finished session: one entry per method, all at once.
    fn save_session(&mut self, points: usize, results: Vec<(Gaze, session::Values)>) {
        let left = Frustum::new(
            self.vr.projection_raw(Eye::Left),
            &self.vr.eye_to_head(Eye::Left),
        );
        let right = Frustum::new(
            self.vr.projection_raw(Eye::Right),
            &self.vr.eye_to_head(Eye::Right),
        );
        let max = theoretical_max(&left, &right);
        // A name given in the viewer or `vr_fov_config.json` sticks: new sessions use it too.
        let renamed = self.display_model.clone().or_else(|| {
            self.records
                .iter()
                .rev()
                .find(|r| r.reported_model.as_deref() == Some(self.model.as_str()))
                .and_then(|r| r.payloads.first())
                .map(|p| p.model.clone())
        });
        let mut summaries = Vec::new();
        for (gaze, values) in results {
            let mut record = Record::new(
                &values,
                gaze,
                points as u32,
                renamed.as_deref().unwrap_or(&self.model),
                self.ipd_meters(),
                Some(max.clone()),
            );
            record.reported_model = renamed.is_some().then(|| self.model.clone());
            let both = fov::combine(&values[0], &values[1]);
            summaries.push(format!(
                "{} H {}° V {}°",
                gaze.title(),
                both[1] + both[3],
                both[0] + both[2]
            ));
            self.records.push(record);
        }
        self.save_results();
        self.status = format!("Saved: {}", summaries.join("; "));
    }

    fn start_session(&mut self, methods: &'static [Gaze]) {
        self.session = Some(Session::new(methods, self.config.measure_points));
        self.status.clear();
        self.screen = Screen::Intro;
    }

    /// Leaves a session unfinished: nothing of it is saved.
    fn back_to_menu(&mut self) {
        if self.session.take().is_some() {
            self.status = "Measurement stopped; nothing saved".into();
        }
        self.screen = Screen::Menu;
    }

    fn activate(&mut self, item: MenuItem, event_loop: &ActiveEventLoop) {
        match item {
            MenuItem::MeasureBoth => self.start_session(&FORWARD_AND_ANGULAR),
            MenuItem::MeasureForward => self.start_session(&FORWARD_ONLY),
            MenuItem::FastMeasure => self.cycle_points(1),
            MenuItem::Background => self.cycle_background(1),
            MenuItem::Submit => {
                self.submit_index = 0;
                self.status.clear();
                self.screen = Screen::Submit;
            }
            MenuItem::ResetSettings => {
                // Reset in-VR preferences while preserving `modelAliases` and `uploadToken`
                // which cannot be re-entered inside the headset.
                let defaults = Config::default();
                self.config.background = defaults.background;
                self.config.measure_points = defaults.measure_points;
                self.save_config();
                self.status = "Settings reset to defaults".into();
            }
            MenuItem::OpenWebpage => {
                self.status = if store::WEBPAGE_URL.is_empty() {
                    "No webpage configured yet".into()
                } else if open_url(store::WEBPAGE_URL) {
                    "Opened in your browser; click this window to use the keyboard here again"
                        .into()
                } else {
                    format!("Could not open {}", store::WEBPAGE_URL)
                };
            }
            MenuItem::Exit => event_loop.exit(),
        }
    }

    fn cycle_background(&mut self, step: i32) {
        self.config.background = self.config.background.cycled(step);
        self.save_config();
    }

    fn cycle_points(&mut self, step: i32) {
        self.config.measure_points = self.config.measure_points.cycled(step);
        self.save_config();
    }

    fn on_key(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        if event.state != ElementState::Pressed {
            return;
        }
        let key = &event.logical_key;
        let named = |k: NamedKey| matches!(key, Key::Named(n) if *n == k);
        let enter = !event.repeat && (named(NamedKey::Enter) || named(NamedKey::Space));
        let escape = !event.repeat && named(NamedKey::Escape);
        let (up, down) = (named(NamedKey::ArrowUp), named(NamedKey::ArrowDown));
        match self.screen {
            Screen::Menu => {
                let n = MENU.len();
                if up {
                    self.menu_index = (self.menu_index + n - 1) % n;
                } else if down {
                    self.menu_index = (self.menu_index + 1) % n;
                } else if named(NamedKey::ArrowLeft) || named(NamedKey::ArrowRight) {
                    let step = if named(NamedKey::ArrowLeft) { -1 } else { 1 };
                    match MENU[self.menu_index] {
                        MenuItem::Background => self.cycle_background(step),
                        MenuItem::FastMeasure => self.cycle_points(step),
                        _ => {}
                    }
                } else if enter {
                    self.activate(MENU[self.menu_index], event_loop);
                }
            }
            Screen::Submit => {
                let n = self.records.len();
                if up && self.submit_index > 0 {
                    self.submit_index -= 1;
                } else if down && self.submit_index + 1 < n {
                    self.submit_index += 1;
                } else if enter {
                    self.submit_selected();
                } else if escape || named(NamedKey::Backspace) {
                    self.screen = Screen::Menu;
                }
            }
            Screen::Intro => {
                if enter {
                    self.screen = Screen::Measuring;
                } else if escape {
                    self.back_to_menu();
                } else if named(NamedKey::Backspace) || named(NamedKey::Delete) {
                    // Back into the previous eye or method, on its last point.
                    if let Some(session) = self.session.as_mut().filter(|s| s.can_undo()) {
                        session.undo();
                        self.screen = Screen::Measuring;
                    }
                }
            }
            Screen::Measuring => {
                if escape {
                    self.back_to_menu();
                    return;
                }
                let Some(session) = self.session.as_mut() else {
                    return;
                };
                let step = if self.modifiers.shift_key() { 5 } else { 1 };
                if up {
                    session.adjust(step);
                } else if down {
                    session.adjust(-step);
                } else if named(NamedKey::Backspace) || named(NamedKey::Delete) {
                    session.undo();
                } else if enter {
                    let points = session.points();
                    match session.confirm() {
                        Confirmed::Point => {}
                        // Each eye and method starts with its own instructions.
                        Confirmed::Phase | Confirmed::Method => self.screen = Screen::Intro,
                        Confirmed::Done(results) => {
                            self.session = None;
                            self.save_session(points, results);
                            self.screen = Screen::Menu;
                        }
                    }
                }
            }
        }
    }

    /// Text panel contents for the current screen; empty while measuring.
    fn panel(&self) -> Vec<Line> {
        let hint = |default: &str| {
            Line::new(
                Style::Hint,
                if self.status.is_empty() {
                    default
                } else {
                    &self.status
                },
            )
        };
        match self.screen {
            Screen::Measuring => Vec::new(),
            Screen::Menu => {
                let mut lines = vec![
                    Line::new(Style::Title, "VR FOV"),
                    Line::new(Style::Hint, self.headset()),
                ];
                for (i, item) in MENU.into_iter().enumerate() {
                    let label = match item {
                        MenuItem::MeasureBoth => "Measure straight-ahead and angular FOV".into(),
                        MenuItem::MeasureForward => "Measure straight-ahead FOV only".into(),
                        MenuItem::FastMeasure => {
                            format!(
                                "Points per eye: {}   (Left / Right)",
                                self.config.measure_points.name()
                            )
                        }
                        MenuItem::Background => format!(
                            "Background: {}   (Left / Right)",
                            self.config.background.name()
                        ),
                        MenuItem::Submit => "Submit an entry to the database".into(),
                        MenuItem::ResetSettings => "Reset all settings".into(),
                        MenuItem::OpenWebpage if store::WEBPAGE_URL.is_empty() => {
                            "Open webpage (not configured)".into()
                        }
                        MenuItem::OpenWebpage => "Open webpage".into(),
                        MenuItem::Exit => "Exit".into(),
                    };
                    let style = if i == self.menu_index {
                        Style::Selected
                    } else {
                        Style::Item
                    };
                    lines.push(Line::new(style, label));
                }
                lines.push(hint("Up / Down: choose    Enter: select"));
                lines
            }
            Screen::Submit => {
                let mut lines = vec![
                    Line::new(Style::Title, "Submit an entry"),
                    Line::new(
                        Style::Hint,
                        "Sends a saved session (both eyes and each eye) to the FOV database.",
                    ),
                ];
                if self.records.is_empty() {
                    lines.push(Line::new(
                        Style::Item,
                        "No saved sessions for this headset yet.",
                    ));
                }
                let first = self.submit_index.saturating_sub(SUBMIT_ROWS - 1);
                for (i, record) in self
                    .newest_first()
                    .enumerate()
                    .skip(first)
                    .take(SUBMIT_ROWS)
                {
                    let style = if i == self.submit_index {
                        Style::Selected
                    } else {
                        Style::Item
                    };
                    lines.push(Line::new(style, entry_label(record)));
                }
                lines.push(hint("Up / Down: choose    Enter: submit    Esc: back"));
                lines
            }
            Screen::Intro => {
                let Some(session) = &self.session else {
                    return Vec::new();
                };
                let gaze = session.gaze();
                let title = match session.method_number() {
                    (_, 1) => gaze.title().to_owned(),
                    (i, n) => format!("{} ({i} of {n})", gaze.title()),
                };
                let mut lines = vec![Line::new(Style::Title, title)];
                if session.at_method_start() {
                    lines.extend(gaze.instructions().map(|s| Line::new(Style::Item, s)));
                    lines.extend([
                        Line::new(
                            Style::Item,
                            "Move the bar out (Up, Shift: 5°) until it disappears,",
                        ),
                        Line::new(
                            Style::Item,
                            "then in (Down) until you just see it: press Enter.",
                        ),
                    ]);
                }
                let eye = match session.phase() {
                    Eyes::Left => "Left eye: the bar shows only in your left eye",
                    Eyes::Right => "Right eye: the bar shows only in your right eye",
                    Eyes::Both => unreachable!("both eyes are combined, not measured"),
                };
                let calibration = match session.points() {
                    4 => "4 points (cardinals only; 12 estimated)",
                    8 => "8 points (cardinals + diagonals; 8 estimated)",
                    _ => "16 points (full calibration)",
                };
                lines.extend([
                    Line::new(Style::Item, format!("{eye} — {calibration}.")),
                    Line::new(Style::Selected, "Press Enter to start"),
                    hint("Backspace: previous point    Esc: menu (discards this session)"),
                ]);
                lines
            }
        }
    }

    fn headset(&self) -> String {
        let model = match (&self.display_model, self.model.is_empty()) {
            (Some(alias), false) if alias != &self.model => {
                format!("{alias} (SteamVR: {})", self.model)
            }
            (Some(alias), _) => alias.clone(),
            (None, false) => self.model.clone(),
            (None, true) => "Unknown headset".into(),
        };
        format!("{model}, IPD {:.1} mm", self.ipd_meters() * 1000.0)
    }

    /// Desktop window title, for anyone watching the monitor.
    fn title(&self) -> String {
        let state = match (&self.screen, &self.session) {
            (Screen::Measuring, Some(s)) => format!(
                "{}: {} {}/{} at {}°",
                s.gaze().title(),
                match s.phase() {
                    Eyes::Left => "left eye",
                    Eyes::Right => "right eye",
                    Eyes::Both => "both eyes",
                },
                s.position() + 1,
                s.points(),
                s.angle
            ),
            (Screen::Intro, Some(s)) => format!("{}: instructions", s.gaze().title()),
            (Screen::Submit, _) => "Submit an entry".into(),
            _ => "Menu".into(),
        };
        let mut title = format!("VR FOV | {} | {state}", self.headset());
        if !self.status.is_empty() {
            title += " | ";
            title += &self.status;
        }
        title
    }

    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        if self.vr.quit_requested() {
            event_loop.exit();
            return;
        }
        self.apply_submissions();
        let title = self.title();
        let panel = self.panel();
        let Some(gfx) = &mut self.gfx else { return };
        if panel != gfx.shown_text {
            gfx.renderer.set_text(&gfx.gl, &text::rasterize(&panel));
            gfx.shown_text = panel;
        }

        let measuring = self
            .session
            .as_ref()
            .filter(|_| self.screen == Screen::Measuring);
        let mut shown = [-1.0f32; POINT_COUNT];
        if let Some(s) = measuring {
            for (i, v) in s.registered() {
                shown[i] = v as f32;
            }
        }
        let measured_eye = measuring.map(|s| match s.phase() {
            Eyes::Right => Eye::Right,
            _ => Eye::Left,
        });
        let view = View {
            active: measuring.map(|s| (s.angle as f32, AZIMUTHS[s.point()])),
            values: &shown,
            time: self.started.elapsed().as_secs_f32(),
            background: self.config.background,
            // Menus in both eyes; while measuring both eyes see the center marker, done bars
            // and direction beam, and only the measured eye the flashing indicator.
            content: if measuring.is_some() {
                Content::Measurement
            } else {
                Content::Text
            },
            indicator: false,
        };

        self.vr.wait_get_poses();
        for (eye, target) in [Eye::Left, Eye::Right].into_iter().zip(&gfx.eyes) {
            let indicator = measured_eye == Some(eye);
            gfx.renderer
                .draw(&gfx.gl, target, &View { indicator, ..view });
            let err = self.vr.submit(eye, target.texture.0.get());
            if err != 0 {
                eprintln!("Submit error {err}");
            }
        }
        // The desktop mirror follows the measured eye.
        let mirrored = &gfx.eyes[usize::from(measured_eye == Some(Eye::Right))];
        let size = gfx.window.inner_size();
        gfx.renderer
            .mirror(&gfx.gl, mirrored, size.width as i32, size.height as i32);
        if let Err(e) = gfx.surface.swap_buffers(&gfx.context) {
            eprintln!("swap_buffers: {e}");
        }
        if gfx.window.title() != title {
            gfx.window.set_title(&title);
        }
    }

    fn create_gfx(&self, event_loop: &ActiveEventLoop) -> Result<Gfx, String> {
        let (w, h) = self.vr.recommended_size();
        let attrs = Window::default_attributes()
            .with_title("VR FOV")
            .with_inner_size(winit::dpi::LogicalSize::new(
                480.0,
                480.0 * h as f64 / w as f64,
            ));
        let (window, gl_config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(event_loop, ConfigTemplateBuilder::new(), |mut configs| {
                configs.next().unwrap()
            })
            .map_err(|e| e.to_string())?;
        let window = window.ok_or("no window")?;
        let raw = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let display = gl_config.display();
        let context_attrs = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .with_profile(GlProfile::Core)
            .build(Some(raw));
        let surface_attrs = window
            .build_surface_attributes(Default::default())
            .map_err(|e| e.to_string())?;
        unsafe {
            let context = display
                .create_context(&gl_config, &context_attrs)
                .map_err(|e| e.to_string())?;
            let surface = display
                .create_window_surface(&gl_config, &surface_attrs)
                .map_err(|e| e.to_string())?;
            let context = context.make_current(&surface).map_err(|e| e.to_string())?;
            // WaitGetPoses paces frames; vsync on the mirror would halve the headset frame rate.
            let _ = surface.set_swap_interval(&context, SwapInterval::DontWait);
            let gl = glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s));
            let renderer = Renderer::new(&gl, w, h)?;
            let eyes = [
                renderer.eye_target(
                    &gl,
                    self.vr.projection_raw(Eye::Left),
                    &self.vr.eye_to_head(Eye::Left),
                )?,
                renderer.eye_target(
                    &gl,
                    self.vr.projection_raw(Eye::Right),
                    &self.vr.eye_to_head(Eye::Right),
                )?,
            ];
            Ok(Gfx {
                window,
                surface,
                context,
                gl,
                renderer,
                eyes,
                shown_text: Vec::new(),
            })
        }
    }
}

/// Saved session as one line: time, method, both-eyes size, database state.
fn entry_label(record: &Record) -> String {
    // RFC 3339 "2026-11-28T13:20:00Z" -> "2026-11-28 13:20".
    let time = record.created_at.get(..16).unwrap_or(&record.created_at);
    let both = record.payloads.iter().find(|p| p.eye == Eyes::Both);
    let size = both
        .map(|p| {
            let v: Vec<u32> = p.values.split(',').filter_map(|s| s.parse().ok()).collect();
            match v.as_slice() {
                [up, left, down, right, ..] => format!("H {}° V {}°", left + right, up + down),
                _ => String::new(),
            }
        })
        .unwrap_or_default();
    let method = match both.map_or(Gaze::Fixed, |p| p.gaze) {
        Gaze::Fixed => "Straight-ahead",
        Gaze::Follow => "Angular",
    };
    let pts = both.map_or(POINT_COUNT as u32, |p| p.points);
    let state = match record.submission.status {
        Status::Local => "not sent",
        Status::Submitted => "submitted",
        Status::Failed => "failed",
    };
    format!(
        "{} UTC  {method} [{pts}pt]  {size}  {state}",
        time.replace('T', " ")
    )
}

/// Opens `url` in the default browser after verifying it is a valid `https://` URL.
fn open_url(url: &str) -> bool {
    if store::validate_https_url(url).is_err() {
        return false;
    }
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(url));
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    result as usize > 32
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        match self.create_gfx(event_loop) {
            Ok(gfx) => self.gfx = Some(gfx),
            Err(e) => {
                eprintln!("Could not create the OpenGL window: {e}");
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::KeyboardInput { event, .. } => self.on_key(&event, event_loop),
            WindowEvent::Resized(size) => {
                if let (Some(gfx), Some(w), Some(h)) = (
                    &self.gfx,
                    NonZeroU32::new(size.width),
                    NonZeroU32::new(size.height),
                ) {
                    gfx.surface.resize(&gfx.context, w, h);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.frame(event_loop);
    }
}

fn run() -> Result<(), String> {
    let config = store::load_config()?;
    let vr = OpenVr::init()?;
    let model = vr.hmd_string(openvr::PROP_MODEL_NUMBER);
    let (results_path, display_model) = store::resolve_results_path(&model, &config);
    let records = store::load_results(&results_path)?;
    let (submit_tx, submit_rx) = channel();
    let mut app = App {
        vr,
        model,
        display_model,
        config,
        results_path,
        records,
        submit_tx,
        submit_rx,
        sending: None,
        gfx: None,
        started: Instant::now(),
        modifiers: ModifiersState::empty(),
        screen: Screen::Menu,
        menu_index: 0,
        submit_index: 0,
        session: None,
        status: String::new(),
    };

    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    event_loop.set_control_flow(ControlFlow::Poll);
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    // GL objects must go before the OpenVR session they were submitted to.
    app.gfx = None;
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
