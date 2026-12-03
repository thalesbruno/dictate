//! macOS privacy permissions: checks and the system prompts.
use std::ffi::c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    static kAXTrustedCheckOptionPrompt: *const c_void;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDCheckAccess(request: u32) -> u32;
    fn IOHIDRequestAccess(request: u32) -> bool;
}
const LISTEN_EVENT: u32 = 1; // kIOHIDRequestTypeListenEvent
const GRANTED: u32 = 0; // kIOHIDAccessTypeGranted

/// Accessibility: needed to paste (send ⌘V).
pub fn accessibility() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Input Monitoring: needed to see the push-to-talk key.
pub fn input_monitoring() -> bool {
    unsafe { IOHIDCheckAccess(LISTEN_EVENT) == GRANTED }
}

/// Ask macOS to show its permission prompts. This adds Dictate to the lists in
/// System Settings with its current signature, so the user only flips the switches.
pub fn request_missing() {
    unsafe {
        if !AXIsProcessTrusted() {
            let keys = [kAXTrustedCheckOptionPrompt];
            let values = [kCFBooleanTrue];
            let opts = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            AXIsProcessTrustedWithOptions(opts);
            CFRelease(opts);
        }
        if IOHIDCheckAccess(LISTEN_EVENT) != GRANTED {
            IOHIDRequestAccess(LISTEN_EVENT);
        }
    }
}
