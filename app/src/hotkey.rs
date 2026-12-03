//! Push-to-talk key, watched with a listen-only Quartz event tap (needs Input Monitoring).

use core_foundation::runloop::{kCFRunLoopCommonModes, CFRunLoop};
use core_graphics::event::{
    CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType, CallbackResult, EventField,
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicPtr, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
};

/// A key we can watch: macOS virtual key code, and for modifiers the device-specific
/// flag bit that tells the right-hand key apart from the left one.
#[derive(Clone, Copy, Debug)]
struct Key {
    code: i64,
    modifier_bit: Option<u64>,
}

fn key_for(name: &str) -> Key {
    match name {
        "cmd_r" => Key { code: 54, modifier_bit: Some(0x10) },   // NX_DEVICERCMDKEYMASK
        "ctrl_r" => Key { code: 62, modifier_bit: Some(0x2000) }, // NX_DEVICERCTLKEYMASK
        "f13" => Key { code: 105, modifier_bit: None },
        _ => Key { code: 61, modifier_bit: Some(0x40) },          // alt_r, NX_DEVICERALTKEYMASK
    }
}

/// Handle to the listener thread. The key can be changed while it runs.
pub struct Hotkey {
    key: Arc<Mutex<Key>>,
    run_loop: CFRunLoop,
}

// The CFRunLoop handle is only used to stop the loop, which is thread-safe.
unsafe impl Send for Hotkey {}

impl Hotkey {
    /// Start watching `key_name`; `on_change(true)` on press, `on_change(false)` on release.
    /// Fails if macOS doesn't allow the event tap (Input Monitoring not granted).
    pub fn start(key_name: &str, on_change: impl Fn(bool) + Send + 'static) -> Result<Hotkey, String> {
        let key = Arc::new(Mutex::new(key_for(key_name)));
        let (tx, rx) = mpsc::channel();
        let thread_key = key.clone();
        thread::spawn(move || {
            let down = AtomicBool::new(false);
            // The tap's own mach port, so the callback can re-enable a tap macOS disabled.
            let port: Arc<AtomicPtr<std::ffi::c_void>> = Arc::new(AtomicPtr::new(std::ptr::null_mut()));
            let cb_port = port.clone();
            let tap = CGEventTap::new(
                CGEventTapLocation::Session,
                CGEventTapPlacement::TailAppendEventTap,
                CGEventTapOptions::ListenOnly,
                vec![CGEventType::FlagsChanged, CGEventType::KeyDown, CGEventType::KeyUp],
                move |_, kind, event| {
                    if matches!(kind, CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput) {
                        let p = cb_port.load(Ordering::Relaxed);
                        if !p.is_null() {
                            unsafe { CGEventTapEnable(p, true) };
                        }
                        return CallbackResult::Keep;
                    }
                    let key = *thread_key.lock().unwrap();
                    if event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) != key.code {
                        return CallbackResult::Keep;
                    }
                    let pressed = match (kind, key.modifier_bit) {
                        (CGEventType::FlagsChanged, Some(bit)) => event.get_flags().bits() & bit != 0,
                        (CGEventType::KeyDown, None) => true,
                        (CGEventType::KeyUp, None) => false,
                        _ => return CallbackResult::Keep,
                    };
                    if down.swap(pressed, Ordering::Relaxed) != pressed {
                        on_change(pressed);
                    }
                    CallbackResult::Keep
                },
            );
            let tap = match tap {
                Ok(tap) => tap,
                Err(()) => {
                    let _ = tx.send(Err("macOS refused the key listener (allow Input Monitoring)".to_string()));
                    return;
                }
            };
            port.store(tap.mach_port().as_concrete_TypeRef() as *mut _, Ordering::Relaxed);
            let source = tap.mach_port().create_runloop_source(0).expect("run loop source");
            let run_loop = CFRunLoop::get_current();
            unsafe { run_loop.add_source(&source, kCFRunLoopCommonModes) };
            tap.enable();
            let _ = tx.send(Ok(run_loop));
            CFRunLoop::run_current();
        });
        let run_loop = rx.recv().map_err(|_| "key listener thread died".to_string())??;
        Ok(Hotkey { key, run_loop })
    }

    pub fn set_key(&self, key_name: &str) {
        *self.key.lock().unwrap() = key_for(key_name);
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        self.run_loop.stop();
    }
}

use core_foundation::base::TCFType;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapEnable(tap: *mut std::ffi::c_void, enable: bool);
}
