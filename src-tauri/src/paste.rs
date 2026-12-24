use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use arboard::Clipboard;
use tauri::AppHandle;

pub fn paste(app: &AppHandle, text: &str, target_pid: Option<i32>) -> Result<()> {
    let text = text.to_string();
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let result = paste_on_main(&text, target_pid);
        let _ = tx.send(result);
    })
    .map_err(|e| anyhow!("schedule main-thread paste: {}", e))?;

    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|e| anyhow!("paste worker timed out: {}", e))?
}

pub fn copy_only(app: &AppHandle, text: &str) -> Result<()> {
    let text = text.to_string();
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let result = Clipboard::new()
            .context("clipboard init")
            .and_then(|mut cb| cb.set_text(text).context("clipboard write"));
        let _ = tx.send(result);
    })
    .map_err(|e| anyhow!("schedule main-thread copy: {}", e))?;

    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|e| anyhow!("copy worker timed out: {}", e))?
}

#[cfg(target_os = "macos")]
pub fn capture_frontmost_pid() -> Option<i32> {
    macos::capture_frontmost_pid()
}

#[cfg(not(target_os = "macos"))]
pub fn capture_frontmost_pid() -> Option<i32> {
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Paste verification only exists on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum PasteOutcome {
    Confirmed,
    Unverified,
    Failed,
}

fn paste_on_main(text: &str, target_pid: Option<i32>) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        macos::ensure_target_active(target_pid);

        let before = macos::read_focused_text(target_pid);
        let field_unreadable = before.is_none();
        let bundle_id = macos::target_bundle_id(target_pid);
        tracing::debug!(
            "paste target={:?} field_readable={}",
            bundle_id,
            !field_unreadable
        );
        // Terminals accept ⌘V reliably but their AX text can't be verified, so
        // running AX insert and/or the typing fallback paints the text twice.
        let is_terminal = bundle_id
            .as_deref()
            .is_some_and(macos::is_terminal_bundle_id);

        // Only use AX insert when the field is readable (Cursor, Notes, etc.).
        // Electron apps (Telegram, Slack) often report AX success without inserting,
        // which blocks the clipboard fallback. Never stop on Unverified for those.
        if !field_unreadable
            && !is_terminal
            && macos::try_ax_insert_text(text, target_pid)
            && macos::measure_paste_outcome(text, before.as_deref(), target_pid)
                == PasteOutcome::Confirmed
        {
            tracing::info!("paste via accessibility insert ({})", text.len());
            return Ok(());
        }

        let mut clipboard = Clipboard::new().context("clipboard init")?;
        let previous = clipboard.get_text().ok();
        clipboard
            .set_text(text.to_string())
            .context("clipboard write")?;

        thread::sleep(Duration::from_millis(30));
        macos::synth_paste_cgevent(target_pid).context("synth paste")?;
        thread::sleep(Duration::from_millis(250));

        let mut outcome = macos::measure_paste_outcome(text, before.as_deref(), target_pid);
        if should_type_fallback(outcome, is_terminal) {
            tracing::debug!("clipboard paste failed; trying direct typing");
            macos::type_text_directly(text).context("direct typing")?;
            outcome = macos::measure_paste_outcome(text, before.as_deref(), target_pid);
            tracing::info!("paste via direct typing ({}, {:?})", text.len(), outcome);
        } else {
            tracing::info!("paste via clipboard+cmd+v ({}, {:?})", text.len(), outcome);
        }

        restore_clipboard_unless_confirmed(&mut clipboard, previous.as_deref(), outcome);

        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = target_pid;
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && paste_wayland(text).is_ok() {
            return Ok(());
        }

        // No field verification off macOS, so the transcript stays on the
        // clipboard (the previous contents are not restored).
        Clipboard::new()
            .context("clipboard init")?
            .set_text(text.to_string())
            .context("clipboard write")?;
        thread::sleep(Duration::from_millis(30));
        synth_paste_enigo().context("synth paste")?;
        thread::sleep(Duration::from_millis(50));
        tracing::info!("paste via clipboard+ctrl+v ({})", text.len());
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
fn paste_wayland(text: &str) -> Result<()> {
    let mut child = std::process::Command::new("wl-copy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("wl-copy spawn")?;

    {
        use std::io::Write;
        let stdin = child
            .stdin
            .as_mut()
            .ok_or_else(|| anyhow!("wl-copy stdin unavailable"))?;
        stdin
            .write_all(text.as_bytes())
            .context("wl-copy stdin write")?;
    }

    let status = child.wait().context("wl-copy wait")?;
    if !status.success() {
        return Err(anyhow!("wl-copy exited with {status}"));
    }

    thread::sleep(Duration::from_millis(30));
    synth_paste_wtype().context("wtype paste")?;
    thread::sleep(Duration::from_millis(50));
    tracing::info!("paste via wl-copy+wtype ({})", text.len());
    Ok(())
}

// Paste verification only exists on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn restore_clipboard_unless_confirmed(
    clipboard: &mut Clipboard,
    previous: Option<&str>,
    outcome: PasteOutcome,
) {
    if should_restore_previous_clipboard(outcome) {
        if let Some(prev) = previous {
            let _ = clipboard.set_text(prev.to_string());
        }
        return;
    }

    tracing::info!(
        "paste {:?}; transcript left on clipboard for manual paste",
        outcome
    );
}

// Paste verification only exists on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn should_restore_previous_clipboard(outcome: PasteOutcome) -> bool {
    outcome == PasteOutcome::Confirmed
}

/// Type the transcript only when the field was readable and ⌘V visibly didn't land.
/// Unverified (browsers, many web fields) usually means ⌘V worked, so typing again
/// doubles the text; the transcript stays on the clipboard for a manual paste instead.
// Paste verification only exists on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn should_type_fallback(outcome: PasteOutcome, is_terminal: bool) -> bool {
    !is_terminal && outcome == PasteOutcome::Failed
}

#[cfg(not(target_os = "macos"))]
fn synth_paste_enigo() -> Result<()> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && synth_paste_wtype().is_ok() {
        return Ok(());
    }

    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    let mut enigo = Enigo::new(&Settings::default()).context("enigo init")?;
    enigo.key(Key::Control, Direction::Press)?;
    enigo.key(Key::Unicode('v'), Direction::Click)?;
    enigo.key(Key::Control, Direction::Release)?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn synth_paste_wtype() -> Result<()> {
    let status = std::process::Command::new("wtype")
        .args(["-M", "ctrl", "-k", "v", "-m", "ctrl"])
        .status()
        .context("wtype ctrl+v")?;

    if status.success() {
        tracing::info!("paste shortcut via wtype");
        Ok(())
    } else {
        Err(anyhow!("wtype exited with {status}"))
    }
}

/// Press Enter/Return (used by the "auto-submit after dictation" option).
pub fn press_enter(app: &AppHandle) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(press_enter_sync());
    })
    .map_err(|e| anyhow!("schedule main-thread enter: {}", e))?;

    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|e| anyhow!("enter worker timed out: {}", e))?
}

fn press_enter_sync() -> Result<()> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    let mut enigo = Enigo::new(&Settings::default()).context("enigo init")?;
    enigo.key(Key::Return, Direction::Click)?;
    Ok(())
}

// Paste verification only exists on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn classify_paste_result(
    expected: &str,
    before: Option<&str>,
    after: Option<&str>,
) -> PasteOutcome {
    let expected = expected.trim();
    if expected.is_empty() {
        return PasteOutcome::Confirmed;
    }

    let Some(after) = after else {
        return PasteOutcome::Unverified;
    };
    let after = after.trim();

    if !after.contains(expected) {
        return PasteOutcome::Failed;
    }

    if let Some(before) = before.map(str::trim) {
        if after == before {
            return PasteOutcome::Failed;
        }
        if after.len() <= before.len() && after.ends_with(expected) {
            return PasteOutcome::Failed;
        }
    }

    PasteOutcome::Confirmed
}

#[cfg(target_os = "macos")]
#[allow(deprecated)]
mod macos {
    use std::ffi::c_void;

    use anyhow::{Context, Result};
    use core_foundation::base::{CFRelease, CFType, CFTypeRef, TCFType};
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use enigo::{Enigo, Keyboard, Settings};
    use objc::{class, msg_send, sel, sel_impl};
    use std::thread;
    use std::time::Duration;

    use super::{classify_paste_result, PasteOutcome};

    const AX_ERROR_SUCCESS: i32 = 0;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateSystemWide() -> *mut c_void;
        fn AXUIElementCreateApplication(pid: i32) -> *mut c_void;
        fn AXUIElementCopyAttributeValue(
            element: *mut c_void,
            attribute: CFStringRef,
            value: *mut CFTypeRef,
        ) -> i32;
        fn AXUIElementCopyParameterizedAttributeValue(
            element: *mut c_void,
            attribute: CFStringRef,
            parameter: CFTypeRef,
            value: *mut CFTypeRef,
        ) -> i32;
        fn AXUIElementSetAttributeValue(
            element: *mut c_void,
            attribute: CFStringRef,
            value: CFTypeRef,
        ) -> i32;
        fn AXValueCreate(type_: u32, value: *const c_void) -> *mut c_void;
    }

    #[allow(non_upper_case_globals)]
    const kAXValueCFRangeType: u32 = 5;

    type CFStringRef = *const core_foundation::string::__CFString;

    /// An owned (+1) CoreFoundation/AX reference, released on drop.
    struct AxElement(*mut c_void);

    impl AxElement {
        fn new(ptr: *mut c_void) -> Self {
            Self(ptr)
        }

        fn as_ptr(&self) -> *mut c_void {
            self.0
        }
    }

    impl Drop for AxElement {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0 as CFTypeRef) };
            }
        }
    }

    pub fn capture_frontmost_pid() -> Option<i32> {
        use cocoa::base::id;

        unsafe {
            let workspace: id = msg_send![class!(NSWorkspace), sharedWorkspace];
            let front: id = msg_send![workspace, frontmostApplication];
            if front.is_null() {
                return None;
            }
            let pid: i32 = msg_send![front, processIdentifier];
            let self_pid = std::process::id() as i32;
            if pid == self_pid || pid <= 0 {
                None
            } else {
                Some(pid)
            }
        }
    }

    pub fn ensure_target_active(target_pid: Option<i32>) {
        let Some(pid) = target_pid else {
            return;
        };
        if capture_frontmost_pid() == Some(pid) {
            return;
        }
        if reactivate_app(pid) {
            thread::sleep(Duration::from_millis(80));
        }
    }

    pub fn target_bundle_id(target_pid: Option<i32>) -> Option<String> {
        target_pid.and_then(bundle_id_for_pid)
    }

    pub fn is_terminal_bundle_id(bundle_id: &str) -> bool {
        matches!(
            bundle_id,
            "com.apple.Terminal"
                | "com.googlecode.iterm2"
                | "net.kovidgoyal.kitty"
                | "com.github.wez.wezterm"
                | "io.alacritty"
                | "org.alacritty"
                | "co.zeit.hyper"
                | "com.mitchellh.ghostty"
        ) || bundle_id.starts_with("dev.warp.Warp")
    }

    pub fn synth_paste_cgevent(target_pid: Option<i32>) -> Result<()> {
        use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, CGKeyCode};
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

        const KEY_V: CGKeyCode = 0x09;

        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| anyhow::anyhow!("CGEventSource init failed"))?;

        let key_down = CGEvent::new_keyboard_event(source.clone(), KEY_V, true)
            .map_err(|_| anyhow::anyhow!("paste key down failed"))?;
        key_down.set_flags(CGEventFlags::CGEventFlagCommand);

        let key_up = CGEvent::new_keyboard_event(source, KEY_V, false)
            .map_err(|_| anyhow::anyhow!("paste key up failed"))?;
        key_up.set_flags(CGEventFlags::CGEventFlagCommand);

        if let Some(pid) = target_pid.filter(|pid| *pid > 0) {
            key_down.post_to_pid(pid);
            thread::sleep(Duration::from_millis(5));
            key_up.post_to_pid(pid);
        } else {
            key_down.post(CGEventTapLocation::HID);
            thread::sleep(Duration::from_millis(5));
            key_up.post(CGEventTapLocation::HID);
        }

        Ok(())
    }

    /// `NSRunningApplication` for `pid`, if it is still running.
    unsafe fn running_app(pid: i32) -> Option<cocoa::base::id> {
        let app: cocoa::base::id =
            msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
        (!app.is_null()).then_some(app)
    }

    fn reactivate_app(pid: i32) -> bool {
        const NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS: u64 = 1 << 1;

        unsafe {
            let Some(app) = running_app(pid) else {
                return false;
            };
            let ok: bool = msg_send![
                app,
                activateWithOptions: NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS
            ];
            if ok {
                tracing::debug!("reactivated target app pid={pid}");
            }
            ok
        }
    }

    fn bundle_id_for_pid(pid: i32) -> Option<String> {
        use cocoa::base::id;
        use std::ffi::CStr;

        unsafe {
            let app = running_app(pid)?;
            let bundle: id = msg_send![app, bundleIdentifier];
            if bundle.is_null() {
                return None;
            }
            let cstr: *const i8 = msg_send![bundle, UTF8String];
            if cstr.is_null() {
                return None;
            }
            Some(CStr::from_ptr(cstr).to_string_lossy().into_owned())
        }
    }

    pub fn read_focused_text(target_pid: Option<i32>) -> Option<String> {
        focused_element(target_pid).and_then(read_element_tree_text)
    }

    fn read_element_tree_text(mut current: AxElement) -> Option<String> {
        for _ in 0..4 {
            if let Some(text) = read_element_text(current.as_ptr()) {
                if !text.trim().is_empty() {
                    return Some(text);
                }
            }
            current = parent_element(current.as_ptr())?;
        }
        None
    }

    /// Copy an AX attribute. The returned reference is owned (+1) by the caller.
    unsafe fn ax_copy_attr(element: *mut c_void, name: &str) -> Option<CFTypeRef> {
        let attr = CFString::new(name);
        let mut value: CFTypeRef = std::ptr::null_mut();
        let status = AXUIElementCopyAttributeValue(
            element,
            attr.as_concrete_TypeRef() as CFStringRef,
            &mut value,
        );
        (status == AX_ERROR_SUCCESS && !value.is_null()).then_some(value)
    }

    fn parent_element(element: *mut c_void) -> Option<AxElement> {
        unsafe { ax_copy_attr(element, "AXParent") }.map(|p| AxElement::new(p as *mut c_void))
    }

    pub fn measure_paste_outcome(
        expected: &str,
        before: Option<&str>,
        target_pid: Option<i32>,
    ) -> PasteOutcome {
        thread::sleep(Duration::from_millis(80));
        let after = read_focused_text(target_pid);
        classify_paste_result(expected, before, after.as_deref())
    }

    pub fn try_ax_insert_text(text: &str, target_pid: Option<i32>) -> bool {
        if text.is_empty() {
            return false;
        }

        let Some(focused) = focused_element(target_pid) else {
            return false;
        };

        let text_cf = CFString::new(text);

        unsafe {
            let selected_attr = CFString::new("AXSelectedText");
            AXUIElementSetAttributeValue(
                focused.as_ptr(),
                selected_attr.as_concrete_TypeRef() as CFStringRef,
                text_cf.as_concrete_TypeRef() as CFTypeRef,
            ) == AX_ERROR_SUCCESS
        }
    }

    pub fn type_text_directly(text: &str) -> Result<()> {
        let mut enigo = Enigo::new(&Settings::default()).context("enigo init")?;
        enigo.text(text).context("enigo text")?;
        Ok(())
    }

    fn focused_element(target_pid: Option<i32>) -> Option<AxElement> {
        unsafe {
            if let Some(pid) = target_pid {
                let root = AxElement::new(AXUIElementCreateApplication(pid));
                if let Some(element) = focused_element_for_root(root.as_ptr()) {
                    return Some(element);
                }
            }
            let root = AxElement::new(AXUIElementCreateSystemWide());
            focused_element_for_root(root.as_ptr())
        }
    }

    unsafe fn focused_element_for_root(root: *mut c_void) -> Option<AxElement> {
        if root.is_null() {
            return None;
        }
        ax_copy_attr(root, "AXFocusedUIElement").map(|f| AxElement::new(f as *mut c_void))
    }

    fn read_element_text(element: *mut c_void) -> Option<String> {
        unsafe {
            for attr in ["AXSelectedText", "AXValue", "AXText"] {
                let Some(value) = ax_copy_attr(element, attr) else {
                    continue;
                };
                if let Some(text) = cf_type_to_string(value) {
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
            read_ax_full_text(element)
        }
    }

    fn read_ax_full_text(element: *mut c_void) -> Option<String> {
        unsafe {
            let count_ref = ax_copy_attr(element, "AXNumberOfCharacters")?;
            // SAFETY: `count_ref` came from `AXUIElementCopyAttributeValue` (Create Rule);
            // take ownership of the +1 reference so it is released exactly once on drop.
            let count = CFType::wrap_under_create_rule(count_ref)
                .downcast_into::<CFNumber>()?
                .to_i64()
                .unwrap_or(0);
            if count <= 0 {
                return None;
            }

            let range = core_foundation::base::CFRange {
                location: 0,
                length: count as isize,
            };
            let range_value =
                AXValueCreate(kAXValueCFRangeType, &range as *const _ as *const c_void);
            if range_value.is_null() {
                return None;
            }
            let _range_guard = AxElement::new(range_value);

            let param_attr = CFString::new("AXStringForRange");
            let mut string_ref: CFTypeRef = std::ptr::null_mut();
            if AXUIElementCopyParameterizedAttributeValue(
                element,
                param_attr.as_concrete_TypeRef() as CFStringRef,
                range_value as CFTypeRef,
                &mut string_ref,
            ) != AX_ERROR_SUCCESS
                || string_ref.is_null()
            {
                return None;
            }
            cf_type_to_string(string_ref).filter(|text| !text.is_empty())
        }
    }

    /// `None` unless `value` really is a string: `AXValue` is a number or boolean on
    /// sliders and checkboxes, and calling CFString functions on those aborts the app.
    ///
    /// # Safety
    /// `value` must be a valid, owned (+1, Create Rule) reference. Ownership is taken
    /// here, so it is released exactly once whatever its type.
    pub unsafe fn cf_type_to_string(value: CFTypeRef) -> Option<String> {
        CFType::wrap_under_create_rule(value)
            .downcast_into::<CFString>()
            .map(|s| s.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_paste_result, PasteOutcome};

    #[test]
    fn confirmed_when_text_appears() {
        assert_eq!(
            classify_paste_result("hello", Some(""), Some("hello")),
            PasteOutcome::Confirmed
        );
    }

    #[test]
    fn unverified_when_field_is_not_readable() {
        assert_eq!(
            classify_paste_result("hello", Some(""), None),
            PasteOutcome::Unverified
        );
    }

    #[test]
    fn failed_when_text_unchanged() {
        assert_eq!(
            classify_paste_result("hello", Some("hello"), Some("hello")),
            PasteOutcome::Failed
        );
    }

    #[test]
    fn restores_clipboard_only_when_paste_confirmed() {
        assert!(super::should_restore_previous_clipboard(
            PasteOutcome::Confirmed
        ));
        assert!(!super::should_restore_previous_clipboard(
            PasteOutcome::Unverified
        ));
        assert!(!super::should_restore_previous_clipboard(
            PasteOutcome::Failed
        ));
    }

    #[test]
    fn types_fallback_only_when_paste_definitely_failed() {
        assert!(super::should_type_fallback(PasteOutcome::Failed, false));
        // Unverified (e.g. browsers hide web fields from AX) usually means ⌘V
        // landed; typing again would double the text.
        assert!(!super::should_type_fallback(
            PasteOutcome::Unverified,
            false
        ));
        assert!(!super::should_type_fallback(PasteOutcome::Confirmed, false));
        assert!(!super::should_type_fallback(PasteOutcome::Failed, true));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn non_string_accessibility_values_are_ignored() {
        use super::macos::cf_type_to_string;
        use core_foundation::base::{CFRetain, CFTypeRef, TCFType};
        use core_foundation::{boolean::CFBoolean, number::CFNumber, string::CFString};

        fn read(value: &impl TCFType) -> Option<String> {
            // `cf_type_to_string` consumes one reference, so hand it its own.
            unsafe { cf_type_to_string(CFRetain(value.as_CFTypeRef()) as CFTypeRef) }
        }

        assert_eq!(read(&CFNumber::from(0.5_f64)), None);
        assert_eq!(read(&CFBoolean::true_value()), None);
        assert_eq!(read(&CFString::new("hola ñ")).as_deref(), Some("hola ñ"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn detects_common_terminal_bundle_ids() {
        use super::macos::is_terminal_bundle_id;

        assert!(is_terminal_bundle_id("com.apple.Terminal"));
        assert!(is_terminal_bundle_id("com.googlecode.iterm2"));
        assert!(is_terminal_bundle_id("dev.warp.Warp-Stable"));
        assert!(is_terminal_bundle_id("com.mitchellh.ghostty"));
        assert!(!is_terminal_bundle_id("com.apple.Safari"));
        assert!(!is_terminal_bundle_id("com.invisionnaire.dictaflow"));
    }
}
