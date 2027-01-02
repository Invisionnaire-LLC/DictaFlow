use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use arboard::Clipboard;
use once_cell::sync::Lazy;
use regex::Regex;
use tauri::AppHandle;

/// How long a dictation waits on the clipboard for the user to paste it by hand.
const TIME_TO_PASTE_BY_HAND: Duration = Duration::from_secs(5 * 60);

/// The only place a dictation may be pasted, because it started there: an app on a Mac (its
/// process id), a window elsewhere. `None` if that was DictaFlow on a Mac, or isn't known.
#[cfg(target_os = "macos")]
pub type Target = Option<i32>;
#[cfg(not(target_os = "macos"))]
pub type Target = Option<u64>;

/// What became of a dictation that was to be pasted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Paste verification only exists on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum PasteOutcome {
    Confirmed,
    Unverified,
    Failed,
    /// Its target isn't in front any more, so it was only copied.
    Copied,
}

/// A paste that is over, and when the text was sent: checking whether it arrived takes longer.
pub struct Pasted {
    pub outcome: PasteOutcome,
    pub at: Instant,
}

impl From<PasteOutcome> for Pasted {
    fn from(outcome: PasteOutcome) -> Self {
        let at = Instant::now();
        Self { outcome, at }
    }
}

pub fn paste(app: &AppHandle, text: &str, target: Target) -> Result<Pasted> {
    if text.is_empty() {
        return Ok(PasteOutcome::Failed.into());
    }
    let text = text.to_string();
    on_main_thread(app, "paste", Duration::from_secs(10), move |app| {
        paste_on_main(app, &text, target)
    })
}

/// Copy text because the user asked for it.
pub fn copy_only(app: &AppHandle, text: &str) -> Result<()> {
    let text = text.to_string();
    on_main_thread(app, "copy", Duration::from_secs(5), move |_| {
        Clipboard::new()
            .context("clipboard init")?
            .set_text(text)
            .context("clipboard write")
    })
}

/// Copy a dictation that can't be pasted, for the user to paste by hand.
pub fn copy_dictation(app: &AppHandle, text: &str) -> Result<()> {
    let text = text.to_string();
    on_main_thread(app, "copy", Duration::from_secs(5), move |app| {
        copy_privately(app, &text).map(drop)
    })
}

/// Run `work` on the main thread, which clipboard and keyboard calls need, and wait for it.
fn on_main_thread<T: Send + 'static>(
    app: &AppHandle,
    name: &str,
    limit: Duration,
    work: impl FnOnce(&AppHandle) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(work(&handle));
    })
    .map_err(|e| anyhow!("schedule main-thread {name}: {e}"))?;

    rx.recv_timeout(limit)
        .map_err(|e| anyhow!("{name} worker timed out: {e}"))?
}

/// Put a dictation on this computer's clipboard. Clipboard managers, clipboard history
/// and clipboards shared with other devices are told to skip it, and it is cleared after
/// `TIME_TO_PASTE_BY_HAND` unless something else took its place. Returns the change count.
#[cfg(target_os = "macos")]
fn copy_privately(app: &AppHandle, text: &str) -> Result<isize> {
    let change = pasteboard::write_private_text(pasteboard::general(), text)
        .ok_or_else(|| anyhow!("clipboard write"))?;
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(TIME_TO_PASTE_BY_HAND);
        let _ = app.run_on_main_thread(move || {
            pasteboard::clear_if_unchanged(pasteboard::general(), change);
        });
    });
    Ok(change)
}

/// See the macOS version. On Wayland this is only used when `paste_wayland` fails.
#[cfg(not(target_os = "macos"))]
fn copy_privately(_: &AppHandle, text: &str) -> Result<()> {
    let mut clipboard = Clipboard::new().context("clipboard init")?;
    #[cfg(windows)]
    let set = arboard::SetExtWindows::exclude_from_monitoring(clipboard.set());
    #[cfg(not(windows))]
    let set = arboard::SetExtLinux::exclude_from_history(clipboard.set());
    set.text(text).context("clipboard write")?;

    let text = text.to_string();
    thread::spawn(move || {
        // `clipboard` has to live this long, because on X11 the text goes when it does.
        thread::sleep(TIME_TO_PASTE_BY_HAND);
        if clipboard.get_text().is_ok_and(|now| now == text) {
            let _ = clipboard.clear();
        }
    });
    Ok(())
}

/// The app or window in front.
#[cfg(target_os = "macos")]
pub fn target_in_front() -> Target {
    macos::capture_frontmost_pid()
}

#[cfg(windows)]
pub fn target_in_front() -> Target {
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> usize;
    }
    let window = unsafe { GetForegroundWindow() };
    (window != 0).then_some(window as u64)
}

#[cfg(target_os = "linux")]
pub fn target_in_front() -> Target {
    linux::wayland_window_in_front()
        .map(|window| window.id)
        .or_else(linux::x11_window_in_front)
}

/// The title of the window a dictation goes into, which tells one chat from another in the
/// same window. `None` if it isn't known, and for terminals, which change theirs all the time.
#[cfg(target_os = "macos")]
pub fn window_title(target: Target) -> Option<String> {
    target
        .filter(|pid| !is_terminal(*pid))
        .and_then(macos::window_title)
}

#[cfg(windows)]
pub fn window_title(target: Target) -> Option<String> {
    #[link(name = "user32")]
    extern "system" {
        fn GetWindowTextW(window: usize, text: *mut u16, max: i32) -> i32;
        fn GetClassNameW(window: usize, name: *mut u16, max: i32) -> i32;
    }
    let read = |get: unsafe extern "system" fn(usize, *mut u16, i32) -> i32| {
        let mut text = [0u16; 512];
        let len = unsafe { get(target? as usize, text.as_mut_ptr(), text.len() as i32) };
        (len > 0).then(|| String::from_utf16_lossy(&text[..len as usize]))
    };
    if read(GetClassNameW).is_some_and(|class| is_terminal_name(&class)) {
        return None;
    }
    read(GetWindowTextW)
}

#[cfg(target_os = "linux")]
pub fn window_title(target: Target) -> Option<String> {
    let window = linux::window(target?)?;
    (!is_terminal_name(&window.app)).then_some(window.title)
}

/// Whether a window belongs to a terminal, by its class (Windows, X11) or app id (Wayland).
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn is_terminal_name(name: &str) -> bool {
    let name = name.to_lowercase();
    // "term" covers xterm, GNOME Terminal, WezTerm and most others. The rest are Windows'
    // own two, PuTTY, Git Bash and terminals with names of their own.
    [
        "term",
        "console",
        "cascadia",
        "putty",
        "mintty",
        "konsole",
        "kitty",
        "alacritty",
        "ghostty",
        "tilix",
        "rxvt",
        "ptyxis",
    ]
    .iter()
    .any(|part| name.contains(part))
        || ["foot", "footclient", "st", "st-256color"].contains(&name.as_str())
}

/// Whether a window still shows the same chat or document. Counts of new messages and marks
/// for unsaved changes come and go by themselves: "(3) Ana", "● notes.md".
fn is_same_title(before: &str, after: &str) -> bool {
    static MARKS: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"^(?:[\s*●•!]|\(\d+\+?\))+| - \d+ new items?").expect("valid regex")
    });
    MARKS.replace_all(before, "") == MARKS.replace_all(after, "")
}

#[cfg(target_os = "macos")]
pub fn is_terminal(pid: i32) -> bool {
    bundle_id(Some(pid)).is_some_and(|id| macos::is_terminal_bundle_id(&id))
}

#[cfg(target_os = "macos")]
pub fn bundle_id(target: Target) -> Option<String> {
    macos::target_bundle_id(target)
}

/// Bring an app back to the front.
#[cfg(target_os = "macos")]
pub fn activate(pid: Option<i32>) {
    macos::ensure_target_active(pid);
}

/// The whole text of the text box in use in an app, and of what surrounds it. Apps differ
/// in which of these has the text. Empty for password fields.
#[cfg(target_os = "macos")]
pub fn field_texts(pid: i32) -> Vec<String> {
    macos::field_texts(pid)
}

#[cfg(target_os = "macos")]
fn paste_on_main(app: &AppHandle, text: &str, target_pid: Target) -> Result<Pasted> {
    if macos::is_gone(target_pid) {
        copy_privately(app, text)?;
        return Ok(PasteOutcome::Copied.into());
    }
    macos::ensure_target_active(target_pid);

    let before = macos::read_focused_text(target_pid);
    // Terminals accept ⌘V reliably but their AX text can't be verified, so the
    // typing fallback would paint the text twice.
    let is_terminal =
        macos::target_bundle_id(target_pid).is_some_and(|id| macos::is_terminal_bundle_id(&id));
    // Not which app it is: the log shouldn't tell where the user dictates.
    tracing::debug!(
        "paste target: terminal={is_terminal} field_readable={}",
        before.is_some()
    );

    let board = pasteboard::general();
    let previous = pasteboard::Snapshot::take(board);
    let transcript_change = copy_privately(app, text)?;

    thread::sleep(Duration::from_millis(30));
    macos::synth_paste_cgevent(target_pid).context("synth paste")?;
    let mut at = Instant::now();
    thread::sleep(Duration::from_millis(250));

    let mut outcome = macos::measure_paste_outcome(text, before.as_deref(), target_pid);
    if should_type_fallback(outcome, is_terminal) {
        if target_pid.is_some_and(|pid| !macos::is_in_front(pid)) {
            return Ok(PasteOutcome::Copied.into());
        }
        tracing::debug!("clipboard paste failed; trying direct typing");
        macos::type_text_directly(text).context("direct typing")?;
        at = Instant::now();
        outcome = macos::measure_paste_outcome(text, before.as_deref(), target_pid);
        tracing::info!("paste via direct typing ({}, {:?})", text.len(), outcome);
    } else {
        tracing::info!("paste via clipboard+cmd+v ({}, {:?})", text.len(), outcome);
    }

    finish_clipboard(board, previous, transcript_change, outcome);

    // What a terminal shows is no proof that the paste failed.
    if is_terminal && outcome == PasteOutcome::Failed {
        outcome = PasteOutcome::Unverified;
    }
    Ok(Pasted { outcome, at })
}

/// No field verification off macOS, so the transcript stays on the clipboard (the
/// previous contents are not restored).
#[cfg(not(target_os = "macos"))]
fn paste_on_main(app: &AppHandle, text: &str, target: Target) -> Result<Pasted> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        if let Ok(pasted) = paste_wayland(text, target) {
            return Ok(pasted);
        }
    }

    copy_privately(app, text)?;
    thread::sleep(Duration::from_millis(30));
    if target_in_front() != target {
        return Ok(PasteOutcome::Copied.into());
    }
    synth_paste_enigo().context("synth paste")?;
    let pasted = PasteOutcome::Unverified.into();
    thread::sleep(Duration::from_millis(50));
    tracing::info!("paste via clipboard+ctrl+v ({})", text.len());
    Ok(pasted)
}

#[cfg(not(target_os = "macos"))]
fn paste_wayland(text: &str, target: Target) -> Result<Pasted> {
    // Hidden from clipboard managers, which older versions of wl-copy can't do.
    wl_copy(&["--sensitive"], text).or_else(|_| wl_copy(&[], text))?;

    thread::sleep(Duration::from_millis(30));
    if target_in_front() != target {
        return Ok(PasteOutcome::Copied.into());
    }
    synth_paste_wtype().context("wtype paste")?;
    let pasted = PasteOutcome::Unverified.into();
    thread::sleep(Duration::from_millis(50));
    tracing::info!("paste via wl-copy+wtype ({})", text.len());
    Ok(pasted)
}

#[cfg(not(target_os = "macos"))]
fn wl_copy(args: &[&str], text: &str) -> Result<()> {
    use std::io::Write;

    let mut child = std::process::Command::new("wl-copy")
        .args(args)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("wl-copy spawn")?;
    let written = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("wl-copy stdin unavailable"))?
        .write_all(text.as_bytes());

    let status = child.wait().context("wl-copy wait")?;
    if !status.success() {
        return Err(anyhow!("wl-copy exited with {status}"));
    }
    written.context("wl-copy stdin write")
}

/// Put the previous contents back after a confirmed paste; otherwise leave the
/// transcript there. `transcript_change` is the change count right after writing it.
#[cfg(target_os = "macos")]
fn finish_clipboard(
    board: pasteboard::Board,
    previous: Option<pasteboard::Snapshot>,
    transcript_change: isize,
    outcome: PasteOutcome,
) {
    if should_restore_previous_clipboard(outcome) {
        if pasteboard::change_count(board) != transcript_change {
            tracing::info!("clipboard changed during the paste; leaving it alone");
        } else if previous.is_some_and(|previous| !previous.restore(board)) {
            tracing::warn!("could not restore the previous clipboard");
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

/// Press Enter/Return (used by the "auto-submit after dictation" option), but only if
/// `target` is known, still in front and, if it had a `title`, still has that one: what is
/// sent can't be taken back. Returns whether it was pressed.
pub fn press_enter(app: &AppHandle, target: Target, title: Option<String>) -> Result<bool> {
    on_main_thread(app, "enter", Duration::from_secs(5), move |_| {
        let moved = title.is_some_and(|before| {
            !window_title(target).is_some_and(|now| is_same_title(&before, &now))
        });
        if moved {
            tracing::info!("the window shows something else now; Enter not pressed");
            return Ok(false);
        }
        if target.is_none() || target_in_front() != target {
            return Ok(false);
        }
        press_enter_sync().map(|()| true)
    })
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
    use core_foundation::boolean::CFBoolean;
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
        fn AXValueCreate(type_: u32, value: *const c_void) -> *mut c_void;
        fn AXUIElementSetMessagingTimeout(element: *mut c_void, seconds: f32) -> i32;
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

    /// Whether the app has quit since, or, if the dictation started in DictaFlow itself,
    /// whether another app is in front now.
    pub fn is_gone(target_pid: Option<i32>) -> bool {
        match target_pid {
            Some(pid) => unsafe { running_app(pid) }.is_none(),
            None => capture_frontmost_pid().is_some(),
        }
    }

    /// Whether an app is in front, according to the app. What `capture_frontmost_pid` says
    /// only changes while the main thread is idle, and during a paste it isn't.
    pub fn is_in_front(pid: i32) -> bool {
        unsafe {
            let app = AxElement::new(AXUIElementCreateApplication(pid));
            ax_copy_attr(app.as_ptr(), "AXFrontmost")
                .and_then(|front| {
                    CFType::wrap_under_create_rule(front).downcast_into::<CFBoolean>()
                })
                .is_some_and(bool::from)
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

    /// A busy app must not hold up reads that repeat or that a dictation waits for.
    const TIMEOUT_SECS: f32 = 0.25;

    pub fn window_title(pid: i32) -> Option<String> {
        unsafe {
            let app = AxElement::new(AXUIElementCreateApplication(pid));
            AXUIElementSetMessagingTimeout(app.as_ptr(), TIMEOUT_SECS);
            let window =
                AxElement::new(ax_copy_attr(app.as_ptr(), "AXFocusedWindow")? as *mut c_void);
            AXUIElementSetMessagingTimeout(window.as_ptr(), TIMEOUT_SECS);
            cf_type_to_string(ax_copy_attr(window.as_ptr(), "AXTitle")?)
                .filter(|title| !title.is_empty())
        }
    }

    pub fn field_texts(pid: i32) -> Vec<String> {
        const MAX_CHARS: i64 = 50_000;

        let mut texts = Vec::new();
        unsafe {
            let root = AxElement::new(AXUIElementCreateApplication(pid));
            AXUIElementSetMessagingTimeout(root.as_ptr(), TIMEOUT_SECS);
            let mut current = focused_element_for_root(root.as_ptr());
            for _ in 0..4 {
                let Some(element) = current else { break };
                let ptr = element.as_ptr();
                AXUIElementSetMessagingTimeout(ptr, TIMEOUT_SECS);
                let subrole = ax_copy_attr(ptr, "AXSubrole").and_then(|v| cf_type_to_string(v));
                if subrole.as_deref() == Some("AXSecureTextField") {
                    return Vec::new();
                }
                if character_count(ptr).unwrap_or(0) <= MAX_CHARS {
                    let text = ax_copy_attr(ptr, "AXValue")
                        .and_then(|v| cf_type_to_string(v))
                        .filter(|text| !text.is_empty())
                        .or_else(|| read_ax_full_text(ptr));
                    texts.extend(text.filter(|text| text.len() as i64 <= MAX_CHARS * 4));
                }
                current = parent_element(ptr);
            }
        }
        texts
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
                // The next one could be in another app.
                if !is_in_front(pid) {
                    return None;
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

    unsafe fn character_count(element: *mut c_void) -> Option<i64> {
        let count_ref = ax_copy_attr(element, "AXNumberOfCharacters")?;
        // SAFETY: `count_ref` came from `AXUIElementCopyAttributeValue` (Create Rule);
        // take ownership of the +1 reference so it is released exactly once on drop.
        CFType::wrap_under_create_rule(count_ref)
            .downcast_into::<CFNumber>()?
            .to_i64()
    }

    fn read_ax_full_text(element: *mut c_void) -> Option<String> {
        unsafe {
            let count = character_count(element)?;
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

#[cfg(target_os = "linux")]
mod linux {
    use std::process::Command;

    use serde_json::Value;

    #[derive(Debug, PartialEq)]
    pub struct Window {
        pub id: u64,
        pub title: String,
        /// The app id, or the class of an X11 window.
        pub app: String,
    }

    impl Window {
        fn new(id: u64, title: &Value, app: &Value) -> Self {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
            Self {
                id,
                title: text(title),
                app: text(app),
            }
        }
    }

    /// A window by its id. On Wayland only the one in front can be found.
    pub fn window(id: u64) -> Option<Window> {
        match wayland_window_in_front() {
            Some(window) => Some(window).filter(|window| window.id == id),
            None => x11_window(id),
        }
        .filter(|window| !window.title.is_empty())
    }

    /// Wayland doesn't tell apps which window is in front, but these compositors have a
    /// command that does.
    pub fn wayland_window_in_front() -> Option<Window> {
        let running = |variable| std::env::var_os(variable).is_some();
        let ask = |command: &str, args: &[&str]| -> Option<Value> {
            let output = Command::new(command).args(args).output().ok()?;
            serde_json::from_slice(&output.stdout).ok()
        };
        if running("NIRI_SOCKET") {
            niri_window(&ask("niri", &["msg", "--json", "focused-window"])?)
        } else if running("SWAYSOCK") {
            sway_window(&ask("swaymsg", &["--raw", "-t", "get_tree"])?)
        } else if running("HYPRLAND_INSTANCE_SIGNATURE") {
            hyprland_window(&ask("hyprctl", &["-j", "activewindow"])?)
        } else {
            None
        }
    }

    pub fn niri_window(window: &Value) -> Option<Window> {
        let id = window["id"].as_u64()?;
        Some(Window::new(id, &window["title"], &window["app_id"]))
    }

    /// Sway answers with all windows, nested in the containers and screens they are in.
    pub fn sway_window(node: &Value) -> Option<Window> {
        if node["focused"] == true {
            let app = match &node["app_id"] {
                Value::Null => &node["window_properties"]["class"],
                app => app,
            };
            return Some(Window::new(node["id"].as_u64()?, &node["name"], app));
        }
        ["nodes", "floating_nodes"]
            .iter()
            .filter_map(|key| node[key].as_array())
            .flatten()
            .find_map(sway_window)
    }

    pub fn hyprland_window(window: &Value) -> Option<Window> {
        let address = window["address"].as_str()?.strip_prefix("0x")?;
        let id = u64::from_str_radix(address, 16).ok()?;
        Some(Window::new(id, &window["title"], &window["class"]))
    }

    fn x11_window(id: u64) -> Option<Window> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

        let (x11, _) = x11rb::connect(None).ok()?;
        let read = |property: u32| -> Option<String> {
            let id = u32::try_from(id).ok()?;
            let reply = x11.get_property(false, id, property, AtomEnum::ANY, 0, 1024);
            let value = reply.ok()?.reply().ok()?.value;
            (!value.is_empty()).then(|| String::from_utf8_lossy(&value).into_owned())
        };
        let utf8_name = x11.intern_atom(false, b"_NET_WM_NAME").ok()?.reply().ok()?;
        // The class is two names, each ending in a zero byte: "xterm\0XTerm\0".
        let class = read(AtomEnum::WM_CLASS.into()).unwrap_or_default();
        Some(Window {
            id,
            title: read(utf8_name.atom).or_else(|| read(AtomEnum::WM_NAME.into()))?,
            app: class.split('\0').nth(1).unwrap_or_default().to_string(),
        })
    }

    /// On Wayland this only knows the windows of X11 apps.
    pub fn x11_window_in_front() -> Option<u64> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

        let (x11, screen) = x11rb::connect(None).ok()?;
        let root = x11.setup().roots.get(screen)?.root;
        let name = b"_NET_ACTIVE_WINDOW";
        let property = x11.intern_atom(false, name).ok()?.reply().ok()?.atom;
        let active = x11
            .get_property(false, root, property, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let window = match active.value32().and_then(|mut value| value.next()) {
            Some(window) => window,
            // The window manager doesn't tell, so take the window that gets the keys.
            None => x11.get_input_focus().ok()?.reply().ok()?.focus,
        };
        // 0 is no window, and 1 whichever one is under the pointer.
        (window > 1).then_some(window.into())
    }
}

/// Saving and restoring everything on a pasteboard, not just its text.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
mod pasteboard {
    use std::time::{Duration, Instant};

    use cocoa::appkit::NSPasteboardTypeString;
    use cocoa::base::id;
    use cocoa::foundation::NSString;
    use objc::rc::{autoreleasepool, StrongPtr};
    use objc::runtime::{BOOL, NO, YES};
    use objc::{class, msg_send, sel, sel_impl};

    /// An `NSPasteboard`.
    pub type Board = id;

    /// Room for a full-screen screenshot of a 6K display (about 80 MB uncompressed).
    const MAX_BYTES: usize = 256 * 1024 * 1024;
    /// Apps like Excel offer many formats and only build each one when it is read.
    const MAX_READ_TIME: Duration = Duration::from_secs(2);

    /// Marks passwords. See nspasteboard.org for this and the other two.
    const CONCEALED: &str = "org.nspasteboard.ConcealedType";
    /// Clipboard managers skip contents with any of these marks.
    const PRIVATE_MARKS: [&str; 3] = [
        CONCEALED,
        "org.nspasteboard.TransientType",
        "org.nspasteboard.AutoGeneratedType",
    ];
    /// `NSPasteboardContentsCurrentHostOnly`: not shared with the user's other devices.
    const THIS_MAC_ONLY: usize = 1;

    pub fn general() -> Board {
        unsafe { msg_send![class!(NSPasteboard), generalPasteboard] }
    }

    /// Goes up every time any app replaces the contents.
    pub fn change_count(board: Board) -> isize {
        unsafe { msg_send![board, changeCount] }
    }

    /// Replace the contents with `text`, for this Mac only and hidden from clipboard
    /// managers. Returns the new change count, or `None` if it could not be written.
    pub fn write_private_text(board: Board, text: &str) -> Option<isize> {
        autoreleasepool(|| unsafe {
            let item = StrongPtr::new(msg_send![class!(NSPasteboardItem), new]);
            let _: BOOL =
                msg_send![*item, setString: *string(text) forType: NSPasteboardTypeString];
            for mark in PRIVATE_MARKS {
                let _: BOOL = msg_send![*item, setString: *string("") forType: *string(mark)];
            }
            let items: id = msg_send![class!(NSArray), arrayWithObject: *item];
            replace_contents(board, items, THIS_MAC_ONLY).then(|| change_count(board))
        })
    }

    /// Empty `board`, unless something was copied after `change`.
    pub fn clear_if_unchanged(board: Board, change: isize) {
        if change_count(board) == change {
            let _: isize = unsafe { msg_send![board, clearContents] };
            tracing::info!("dictation cleared from the clipboard");
        }
    }

    unsafe fn replace_contents(board: Board, items: id, options: usize) -> bool {
        let _: isize = msg_send![board, prepareForNewContentsWithOptions: options];
        let written: BOOL = msg_send![board, writeObjects: items];
        written == YES
    }

    unsafe fn string(text: &str) -> StrongPtr {
        StrongPtr::new(NSString::alloc(cocoa::base::nil).init_str(text))
    }

    /// An `NSArray` of new `NSPasteboardItem`s holding copies of all the data.
    pub struct Snapshot(StrongPtr);

    impl Snapshot {
        /// `None` when there is nothing to put back. Contents over the size or time
        /// limit are reduced to their plain text.
        pub fn take(board: Board) -> Option<Self> {
            Self::take_within(board, MAX_BYTES, MAX_READ_TIME)
        }

        pub fn take_within(board: Board, max_bytes: usize, max_time: Duration) -> Option<Self> {
            autoreleasepool(|| unsafe {
                let copies = StrongPtr::new(msg_send![class!(NSMutableArray), new]);
                if !copy_items(board, *copies, max_bytes, max_time) {
                    tracing::info!("clipboard too large or slow to save; keeping only its text");
                    let _: () = msg_send![*copies, removeAllObjects];
                    let copy = StrongPtr::new(msg_send![class!(NSPasteboardItem), new]);
                    copy_type(board, *copy, NSPasteboardTypeString);
                    copy_type(board, *copy, *string(CONCEALED));
                    add_unless_empty(*copies, *copy);
                }
                (count(*copies) > 0).then_some(Self(copies))
            })
        }

        /// Replace the contents of `board`. Takes `self` because AppKit raises an
        /// exception if the same items are written twice.
        pub fn restore(self, board: Board) -> bool {
            autoreleasepool(|| unsafe {
                // Password managers copy for this Mac only, and it has to stay that way.
                let options = if self.is_concealed() {
                    THIS_MAC_ONLY
                } else {
                    0
                };
                replace_contents(board, *self.0, options)
            })
        }

        unsafe fn is_concealed(&self) -> bool {
            let concealed = string(CONCEALED);
            (0..count(*self.0)).any(|i| {
                let item: id = msg_send![*self.0, objectAtIndex: i];
                let types: id = msg_send![item, types];
                let found: BOOL = msg_send![types, containsObject: *concealed];
                found != NO
            })
        }
    }

    /// Copy every item into `copies`. `false` when a limit was reached first.
    unsafe fn copy_items(board: Board, copies: id, max_bytes: usize, max_time: Duration) -> bool {
        let started = Instant::now();
        let promise = string("com.apple.pasteboard.promised");
        let mut bytes = 0;

        let items: id = msg_send![board, pasteboardItems];
        for i in 0..count(items) {
            let item: id = msg_send![items, objectAtIndex: i];
            let copy = StrongPtr::new(msg_send![class!(NSPasteboardItem), new]);
            let types: id = msg_send![item, types];
            for t in 0..count(types) {
                let kind: id = msg_send![types, objectAtIndex: t];
                // Reading a file promise makes its app write the file, and the
                // promise ends with the old clipboard anyway.
                let promised: BOOL = msg_send![kind, hasPrefix: *promise];
                if promised != NO {
                    continue;
                }
                if started.elapsed() >= max_time {
                    return false;
                }
                bytes += copy_type(item, *copy, kind);
                if bytes > max_bytes {
                    return false;
                }
            }
            add_unless_empty(copies, *copy);
        }
        true
    }

    /// Copy one type's data from an item or pasteboard and return its size. The data
    /// can be nil (its app quit or failed to provide it), and AppKit rejects nil.
    unsafe fn copy_type(from: id, to: id, kind: id) -> usize {
        let data: id = msg_send![from, dataForType: kind];
        if data.is_null() {
            return 0;
        }
        let _: BOOL = msg_send![to, setData: data forType: kind];
        msg_send![data, length]
    }

    unsafe fn add_unless_empty(copies: id, copy: id) {
        if count(msg_send![copy, types]) > 0 {
            let _: () = msg_send![copies, addObject: copy];
        }
    }

    unsafe fn count(array: id) -> usize {
        msg_send![array, count]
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

    #[test]
    fn notices_another_chat_but_not_new_messages() {
        use super::is_same_title;

        for (before, after) in [
            ("Ana - Slack", "Ana - Slack"),
            ("Ana | Discord", "(3) Ana | Discord"),
            ("(9) Ana", "(10+) Ana"),
            ("notes.md", "● notes.md"),
            ("Ana - Work - Slack", "* Ana - Work - 2 new items - Slack"),
        ] {
            assert!(is_same_title(before, after), "{before} / {after}");
        }
        for (before, after) in [
            ("Ana - Slack", "Luis - Slack"),
            ("(2) team-1", "(2) team-2"),
            ("Ana - 1 new item - Slack", "Luis - 1 new item - Slack"),
            ("Ana", ""),
        ] {
            assert!(!is_same_title(before, after), "{before} / {after}");
        }
    }

    #[test]
    fn knows_terminals_by_name() {
        for name in [
            "XTerm",
            "gnome-terminal-server",
            "CASCADIA_HOSTING_WINDOW_CLASS",
            "ConsoleWindowClass",
            "org.wezfurlong.wezterm",
            "foot",
            "st",
        ] {
            assert!(super::is_terminal_name(name), "{name}");
        }
        for name in ["Slack", "discord", "Chrome_WidgetWin_1", "firefox", ""] {
            assert!(!super::is_terminal_name(name), "{name}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_that_quit_is_no_place_to_paste() {
        assert!(super::macos::is_gone(Some(i32::MAX)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_the_window_in_front_on_wayland() {
        use super::linux::{hyprland_window, niri_window, sway_window};
        use serde_json::{json, Value};

        let id = |window: Option<super::linux::Window>| window.map(|window| window.id);
        let chat = niri_window(&json!({"id": 12, "title": "Ana", "app_id": "chat"})).unwrap();
        assert_eq!((chat.id, &*chat.title, &*chat.app), (12, "Ana", "chat"));
        assert_eq!(niri_window(&Value::Null), None);

        let windows = |focused: u64| {
            let window = |id: u64| json!({"id": id, "focused": id == focused, "nodes": []});
            json!({"id": 1, "focused": false, "nodes": [
                {"id": 2, "focused": false, "nodes": [window(5), window(6)],
                 "floating_nodes": [window(7)]},
            ]})
        };
        assert_eq!(id(sway_window(&windows(6))), Some(6));
        assert_eq!(id(sway_window(&windows(7))), Some(7));
        assert_eq!(sway_window(&windows(99)), None);
        let x11 = json!({"id": 3, "focused": true, "name": "Ana", "app_id": null,
            "window_properties": {"class": "Slack"}});
        assert_eq!(sway_window(&x11).unwrap().app, "Slack");

        let window = json!({"address": "0x5a7f3c2b1d40", "mapped": true});
        assert_eq!(id(hyprland_window(&window)), Some(0x5a7f_3c2b_1d40));
        assert_eq!(hyprland_window(&json!({})), None);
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

/// These only use private pasteboards, never the user's clipboard.
#[cfg(all(test, target_os = "macos"))]
#[allow(deprecated)]
mod pasteboard_tests {
    use std::time::Duration;

    use cocoa::base::{id, nil};
    use cocoa::foundation::{NSData, NSString};
    use objc::rc::autoreleasepool;
    use objc::runtime::{BOOL, NO};
    use objc::{class, msg_send, sel, sel_impl};
    use parking_lot::{Mutex, MutexGuard};

    use super::pasteboard::{change_count, clear_if_unchanged, write_private_text, Snapshot};
    use super::{finish_clipboard, PasteOutcome};

    const TEXT: &str = "public.utf8-plain-text";
    const LONG: Duration = Duration::from_secs(60);

    type Items = Vec<Vec<(String, Vec<u8>)>>;

    /// AppKit can crash when several test threads use pasteboards at once, so only one
    /// `TestBoard` exists at a time.
    struct TestBoard(id, #[allow(dead_code)] MutexGuard<'static, ()>);

    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    impl TestBoard {
        fn new(items: &Items) -> Self {
            let turn = ONE_AT_A_TIME.lock();
            let board: id = unsafe {
                let board: id = msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                msg_send![board, retain]
            };
            let board = Self(board, turn);
            board.write(items);
            board
        }

        fn write(&self, items: &Items) {
            autoreleasepool(|| unsafe {
                let objects: id = msg_send![class!(NSMutableArray), array];
                for types in items {
                    let item: id = msg_send![class!(NSPasteboardItem), new];
                    let item: id = msg_send![item, autorelease];
                    for (kind, bytes) in types {
                        let data = NSData::dataWithBytes_length_(
                            nil,
                            bytes.as_ptr().cast(),
                            bytes.len() as u64,
                        );
                        let kind = NSString::alloc(nil).init_str(kind);
                        let kind: id = msg_send![kind, autorelease];
                        let ok: BOOL = msg_send![item, setData: data forType: kind];
                        assert!(ok != NO);
                    }
                    let _: () = msg_send![objects, addObject: item];
                }
                let _: isize = msg_send![self.0, clearContents];
                let ok: BOOL = msg_send![self.0, writeObjects: objects];
                assert!(ok != NO);
            })
        }

        fn read(&self) -> Items {
            autoreleasepool(|| unsafe {
                let items: id = msg_send![self.0, pasteboardItems];
                let count: usize = msg_send![items, count];
                (0..count)
                    .map(|i| {
                        let item: id = msg_send![items, objectAtIndex: i];
                        let types: id = msg_send![item, types];
                        let count: usize = msg_send![types, count];
                        (0..count)
                            .map(|t| {
                                let kind: id = msg_send![types, objectAtIndex: t];
                                let data: id = msg_send![item, dataForType: kind];
                                let name = std::ffi::CStr::from_ptr(kind.UTF8String());
                                let len = data.length() as usize;
                                let bytes = if len == 0 {
                                    Vec::new()
                                } else {
                                    std::slice::from_raw_parts(data.bytes().cast(), len).to_vec()
                                };
                                (name.to_str().unwrap().to_string(), bytes)
                            })
                            .collect()
                    })
                    .collect()
            })
        }
    }

    impl Drop for TestBoard {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![self.0, releaseGlobally];
                let _: () = msg_send![self.0, release];
            }
        }
    }

    fn item(types: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
        types
            .iter()
            .map(|(kind, bytes)| (kind.to_string(), bytes.to_vec()))
            .collect()
    }

    fn transcript() -> Items {
        vec![item(&[(TEXT, b"transcript")])]
    }

    /// An image, two files, and rich text with a private and an empty type.
    fn mixed_contents() -> Items {
        vec![
            item(&[("public.png", b"\x89PNG\0\xff"), ("public.tiff", b"II*\0")]),
            item(&[("public.file-url", b"file:///tmp/a.txt")]),
            item(&[("public.file-url", b"file:///tmp/b.txt")]),
            item(&[
                ("public.rtf", b"{\\rtf1 hola}"),
                (TEXT, "hola ñ".as_bytes()),
                ("dyn.ah62d4rv4gu80u2pxf34063dfsmt1g25tsmwu", b"private"),
                ("org.nspasteboard.ConcealedType", b""),
            ]),
        ]
    }

    #[test]
    fn confirmed_paste_restores_every_item_and_type() {
        for contents in [mixed_contents(), vec![item(&[(TEXT, b"just text")])]] {
            let board = TestBoard::new(&contents);
            // Not `contents`: AppKit offers a UTF-16 text of its own next to RTF.
            let before = board.read();
            assert_eq!(before.len(), contents.len());
            let previous = Snapshot::take(board.0);
            board.write(&transcript());
            let change = change_count(board.0);
            finish_clipboard(board.0, previous, change, PasteOutcome::Confirmed);
            assert_eq!(board.read(), before);
        }
    }

    #[test]
    fn transcript_stays_when_not_confirmed_or_nothing_was_saved() {
        for (contents, outcome) in [
            (mixed_contents(), PasteOutcome::Unverified),
            (mixed_contents(), PasteOutcome::Failed),
            (vec![], PasteOutcome::Confirmed),
        ] {
            let board = TestBoard::new(&contents);
            let previous = Snapshot::take(board.0);
            board.write(&transcript());
            finish_clipboard(board.0, previous, change_count(board.0), outcome);
            assert_eq!(board.read(), transcript());
        }
    }

    #[test]
    fn something_copied_during_the_paste_is_kept() {
        let board = TestBoard::new(&mixed_contents());
        let previous = Snapshot::take(board.0);
        board.write(&transcript());
        let change = change_count(board.0);
        let copied = vec![item(&[(TEXT, b"copied meanwhile")])];
        board.write(&copied);
        finish_clipboard(board.0, previous, change, PasteOutcome::Confirmed);
        assert_eq!(board.read(), copied);
    }

    #[test]
    fn dictations_are_hidden_from_clipboard_managers() {
        let board = TestBoard::new(&mixed_contents());
        let change = write_private_text(board.0, "hola ñ 👋").unwrap();
        assert_eq!(change, change_count(board.0));
        assert_eq!(
            board.read(),
            vec![item(&[
                (TEXT, "hola ñ 👋".as_bytes()),
                ("org.nspasteboard.ConcealedType", b""),
                ("org.nspasteboard.TransientType", b""),
                ("org.nspasteboard.AutoGeneratedType", b""),
            ])]
        );
    }

    #[test]
    fn only_a_dictation_that_is_still_there_is_cleared() {
        let board = TestBoard::new(&vec![]);
        let change = write_private_text(board.0, "transcript").unwrap();
        board.write(&mixed_contents());
        let copied = board.read();
        clear_if_unchanged(board.0, change);
        assert_eq!(board.read(), copied);

        let change = write_private_text(board.0, "transcript").unwrap();
        clear_if_unchanged(board.0, change);
        assert!(board.read().is_empty());
    }

    #[test]
    fn contents_over_a_limit_keep_only_their_text() {
        let text_only = vec![item(&[
            (TEXT, "hola ñ".as_bytes()),
            ("org.nspasteboard.ConcealedType", b""),
        ])];
        for (max_bytes, max_time) in [(10, LONG), (usize::MAX, Duration::ZERO)] {
            let board = TestBoard::new(&mixed_contents());
            let previous = Snapshot::take_within(board.0, max_bytes, max_time).unwrap();
            assert!(previous.restore(board.0));
            assert_eq!(board.read(), text_only);
        }

        let image = TestBoard::new(&vec![item(&[("public.png", b"too large")])]);
        assert!(Snapshot::take_within(image.0, 3, LONG).is_none());
    }

    #[test]
    fn file_promises_are_not_read() {
        let promise = ("com.apple.pasteboard.promised-file-url", &b"x"[..]);
        let board = TestBoard::new(&vec![item(&[promise, (TEXT, b"name")]), item(&[promise])]);
        assert!(Snapshot::take(board.0).unwrap().restore(board.0));
        assert_eq!(board.read(), vec![item(&[(TEXT, b"name")])]);
    }
}
