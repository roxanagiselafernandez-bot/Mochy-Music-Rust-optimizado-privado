//! The phone's audio engines (`cpp/`, the same code mochy-music runs), called from Rust.

use std::ffi::{c_char, c_int, c_void};

extern "C" {
    fn stage_hrtf(data: *const u8, size: usize) -> bool;
    fn stage_warm(rate: c_int);
    fn stage_new(rate: c_int, channels: c_int) -> *mut c_void;
    fn stage_free(e: *mut c_void);
    fn stage_set(e: *mut c_void, params: *const f32, count: c_int);
    fn stage_process(e: *mut c_void, input: *const i16, output: *mut i16, frames: c_int) -> bool;
    fn mixer_new(rate: c_int, channels: c_int) -> *mut c_void;
    fn mixer_free(e: *mut c_void);
    fn mixer_process(e: *mut c_void, input: *const i16, output: *mut i16, frames: c_int);
    fn mixer_begin();
    fn mixer_bus(id: c_int, song_in: bool, focus: c_int, sends: u32, master: bool);
    fn mixer_slot(bus: c_int, uid: u64, kind: *const std::ffi::c_char, source: *const std::ffi::c_char, vars: *const std::ffi::c_char, revision: u32, values: *const f32, count: c_int);
    fn mixer_check(source: *const std::ffi::c_char, out: *mut std::ffi::c_char, size: c_int);
    fn mixer_commit(enabled: bool);
    fn mixer_control(id: c_int, gain_db: f32, pan: f32, mute: bool, solo: bool);
    fn mixer_send(from: c_int, to: c_int, level: f32);
    fn mixer_params(uid: u64, values: *const f32, count: c_int);
    fn mixer_bypass(uid: u64, bypassed: bool);
    fn mixer_metering(on: bool);
    fn mixer_peaks(out: *mut f32, count: c_int);
    fn mixer_builtins() -> *const c_char;
}

/// The measured ear responses (MIT KEMAR, Bill Gardner and Keith Martin) the
/// room places sounds with. Without them the 3d silently falls back to stereo.
fn load_ears() {
    static EARS: &[u8] = include_bytes!("../../assets/stage_hrtf.bin");
    static LOADED: std::sync::Once = std::sync::Once::new();
    // SAFETY: the engine copies what it needs out of the slice.
    LOADED.call_once(|| assert!(unsafe { stage_hrtf(EARS.as_ptr(), EARS.len()) }, "stage_hrtf.bin is damaged"));
}

/// The phone's 3d room. Stereo, 16 bit, as on the phone.
pub struct Stage(*mut c_void);

// SAFETY: the engine owns all its state and is only used through &mut.
unsafe impl Send for Stage {}

impl Stage {
    pub fn new(rate: u32) -> Self {
        load_ears();
        // bringing the ears to this rate takes a tenth of a second: now, not mid song
        // SAFETY: only fills the engine's own cache.
        unsafe { stage_warm(rate as c_int) };
        // SAFETY: plain constructor, freed in drop.
        Self(unsafe { stage_new(rate as c_int, 2) })
    }

    pub fn set(&mut self, params: &[f32]) {
        // SAFETY: the engine copies `count` floats and no more.
        unsafe { stage_set(self.0, params.as_ptr(), params.len() as c_int) }
    }

    /// False while it only passed the song through.
    pub fn process(&mut self, input: &[i16], output: &mut [i16]) -> bool {
        let frames = input.len().min(output.len()) / 2;
        // SAFETY: both slices hold at least `frames` stereo frames.
        !unsafe { stage_process(self.0, input.as_ptr(), output.as_mut_ptr(), frames as c_int) }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        // SAFETY: made by stage_new, freed once.
        unsafe { stage_free(self.0) }
    }
}

/// The phone's effects mixer. Its mix is one for the whole program.
pub struct Engine(*mut c_void);

// SAFETY: only used through &mut, the shared mix is guarded inside.
unsafe impl Send for Engine {}

impl Engine {
    pub fn new(rate: u32) -> Self {
        // SAFETY: plain constructor, freed in drop.
        Self(unsafe { mixer_new(rate as c_int, 2) })
    }

    pub fn process(&mut self, input: &[i16], output: &mut [i16]) {
        let frames = input.len().min(output.len()) / 2;
        // SAFETY: both slices hold at least `frames` stereo frames.
        unsafe { mixer_process(self.0, input.as_ptr(), output.as_mut_ptr(), frames as c_int) }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: made by mixer_new, freed once.
        unsafe { mixer_free(self.0) }
    }
}

/// The mix as a whole: nothing plays until commit.
pub mod mix {
    use super::*;

    pub fn begin() {
        // SAFETY: all of these only touch the engine's own guarded model.
        unsafe { mixer_begin() }
    }

    pub fn bus(id: u8, song_in: bool, focus: u8, sends: u32, master: bool) {
        // SAFETY: as above.
        unsafe { mixer_bus(id.into(), song_in, focus.into(), sends, master) }
    }

    /// `source` and `vars` (one per line) are a script's, empty for a built-in.
    pub fn slot(bus: u8, uid: u64, kind: &str, source: &str, vars: &str, revision: u32, values: &[f32]) {
        let text = std::ffi::CString::new;
        let (Ok(kind), Ok(source), Ok(vars)) = (text(kind), text(source), text(vars)) else { return };
        // SAFETY: the engine copies the texts and `count` floats.
        unsafe { mixer_slot(bus.into(), uid, kind.as_ptr(), source.as_ptr(), vars.as_ptr(), revision, values.as_ptr(), values.len() as c_int) }
    }

    /// What's wrong with a script, None when it builds.
    pub fn check(source: &str) -> Option<String> {
        let Ok(source) = std::ffi::CString::new(source) else { return Some("not a text file".into()) };
        let mut out = [0u8; 300];
        // SAFETY: at most 300 bytes are written, the last one a zero.
        unsafe { mixer_check(source.as_ptr(), out.as_mut_ptr().cast(), out.len() as c_int) };
        let end = out.iter().position(|b| *b == 0).unwrap_or(0);
        (end > 0).then(|| String::from_utf8_lossy(&out[..end]).into_owned())
    }

    pub fn commit(enabled: bool) {
        // SAFETY: as above.
        unsafe { mixer_commit(enabled) }
    }

    pub fn control(id: u8, gain_db: f32, pan: f32, mute: bool, solo: bool) {
        // SAFETY: the engine checks the id.
        unsafe { mixer_control(id.into(), gain_db, pan, mute, solo) }
    }

    pub fn send(from: u8, to: u8, level: f32) {
        // SAFETY: the engine checks both ids.
        unsafe { mixer_send(from.into(), to.into(), level) }
    }

    pub fn params(uid: u64, values: &[f32]) {
        // SAFETY: the engine copies `count` floats.
        unsafe { mixer_params(uid, values.as_ptr(), values.len() as c_int) }
    }

    pub fn bypass(uid: u64, bypassed: bool) {
        // SAFETY: an unknown uid is ignored.
        unsafe { mixer_bypass(uid, bypassed) }
    }

    pub fn metering(on: bool) {
        // SAFETY: only stores a flag.
        unsafe { mixer_metering(on) }
    }

    /// Left and right of each channel since the last read, the master last, then a clip flag.
    pub fn peaks() -> [f32; 35] {
        let mut out = [0.0; 35];
        // SAFETY: the engine writes exactly 35 floats, 17 pairs and the flag.
        unsafe { mixer_peaks(out.as_mut_ptr(), out.len() as c_int) };
        out
    }

    pub fn builtins() -> &'static str {
        // SAFETY: a static string built once by the engine.
        unsafe { std::ffi::CStr::from_ptr(mixer_builtins()) }.to_str().unwrap_or("[]")
    }
}
