// turns the music down while a call app is using the microphone. windows is asked which programs have the
// microphone open and how loud the call is; no sound is read or kept, and nothing leaves this computer.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static ON: AtomicBool = AtomicBool::new(false);
static ONLY_VOICES: AtomicBool = AtomicBool::new(false);
static LEVEL: AtomicU32 = AtomicU32::new(0);
// what the speaker multiplies the music by, as f32 bits
static GAIN: AtomicU32 = AtomicU32::new(0x3f80_0000);

// level is what's left of the music during a call, from 0 to 1
pub fn set(on: bool, only_voices: bool, level: f32) {
    LEVEL.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    ONLY_VOICES.store(only_voices, Ordering::Relaxed);
    ON.store(on, Ordering::Relaxed);
    if !on {
        GAIN.store(1.0f32.to_bits(), Ordering::Relaxed);
    }
    #[cfg(windows)]
    watch::wake(on);
}

pub(super) fn gain() -> f32 {
    f32::from_bits(GAIN.load(Ordering::Relaxed))
}

// follows the call's gain over about a fifth of a second, so the music slides down instead of jumping
pub(super) struct Slide {
    now: f32,
    step: f32,
}

impl Slide {
    pub fn new(rate: u32) -> Self {
        Self { now: gain(), step: 1.0 - (-1.0 / (0.07 * rate as f32)).exp() }
    }

    pub fn process(&mut self, target: f32, out: &mut [f32], channels: usize) {
        if self.now == 1.0 && target == 1.0 {
            return;
        }
        for frame in out.chunks_exact_mut(channels.max(1)) {
            self.now += (target - self.now) * self.step;
            if (target - self.now).abs() < 1e-3 {
                self.now = target;
            }
            frame.iter_mut().for_each(|s| *s *= self.now);
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_call_app(path: &str) -> bool {
    const APPS: [&str; 11] = ["discord", "discordptb", "discordcanary", "vesktop", "whatsapp", "whatsapp.root", "ms-teams", "teams", "zoom", "telegram", "skype"];
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path).to_ascii_lowercase();
    APPS.contains(&name.strip_suffix(".exe").unwrap_or(&name))
}

#[cfg(windows)]
mod watch {
    use super::{is_call_app, GAIN, LEVEL, ON, ONLY_VOICES};
    use std::sync::atomic::Ordering;
    use std::sync::OnceLock;
    use std::thread::{self, Thread};
    use std::time::{Duration, Instant};
    use windows::core::{Interface, Result, PWSTR};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{
        eCapture, eRender, AudioSessionStateActive, EDataFlow, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

    const LOOK: Duration = Duration::from_secs(1);
    const LISTEN: Duration = Duration::from_millis(120);
    // the music stays down this long after the last word, so it doesn't pump between sentences
    const HOLD: Duration = Duration::from_millis(1500);
    const VOICE: f32 = 0.01;

    pub fn wake(on: bool) {
        static WATCHER: OnceLock<Thread> = OnceLock::new();
        if on {
            WATCHER.get_or_init(|| thread::spawn(run).thread().clone()).unpark();
        }
    }

    fn run() {
        // safety: this thread belongs to the watcher alone, and every com object below lives and dies on it
        let devices = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        };
        let Ok(devices) = devices else { return };
        let mut in_call = false;
        let mut voice: Option<Instant> = None;
        loop {
            if !ON.load(Ordering::Relaxed) {
                in_call = false;
                thread::park();
                continue;
            }
            let voices = sessions(&devices, eRender).unwrap_or_default();
            // discord lets go of the microphone while muted, so a call that has started lasts as long as its sound does
            in_call = !sessions(&devices, eCapture).unwrap_or_default().is_empty() || (in_call && !voices.is_empty());
            let looked = Instant::now();
            loop {
                let only_voices = ONLY_VOICES.load(Ordering::Relaxed);
                if in_call && only_voices && voices.iter().any(|s| loudness(s) > VOICE) {
                    voice = Some(Instant::now());
                }
                let down = in_call && (!only_voices || voice.is_some_and(|at| at.elapsed() < HOLD));
                let gain = if down && ON.load(Ordering::Relaxed) { LEVEL.load(Ordering::Relaxed) } else { 1.0f32.to_bits() };
                GAIN.store(gain, Ordering::Relaxed);
                thread::park_timeout(if in_call && only_voices { LISTEN } else { LOOK });
                if looked.elapsed() >= LOOK || !ON.load(Ordering::Relaxed) {
                    break;
                }
            }
        }
    }

    fn loudness(session: &IAudioSessionControl2) -> f32 {
        // safety: a plain read on a live com object
        session.cast::<IAudioMeterInformation>().and_then(|m| unsafe { m.GetPeakValue() }).unwrap_or(0.0)
    }

    // the call apps with sound running through any device in this direction right now
    fn sessions(devices: &IMMDeviceEnumerator, flow: EDataFlow) -> Result<Vec<IAudioSessionControl2>> {
        let mut found = Vec::new();
        // safety: every pointer comes from the call before it, and errors stop the walk
        unsafe {
            let list = devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            for d in 0..list.GetCount()? {
                let Ok(manager) = list.Item(d)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let open = manager.GetSessionEnumerator()?;
                for s in 0..open.GetCount()? {
                    let Ok(session) = open.GetSession(s).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                    if session.GetState()? == AudioSessionStateActive && program(session.GetProcessId().unwrap_or(0)).is_some_and(|p| is_call_app(&p)) {
                        found.push(session);
                    }
                }
            }
        }
        Ok(found)
    }

    fn program(id: u32) -> Option<String> {
        let mut path = [0u16; 520];
        let mut len = path.len() as u32;
        // safety: the buffer outlives the call, its size is passed along, and the handle is closed right after
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
            let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
            let _ = CloseHandle(process);
            named.ok()?;
        }
        Some(String::from_utf16_lossy(&path[..len as usize]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_call_apps_count() {
        assert!(is_call_app(r"C:\Users\x\AppData\Local\Discord\app-1.0.9\Discord.exe"));
        assert!(is_call_app(r"C:\Program Files\WindowsApps\WhatsApp.Root.exe"));
        assert!(!is_call_app(r"C:\Games\Discordia.exe"));
        assert!(!is_call_app(r"C:\Discord\obs64.exe"));
    }

    #[test]
    fn the_music_slides_down_and_all_the_way_back() {
        let mut slide = Slide { now: 1.0, step: 0.01 };
        let mut out = vec![1.0f32; 4_000];
        slide.process(0.3, &mut out, 2);
        assert!(out[2] > 0.98 && out[3_999] == 0.3, "{} {}", out[2], out[3_999]);
        let mut out = vec![1.0f32; 4_000];
        slide.process(1.0, &mut out, 2);
        assert_eq!(out[3_999], 1.0);
    }

    // the two halves of a real check: a copy of this test program named skype.exe opens the microphone, throwing away what it
    // hears, while the other half prints how far down the music goes
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn live_pretend_call() {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let mic = cpal::default_host().default_input_device().expect("a microphone");
        let config = mic.default_input_config().unwrap();
        let stream = mic.build_input_stream_raw(config.config(), config.sample_format(), |_, _| {}, |_| {}, None).unwrap();
        stream.play().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(5));
    }

    #[test]
    #[ignore]
    #[cfg(windows)]
    fn live_watch_calls() {
        set(true, false, 0.3);
        for half in 0..24 {
            println!("{:4.1}s {}", half as f32 / 2.0, gain());
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
}
