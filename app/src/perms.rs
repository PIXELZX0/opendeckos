//! macOS privacy permissions the app needs, and asking for them. Other systems need none.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Perm {
    /// Sending shortcuts (Hotkey keys).
    Accessibility,
    /// Opening decks that show up as keyboards (AU05, Ulanzi).
    InputMonitoring,
}

impl Perm {
    pub const ALL: [Perm; 2] = [Perm::Accessibility, Perm::InputMonitoring];

    pub fn title(self) -> &'static str {
        match self {
            Perm::Accessibility => "Accessibility",
            Perm::InputMonitoring => "Input Monitoring",
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Perm::Accessibility => "Lets Hotkey keys send shortcuts to other apps.",
            Perm::InputMonitoring => "Lets OpenDeck OS read decks that connect as a keyboard.",
        }
    }

    /// The permissions not granted yet.
    pub fn missing() -> Vec<Perm> {
        Perm::ALL.into_iter().filter(|p| !p.granted()).collect()
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::Perm;
    use std::ffi::c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
        static kAXTrustedCheckOptionPrompt: *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        fn CFDictionaryCreate(
            alloc: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            n: isize,
            key_cb: *const u8,
            value_cb: *const u8,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }
    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOHIDCheckAccess(request: u32) -> u32;
        fn IOHIDRequestAccess(request: u32) -> bool;
    }
    const LISTEN_EVENT: u32 = 1; // kIOHIDRequestTypeListenEvent
    const GRANTED: u32 = 0; // kIOHIDAccessTypeGranted

    impl Perm {
        pub fn granted(self) -> bool {
            match self {
                Perm::Accessibility => unsafe { AXIsProcessTrusted() },
                Perm::InputMonitoring => unsafe { IOHIDCheckAccess(LISTEN_EVENT) == GRANTED },
            }
        }

        /// Shows the system prompt, which also lists the app in System Settings.
        /// macOS prompts once per app; after that only System Settings can grant it.
        pub fn request(self) {
            match self {
                Perm::Accessibility => unsafe {
                    let (k, v) = (kAXTrustedCheckOptionPrompt, kCFBooleanTrue);
                    let opts = CFDictionaryCreate(std::ptr::null(), &k, &v, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
                    AXIsProcessTrustedWithOptions(opts);
                    CFRelease(opts);
                },
                // May wait for the user's answer: keep it off the UI thread.
                Perm::InputMonitoring => {
                    std::thread::spawn(|| unsafe { IOHIDRequestAccess(LISTEN_EVENT) });
                }
            }
        }

        pub fn open_settings(self) {
            let pane = match self {
                Perm::Accessibility => "Privacy_Accessibility",
                Perm::InputMonitoring => "Privacy_ListenEvent",
            };
            let _ = open::that(format!("x-apple.systempreferences:com.apple.preference.security?{pane}"));
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Perm {
    pub fn granted(self) -> bool {
        true
    }
    pub fn request(self) {}
    pub fn open_settings(self) {}
}
