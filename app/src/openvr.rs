//! Minimal OpenVR client: `openvr_api.dll` loaded at run time, interfaces used through the
//! C `FnTable:` function tables (slot order from `openvr_capi.h`, SDK v2.15.6).

use std::ffi::{CString, c_char, c_void};

use libloading::{Library, Symbol};

const SYSTEM_VERSION: &str = "FnTable:IVRSystem_026";
const COMPOSITOR_VERSION: &str = "FnTable:IVRCompositor_029";
const APPLICATION_SCENE: i32 = 1;
const HMD: u32 = 0;
const EVENT_QUIT: u32 = 700;
const TEXTURE_OPENGL: i32 = 1;
const COLOR_SPACE_GAMMA: i32 = 1;

pub const PROP_MODEL_NUMBER: i32 = 1001;

// IVRSystem_026 slots.
const SYS_GET_RECOMMENDED_RENDER_TARGET_SIZE: usize = 0;
const SYS_GET_PROJECTION_RAW: usize = 2;
const SYS_GET_EYE_TO_HEAD_TRANSFORM: usize = 5;
const SYS_GET_STRING_TRACKED_DEVICE_PROPERTY: usize = 28;
const SYS_POLL_NEXT_EVENT: usize = 30;
// IVRCompositor_029 slots.
const COMP_WAIT_GET_POSES: usize = 2;
const COMP_SUBMIT: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Eye {
    Left = 0,
    Right = 1,
}

/// `HmdMatrix34_t`: row-major 3x4.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Matrix34 {
    pub m: [[f32; 4]; 3],
}

/// `VREvent_t` (64 bytes on Windows x64); only the type is read.
#[repr(C, align(8))]
struct VrEvent {
    event_type: u32,
    tracked_device_index: u32,
    event_age_seconds: f32,
    _data: [u32; 13],
}

/// `TrackedDevicePose_t` (80 bytes); unused, WaitGetPoses only paces the frame.
#[repr(C)]
struct TrackedDevicePose {
    _bytes: [u32; 20],
}

#[repr(C)]
struct Texture {
    handle: *mut c_void,
    texture_type: i32,
    color_space: i32,
}

pub struct OpenVr {
    lib: Library,
    system: *const usize,
    compositor: *const usize,
}

impl OpenVr {
    /// Loads `openvr_api.dll` from the executable's directory and starts a scene application.
    pub fn init() -> Result<Self, String> {
        let dll = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("openvr_api.dll");
        // SAFETY: loading the OpenVR client library runs only its own initializers.
        let lib = unsafe { Library::new(&dll) }.map_err(|e| format!("{}: {e}", dll.display()))?;
        unsafe {
            let init: Symbol<unsafe extern "C" fn(*mut i32, i32) -> isize> =
                lib.get(b"VR_InitInternal\0").map_err(|e| e.to_string())?;
            let describe: Symbol<unsafe extern "C" fn(i32) -> *const c_char> = lib
                .get(b"VR_GetVRInitErrorAsEnglishDescription\0")
                .map_err(|e| e.to_string())?;
            let mut err = 0;
            init(&mut err, APPLICATION_SCENE);
            if err != 0 {
                let text = std::ffi::CStr::from_ptr(describe(err)).to_string_lossy();
                return Err(format!("SteamVR init failed: {text} ({err})"));
            }
            let mut vr = OpenVr {
                lib,
                system: std::ptr::null(),
                compositor: std::ptr::null(),
            };
            vr.system = vr.interface(SYSTEM_VERSION)?;
            vr.compositor = vr.interface(COMPOSITOR_VERSION)?;
            Ok(vr)
        }
    }

    unsafe fn interface(&self, version: &str) -> Result<*const usize, String> {
        let get: Symbol<unsafe extern "C" fn(*const c_char, *mut i32) -> *const usize> =
            unsafe { self.lib.get(b"VR_GetGenericInterface\0") }.map_err(|e| e.to_string())?;
        let name = CString::new(version).unwrap();
        let mut err = 0;
        let table = unsafe { get(name.as_ptr(), &mut err) };
        if table.is_null() || err != 0 {
            return Err(format!("SteamVR does not provide {version} (error {err})"));
        }
        Ok(table)
    }

    /// Function pointer in `table` at `slot`, typed as `F`.
    unsafe fn slot<F: Copy>(table: *const usize, slot: usize) -> F {
        debug_assert_eq!(size_of::<F>(), size_of::<usize>());
        unsafe { std::mem::transmute_copy(&*table.add(slot)) }
    }

    pub fn recommended_size(&self) -> (u32, u32) {
        let (mut w, mut h) = (0, 0);
        unsafe {
            let f: unsafe extern "system" fn(*mut u32, *mut u32) =
                Self::slot(self.system, SYS_GET_RECOMMENDED_RENDER_TARGET_SIZE);
            f(&mut w, &mut h);
        }
        (w, h)
    }

    /// Tangents of the eye's frustum edges as `[left, right, top, bottom]`, in the convention
    /// `GetProjectionMatrix` builds an OpenGL projection from.
    pub fn projection_raw(&self, eye: Eye) -> [f32; 4] {
        let mut t = [0.0f32; 4];
        unsafe {
            let f: unsafe extern "system" fn(i32, *mut f32, *mut f32, *mut f32, *mut f32) =
                Self::slot(self.system, SYS_GET_PROJECTION_RAW);
            let [l, r, top, b] = &mut t;
            f(eye as i32, l, r, top, b);
        }
        t
    }

    pub fn eye_to_head(&self, eye: Eye) -> Matrix34 {
        unsafe {
            let f: unsafe extern "system" fn(i32) -> Matrix34 =
                Self::slot(self.system, SYS_GET_EYE_TO_HEAD_TRANSFORM);
            f(eye as i32)
        }
    }

    pub fn hmd_string(&self, prop: i32) -> String {
        let mut buf = [0u8; 256];
        let mut err = 0i32;
        let len = unsafe {
            let f: unsafe extern "system" fn(u32, i32, *mut c_char, u32, *mut i32) -> u32 =
                Self::slot(self.system, SYS_GET_STRING_TRACKED_DEVICE_PROPERTY);
            f(
                HMD,
                prop,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut err,
            )
        };
        if err != 0 || len == 0 {
            return String::new();
        }
        let end = (len as usize).saturating_sub(1).min(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    }

    /// Drains pending events; true when SteamVR asks the application to quit.
    pub fn quit_requested(&self) -> bool {
        let mut quit = false;
        let mut event = VrEvent {
            event_type: 0,
            tracked_device_index: 0,
            event_age_seconds: 0.0,
            _data: [0; 13],
        };
        unsafe {
            let f: unsafe extern "system" fn(*mut VrEvent, u32) -> bool =
                Self::slot(self.system, SYS_POLL_NEXT_EVENT);
            while f(&mut event, size_of::<VrEvent>() as u32) {
                quit |= event.event_type == EVENT_QUIT;
            }
        }
        quit
    }

    /// Blocks until the compositor is ready for the next frame.
    pub fn wait_get_poses(&self) {
        let mut pose = TrackedDevicePose { _bytes: [0; 20] };
        unsafe {
            let f: unsafe extern "system" fn(
                *mut TrackedDevicePose,
                u32,
                *mut TrackedDevicePose,
                u32,
            ) -> i32 = Self::slot(self.compositor, COMP_WAIT_GET_POSES);
            f(&mut pose, 1, std::ptr::null_mut(), 0);
        }
    }

    /// Submits an OpenGL texture for one eye; returns the `EVRCompositorError`.
    pub fn submit(&self, eye: Eye, gl_texture: u32) -> i32 {
        let mut texture = Texture {
            handle: gl_texture as usize as *mut c_void,
            texture_type: TEXTURE_OPENGL,
            color_space: COLOR_SPACE_GAMMA,
        };
        unsafe {
            let f: unsafe extern "system" fn(i32, *mut Texture, *const c_void, i32) -> i32 =
                Self::slot(self.compositor, COMP_SUBMIT);
            f(eye as i32, &mut texture, std::ptr::null(), 0)
        }
    }
}

impl Drop for OpenVr {
    fn drop(&mut self) {
        unsafe {
            if let Ok(shutdown) = self
                .lib
                .get::<unsafe extern "C" fn()>(b"VR_ShutdownInternal\0")
            {
                shutdown();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_sizes_match_openvr_h() {
        assert_eq!(size_of::<VrEvent>(), 64);
        assert_eq!(size_of::<TrackedDevicePose>(), 80);
        assert_eq!(size_of::<Matrix34>(), 48);
        assert_eq!(size_of::<Texture>(), 16);
    }
}
