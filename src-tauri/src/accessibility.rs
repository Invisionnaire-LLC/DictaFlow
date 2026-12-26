//! The macOS permission to paste into other apps. The code calls it Accessibility, as macOS
//! did until 27.
//!
//! From macOS 27.3 the user can allow all apps, or only some of them. The plain check says yes
//! as soon as one app is allowed, while ⌘V is dropped in all others.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::paste;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
// Other systems need no permission.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Access {
    All,
    /// Only the apps the user chose, from macOS 27.3.
    Chosen,
    Missing,
}

/// What the Permissions page in Settings shows.
#[derive(Serialize)]
pub struct Status {
    access: Access,
    /// What this macOS version calls the permission.
    name: &'static str,
    /// From macOS 27.3 the user has to add DictaFlow to the list.
    add_by_hand: bool,
}

/// `for_all` is the answer for all apps, which only macOS 27.3 and later give.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn access_from(for_any: bool, for_all: Option<bool>) -> Access {
    match (for_any, for_all) {
        (_, Some(true)) | (true, None) => Access::All,
        (true, Some(false)) => Access::Chosen,
        (false, _) => Access::Missing,
    }
}

/// Never cached: it can change at any time.
fn access() -> Access {
    #[cfg(target_os = "macos")]
    {
        access_from(macos::trusted(), macos::trusted_for_all())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Access::All
    }
}

/// Whether macOS lets DictaFlow paste into this app.
pub fn can_paste_into(target: paste::Target) -> bool {
    match access() {
        Access::All => true,
        Access::Missing => false,
        #[cfg(target_os = "macos")]
        Access::Chosen => paste::bundle_id(target).is_some_and(|id| macos::trusted_for(&id)),
        #[cfg(not(target_os = "macos"))]
        Access::Chosen => target.is_some(),
    }
}

/// Open Settings → Permissions after a dictation couldn't be pasted: the pill has no room to
/// say why. Once per start, for people who prefer to paste by hand.
pub fn explain_once(app: &AppHandle) {
    static EXPLAINED: AtomicBool = AtomicBool::new(false);
    if EXPLAINED.swap(true, Ordering::Relaxed) {
        return;
    }
    let app_main = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Err(e) = crate::show_settings_page(&app_main, "settings.html#permissions") {
            tracing::warn!("settings window: {e:?}");
        }
        // For a window that was already open.
        let _ = app_main.emit_to("settings", "show_panel", "permissions");
    });
}

#[tauri::command]
pub fn check_accessibility() -> Status {
    Status {
        access: access(),
        #[cfg(target_os = "macos")]
        name: macos::name(),
        #[cfg(not(target_os = "macos"))]
        name: "Accessibility",
        #[cfg(target_os = "macos")]
        add_by_hand: macos::can_choose_apps(),
        #[cfg(not(target_os = "macos"))]
        add_by_hand: false,
    }
}

/// Have macOS ask for the permission. From 27.3 that may show nothing, so the list opens too.
#[tauri::command]
pub fn prompt_accessibility() {
    #[cfg(target_os = "macos")]
    {
        macos::ask();
        if macos::can_choose_apps() {
            open_accessibility_settings();
        }
    }
}

#[tauri::command]
pub fn open_accessibility_settings() {
    crate::open_privacy_pane("Privacy_Accessibility");
}

#[cfg(target_os = "macos")]
mod macos {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::string::{CFString, CFStringRef};
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::{c_char, c_void, CStr};

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    }

    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    /// The options macOS 27.3 added, `None` before.
    struct Targets {
        key: CFString,
        all: CFString,
    }

    fn targets() -> Option<Targets> {
        Some(Targets {
            key: constant(c"kAXTrustedCheckOptionTargetBundleIdentifier")?,
            all: constant(c"kAXTrustedCheckTargetAllApplications")?,
        })
    }

    /// A string constant, looked up while running so the app still opens on older versions.
    fn constant(name: &CStr) -> Option<CFString> {
        const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
        // SAFETY: both names are `CFStringRef const` in AXUIElement.h, so the symbol's address
        // holds a string that lives as long as the process.
        unsafe {
            let address = dlsym(RTLD_DEFAULT, name.as_ptr()).cast::<CFStringRef>();
            let value = *address.as_ref()?;
            (!value.is_null()).then(|| CFString::wrap_under_get_rule(value))
        }
    }

    fn trusted_with(options: &[(CFString, CFType)]) -> bool {
        let options = CFDictionary::from_CFType_pairs(options);
        unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) }
    }

    /// For at least one app.
    pub fn trusted() -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    pub fn trusted_for_all() -> Option<bool> {
        targets().map(|t| trusted_with(&[(t.key, t.all.as_CFType())]))
    }

    pub fn trusted_for(bundle_id: &str) -> bool {
        targets().is_some_and(|t| trusted_with(&[(t.key, CFString::new(bundle_id).as_CFType())]))
    }

    pub fn can_choose_apps() -> bool {
        targets().is_some()
    }

    pub fn ask() {
        let mut options = vec![(
            CFString::from_static_string("AXTrustedCheckOptionPrompt"),
            CFBoolean::true_value().as_CFType(),
        )];
        if let Some(t) = targets() {
            options.push((t.key, t.all.as_CFType()));
        }
        trusted_with(&options);
    }

    pub fn name() -> &'static str {
        if can_choose_apps() {
            "System & App Protection Override"
        } else if at_least_macos_27() {
            "Device Control and Data Access"
        } else {
            "Accessibility"
        }
    }

    fn at_least_macos_27() -> bool {
        #[repr(C)]
        struct Version(isize, isize, isize);
        unsafe {
            let info: *mut Object = msg_send![class!(NSProcessInfo), processInfo];
            msg_send![info, isOperatingSystemAtLeastVersion: Version(27, 0, 0)]
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn finds_a_constant_only_if_this_macos_has_it() {
            let prompt = constant(c"kAXTrustedCheckOptionPrompt").unwrap();
            assert_eq!(prompt.to_string(), "AXTrustedCheckOptionPrompt");
            assert!(constant(c"kAXNoSuchConstant").is_none());
        }

        #[test]
        fn the_answer_for_all_apps_agrees_with_the_plain_one() {
            // All apps includes any app.
            assert!(trusted() || trusted_for_all() != Some(true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn before_27_3_one_answer_counts_for_all_apps() {
        assert_eq!(access_from(true, None), Access::All);
        assert_eq!(access_from(false, None), Access::Missing);
    }

    #[test]
    fn chosen_apps_are_not_all_apps() {
        assert_eq!(access_from(true, Some(true)), Access::All);
        assert_eq!(access_from(true, Some(false)), Access::Chosen);
        assert_eq!(access_from(false, Some(false)), Access::Missing);
    }
}
