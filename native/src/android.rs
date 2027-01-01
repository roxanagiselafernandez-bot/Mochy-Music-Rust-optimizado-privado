// android's side of the app: what java hears from the system (see android/src) comes in here, and what rust needs from java goes out

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::jint;
use jni::{JNIEnv, JavaVM};
use souvlaki::{MediaControlEvent, MediaPosition};
use tokio::sync::oneshot;

use crate::backend::Wake;

// the kinds of event MochyActivity sends
const INSETS: jint = 1;
const TYPED: jint = 2;
const MEDIA: jint = 3;
const PICKED: jint = 4;
const PROBLEM: jint = 5;
const KEYBOARD_GONE: jint = 6;

static JAVA: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();
static WAKE: OnceLock<Wake> = OnceLock::new();
static INBOX: Mutex<Inbox> = Mutex::new(Inbox { insets: [0.0; 4], typed: String::new(), media: Vec::new(), picked: None, problem: None, keyboard_gone: false });

struct Inbox {
    // left, top, right and bottom, in real pixels
    insets: [f32; 4],
    typed: String,
    media: Vec<MediaControlEvent>,
    picked: Option<oneshot::Sender<Vec<PathBuf>>>,
    problem: Option<String>,
    keyboard_gone: bool,
}

fn inbox<T>(read: impl FnOnce(&mut Inbox) -> T) -> T {
    read(&mut INBOX.lock().unwrap_or_else(|e| e.into_inner()))
}

// keeps hold of the activity, and points the app's folders at the ones android gives it
pub fn prepare(app: &winit::platform::android::activity::AndroidApp) {
    if let Some(dir) = app.internal_data_path() {
        let cache = dir.join("cache");
        let _ = std::fs::create_dir_all(&cache);
        std::env::set_var("MOCHY_DATA_DIR", &dir);
        std::env::set_var("TMPDIR", cache);
        // the music folder is looked up the way linux does it, in a file under the home folder
        std::env::set_var("HOME", &dir);
        let config = dir.join(".config");
        let _ = std::fs::create_dir_all(&config);
        let _ = std::fs::write(config.join("user-dirs.dirs"), "XDG_MUSIC_DIR=\"/storage/emulated/0/Music\"\nXDG_DOWNLOAD_DIR=\"/storage/emulated/0/Download\"\n");
    }
    // both pointers are android's own and outlive the app
    let Ok(vm) = (unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }) else { return };
    let activity = vm.attach_current_thread_permanently().and_then(|env| {
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        env.new_global_ref(activity)
    });
    if let Ok(activity) = activity {
        let _ = JAVA.set((vm, activity));
    }
    mochy_core::integrations::set_opener(|url| ask(|env, app| {
        let url = env.new_string(url)?;
        env.call_method(app, "open", "(Ljava/lang/String;)V", &[(&url).into()]).map(|_| ())
    }).is_some());
}

pub fn set_wake(wake: Wake) {
    let _ = WAKE.set(wake);
}

// runs a call into java, none when it threw
fn ask<T>(call: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>) -> Option<T> {
    let (vm, activity) = JAVA.get()?;
    let mut env = vm.attach_current_thread().ok()?;
    // the window's thread never goes back to java, so what a call makes there is let go here
    let result = env.with_local_frame(16, |env| call(env, activity.as_obj()));
    match result {
        Ok(value) => Some(value),
        Err(e) => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            crate::diag::log(&format!("android said no: {e}"));
            None
        }
    }
}

#[no_mangle]
extern "system" fn Java_com_mochy_rust_MochyActivity_event(mut env: JNIEnv, _class: JClass, kind: jint, text: JString, value: jint) {
    let text: String = env.get_string(&text).map(Into::into).unwrap_or_default();
    inbox(|inbox| match kind {
        INSETS => {
            for (at, n) in inbox.insets.iter_mut().zip(text.split(',')) {
                *at = n.parse().unwrap_or(0.0);
            }
        }
        TYPED => inbox.typed.push_str(&text),
        MEDIA => inbox.media.extend(media_event(value, text.parse().unwrap_or(0))),
        PICKED => {
            if let Some(answer) = inbox.picked.take() {
                let _ = answer.send(text.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect());
            }
        }
        PROBLEM => inbox.problem = Some(text),
        KEYBOARD_GONE => inbox.keyboard_gone = true,
        _ => {}
    });
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

// the numbers PlayService sends
fn media_event(command: jint, at_ms: u64) -> Option<MediaControlEvent> {
    Some(match command {
        0 => MediaControlEvent::Play,
        1 => MediaControlEvent::Pause,
        2 => MediaControlEvent::Toggle,
        3 => MediaControlEvent::Next,
        4 => MediaControlEvent::Previous,
        5 => MediaControlEvent::Stop,
        6 => MediaControlEvent::SetPosition(MediaPosition(Duration::from_millis(at_ms))),
        _ => return None,
    })
}

pub fn insets() -> [f32; 4] {
    inbox(|inbox| inbox.insets)
}

pub fn take_media() -> Vec<MediaControlEvent> {
    inbox(|inbox| std::mem::take(&mut inbox.media))
}

// why an update didn't go in
pub fn take_problem() -> Option<String> {
    inbox(|inbox| inbox.problem.take())
}

// whether the person put the keyboard away themself
pub fn take_keyboard_gone() -> bool {
    inbox(|inbox| std::mem::take(&mut inbox.keyboard_gone))
}

// the next stretch of typing a single frame can take, how many letters to take back, what to type after, and whether enter closes it
pub fn take_typed() -> Option<(usize, String, bool)> {
    inbox(|inbox| {
        let (step, rest) = crate::ui::next_step(&inbox.typed)?;
        let rest = rest.to_string();
        inbox.typed = rest;
        Some(step)
    })
}

pub fn has_typed() -> bool {
    inbox(|inbox| !inbox.typed.is_empty())
}

pub fn keyboard(show: bool) {
    inbox(|inbox| {
        inbox.typed.clear();
        inbox.keyboard_gone = false;
    });
    ask(|env, app| env.call_method(app, "keyboard", "(Z)V", &[JValue::from(show)]).map(|_| ()));
}

// out of sight the way the home button does it, with the music still going
pub fn leave() {
    ask(|env, app| env.call_method(app, "leave", "()V", &[]).map(|_| ()));
}

pub fn copy_text(text: &str) -> bool {
    ask(|env, app| {
        let text = env.new_string(text)?;
        env.call_method(app, "copy", "(Ljava/lang/String;)V", &[(&text).into()]).map(|_| ())
    })
    .is_some()
}

pub fn paste_text() -> Option<String> {
    ask(|env, app| {
        let text: JString = env.call_method(app, "paste", "()Ljava/lang/String;", &[])?.l()?.into();
        let text: String = env.get_string(&text)?.into();
        Ok(text)
    })
    .filter(|text| !text.is_empty())
}

// the system's picker, for files or a folder, empty when it was closed without choosing
pub fn pick(folder: bool, many: bool) -> oneshot::Receiver<Vec<PathBuf>> {
    let (answer, picked) = oneshot::channel();
    inbox(|inbox| inbox.picked = Some(answer));
    ask(|env, app| env.call_method(app, "pick", "(ZZ)V", &[JValue::from(folder), JValue::from(many)]).map(|_| ()));
    picked
}

// hands the downloaded apk to android, which asks before putting it in place and then closes the app itself
pub fn install(apk: &Path) -> Result<(), String> {
    ask(|env, app| {
        let path = env.new_string(apk.to_string_lossy())?;
        env.call_method(app, "install", "(Ljava/lang/String;)V", &[(&path).into()]).map(|_| ())
    })
    .ok_or_else(|| "Couldn't put the new version in place.".to_string())
}

// what the notification, the lock screen and headphones show and ask for, with the same face as the windows one in smtc.rs
pub struct SmtcService;

pub struct Track<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub cover: &'a str,
    pub duration: Option<Duration>,
}

pub enum Playback {
    Stopped,
    Paused(f64),
    Playing(f64),
}

impl SmtcService {
    // the window handle is only windows' business
    pub fn start(_window: *mut std::ffi::c_void, _wake: Arc<dyn Fn() + Send + Sync>) -> Option<Self> {
        JAVA.get().map(|_| Self)
    }

    pub fn events(&self) -> Vec<MediaControlEvent> {
        take_media()
    }

    pub fn set_metadata(&mut self, track: Track<'_>) {
        ask(|env, app| {
            let [title, artist, album, cover] = [env.new_string(track.title)?, env.new_string(track.artist)?, env.new_string(track.album)?, env.new_string(track.cover)?];
            let duration = track.duration.unwrap_or_default().as_millis() as i64;
            let text = "Ljava/lang/String;";
            env.call_method(app, "media", format!("({text}{text}{text}{text}J)V"), &[(&title).into(), (&artist).into(), (&album).into(), (&cover).into(), duration.into()]).map(|_| ())
        });
    }

    pub fn set_playback(&mut self, playback: Playback) {
        let (state, at) = match playback {
            Playback::Stopped => (0, 0.0),
            Playback::Paused(at) => (1, at),
            Playback::Playing(at) => (2, at),
        };
        ask(|env, app| env.call_method(app, "playback", "(IJ)V", &[JValue::Int(state), JValue::Long((at * 1000.0) as i64)]).map(|_| ()));
    }
}
