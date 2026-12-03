//! Typing the result: put it on the clipboard, press ⌘V, restore the clipboard.
//! Sending ⌘V needs the Accessibility permission.

use core_graphics::{
    event::{CGEvent, CGEventFlags, CGEventTapLocation},
    event_source::{CGEventSource, CGEventSourceStateID},
};
use std::{thread, time::Duration};

const KEY_V: u16 = 9;

pub fn paste(text: &str) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("clipboard: {e}"))?;
    let previous = clipboard.get_text().ok();
    clipboard.set_text(text).map_err(|e| format!("clipboard: {e}"))?;
    thread::sleep(Duration::from_millis(30));
    press_cmd_v()?;
    // Give the target app time to read the clipboard before restoring it.
    thread::sleep(Duration::from_millis(300));
    if let Some(prev) = previous {
        let _ = clipboard.set_text(prev);
    }
    Ok(())
}

fn press_cmd_v() -> Result<(), String> {
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).map_err(|_| "event source")?;
    for down in [true, false] {
        let e = CGEvent::new_keyboard_event(source.clone(), KEY_V, down).map_err(|_| "keyboard event")?;
        e.set_flags(CGEventFlags::CGEventFlagCommand);
        e.post(CGEventTapLocation::HID);
    }
    Ok(())
}

/// Short system sound, played without blocking.
pub fn sound(name: &str) {
    let _ = std::process::Command::new("afplay").arg(format!("/System/Library/Sounds/{name}.aiff")).spawn();
}
