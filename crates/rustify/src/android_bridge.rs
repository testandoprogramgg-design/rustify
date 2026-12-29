//! Android JNI bridge: links Rustify to `MainActivity` and `PlaybackService` for
//! opening Spotify OAuth links, picking GIFs/images from the phone gallery,
//! updating the lockscreen/notification media session, and handling the Android Back button.
#![cfg(target_os = "android")]

use android_activity::AndroidApp;
use jni::objects::{GlobalRef, JClass, JString, JValue};
use jni::{JNIEnv, JavaVM};
use rust_glass::context::Waker;
use std::collections::VecDeque;
use std::sync::{mpsc, Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AndroidCommand {
    Toggle,
    Next,
    Previous,
    Back,
}

struct Bridge {
    vm: JavaVM,
    activity: GlobalRef,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();
static WAKER: OnceLock<Waker> = OnceLock::new();
static COMMANDS: Mutex<VecDeque<AndroidCommand>> = Mutex::new(VecDeque::new());
static PENDING_PICK: Mutex<Option<mpsc::Sender<Option<String>>>> = Mutex::new(None);
static LAST_PLAYBACK: Mutex<(String, String, bool)> = Mutex::new((String::new(), String::new(), false));

pub fn init(app: &AndroidApp) {
    unsafe {
        let vm = match JavaVM::from_raw(app.vm_as_ptr().cast()) {
            Ok(vm) => vm,
            Err(e) => {
                log::error!("JavaVM::from_raw failed: {e}");
                return;
            }
        };
        let global = {
            let Ok(env) = vm.attach_current_thread() else { return };
            let obj = jni::objects::JObject::from_raw(app.activity_as_ptr().cast());
            env.new_global_ref(obj).ok()
        };
        if let Some(global) = global {
            let _ = BRIDGE.set(Bridge { vm, activity: global });
        }
    }
    rust_glass::set_url_opener(open_url);
}

pub fn set_waker(waker: Option<Waker>) {
    if let Some(w) = waker {
        let _ = WAKER.set(w);
    }
}

fn wake() {
    if let Some(w) = WAKER.get() {
        w.wake();
    }
}

pub fn poll_command() -> Option<AndroidCommand> {
    COMMANDS.lock().ok()?.pop_front()
}

pub fn open_url(url: &str) {
    let Some(b) = BRIDGE.get() else { return };
    let Ok(mut env) = b.vm.attach_current_thread() else { return };
    let Ok(jurl) = env.new_string(url) else { return };
    let _ = env.call_method(
        b.activity.as_obj(),
        "openUrl",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&jurl)],
    );
}

/// Displays a visible Android AlertDialog if Rust fails to initialize or panics.
pub fn show_error(message: &str) {
    log::error!("Rustify Android error: {message}");
    let Some(b) = BRIDGE.get() else { return };
    let Ok(mut env) = b.vm.attach_current_thread() else { return };
    let Ok(jmsg) = env.new_string(message) else { return };
    let _ = env.call_method(
        b.activity.as_obj(),
        "showError",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&jmsg)],
    );
}

/// Opens Android's gallery/document picker for GIFs & images and blocks the worker thread
/// until the user picks a file or cancels.
pub fn pick_media() -> Option<String> {
    let b = BRIDGE.get()?;
    let (tx, rx) = mpsc::channel();
    if let Ok(mut slot) = PENDING_PICK.lock() {
        *slot = Some(tx);
    }
    {
        let Ok(mut env) = b.vm.attach_current_thread() else { return None };
        if env
            .call_method(b.activity.as_obj(), "pickBackgroundMedia", "()V", &[])
            .is_err()
        {
            if let Ok(mut slot) = PENDING_PICK.lock() {
                *slot = None;
            }
            return None;
        }
    }
    rx.recv().ok().flatten()
}

/// Updates the Android foreground media service notification only when track or playing state changes.
pub fn sync_playback(title: &str, artist: &str, playing: bool) {
    let changed = if let Ok(mut last) = LAST_PLAYBACK.lock() {
        if last.0 == title && last.1 == artist && last.2 == playing {
            false
        } else {
            *last = (title.to_owned(), artist.to_owned(), playing);
            true
        }
    } else {
        false
    };
    if !changed {
        return;
    }
    let Some(b) = BRIDGE.get() else { return };
    let Ok(mut env) = b.vm.attach_current_thread() else { return };
    let (Ok(jt), Ok(ja)) = (env.new_string(title), env.new_string(artist)) else { return };
    let _ = env.call_method(
        b.activity.as_obj(),
        "updatePlayback",
        "(Ljava/lang/String;Ljava/lang/String;Z)V",
        &[JValue::Object(&jt), JValue::Object(&ja), JValue::Bool(playing as u8)],
    );
}

#[no_mangle]
pub extern "system" fn Java_io_github_rustify_mobile_MainActivity_nativeOnMediaPicked(
    mut env: JNIEnv,
    _class: JClass,
    path: JString,
) {
    let chosen = if path.is_null() {
        None
    } else {
        env.get_string(&path)
            .ok()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
    };
    if let Ok(mut slot) = PENDING_PICK.lock() {
        if let Some(tx) = slot.take() {
            let _ = tx.send(chosen);
        }
    }
    wake();
}

#[no_mangle]
pub extern "system" fn Java_io_github_rustify_mobile_MainActivity_nativeOnMediaAction(
    _env: JNIEnv,
    _class: JClass,
    action: jni::sys::jint,
) {
    let cmd = match action {
        0 => AndroidCommand::Toggle,
        1 => AndroidCommand::Next,
        2 => AndroidCommand::Previous,
        3 => AndroidCommand::Back,
        _ => return,
    };
    if let Ok(mut q) = COMMANDS.lock() {
        if q.len() < 16 {
            q.push_back(cmd);
        }
    }
    wake();
}
