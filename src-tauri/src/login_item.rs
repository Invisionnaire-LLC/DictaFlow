//! Open DictaFlow at login: a LaunchAgent on macOS, an autostart entry on Linux and a
//! `Run` value in the registry on Windows.

use anyhow::{anyhow, Result};

/// Mac App Store builds are sandboxed and cannot install LaunchAgents.
pub fn launch_at_login_supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        !entry::is_mac_app_store_build()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

pub fn is_enabled() -> bool {
    launch_at_login_supported() && entry::is_current()
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    if enabled && !launch_at_login_supported() {
        return Err(anyhow!(
            "Launch at login is not available in the Mac App Store build (App Sandbox)."
        ));
    }
    if enabled {
        entry::write()
    } else {
        entry::remove()
    }
}

/// Align the login entry with persisted settings and the current app location.
pub fn reconcile(settings_enabled: bool) -> Result<()> {
    if !launch_at_login_supported() {
        if settings_enabled {
            tracing::info!("launch at login: disabled in Mac App Store build; clearing setting");
            let _ = entry::remove();
            let _ = crate::settings::Settings::update(|saved| saved.launch_at_login = false);
        }
        return Ok(());
    }
    match (settings_enabled, entry::is_current()) {
        (true, false) => {
            tracing::info!("launch at login: repairing the login entry");
            entry::write()
        }
        (false, true) => {
            tracing::info!("launch at login: removing a stale login entry");
            entry::remove()
        }
        _ => Ok(()),
    }
}

/// macOS and Linux: one file whose contents we know exactly.
#[cfg(unix)]
mod entry {
    use anyhow::{anyhow, Context, Result};
    use std::fs;
    use std::path::PathBuf;

    #[cfg(target_os = "linux")]
    use super::autostart as format;
    #[cfg(target_os = "macos")]
    use super::launch_agent as format;
    #[cfg(target_os = "macos")]
    pub use super::launch_agent::is_mac_app_store_build;

    fn path() -> Result<PathBuf> {
        format::path().ok_or_else(|| anyhow!("no folder for login entries"))
    }

    /// Compares against what we would write, so an entry for a moved app doesn't count.
    pub fn is_current() -> bool {
        let written = path().ok().and_then(|path| fs::read_to_string(path).ok());
        written.is_some() && written == format::contents().ok()
    }

    pub fn write() -> Result<()> {
        let path = path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        fs::write(&path, format::contents()?).with_context(|| format!("write {}", path.display()))
    }

    pub fn remove() -> Result<()> {
        let path = path()?;
        if path.exists() {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod launch_agent {
    use anyhow::{Context, Result};
    use std::path::{Path, PathBuf};

    const LABEL: &str = "com.invisionnaire.dictaflow.login";

    pub fn is_mac_app_store_build() -> bool {
        app_bundle_path(&std::env::current_exe().unwrap_or_default())
            .is_some_and(|app| app.join("Contents/embedded.provisionprofile").exists())
    }

    pub fn path() -> Option<PathBuf> {
        dirs::home_dir().map(|home| {
            home.join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist"))
        })
    }

    pub fn contents() -> Result<String> {
        let exe = std::env::current_exe().context("current executable")?;
        let args = match app_bundle_path(&exe) {
            Some(app) => vec!["/usr/bin/open".to_string(), app.display().to_string()],
            None => vec![exe.display().to_string()],
        };
        Ok(plist(&args))
    }

    fn app_bundle_path(path: &Path) -> Option<PathBuf> {
        path.ancestors()
            .find(|p| p.extension().is_some_and(|ext| ext == "app"))
            .map(Path::to_path_buf)
    }

    fn plist(args: &[String]) -> String {
        let args_xml = args
            .iter()
            .map(|arg| format!("        <string>{}</string>", xml_escape(arg)))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{}</string>
    <key>ProgramArguments</key>
    <array>
{}
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#,
            LABEL, args_xml
        )
    }

    fn xml_escape(input: &str) -> String {
        input
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn xml_escape_escapes_special_chars() {
            assert_eq!(xml_escape("a&b<c>"), "a&amp;b&lt;c&gt;");
        }
    }
}

#[cfg(target_os = "linux")]
mod autostart {
    use anyhow::{Context, Result};
    use std::path::PathBuf;

    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("autostart/dictaflow.desktop"))
    }

    pub fn contents() -> Result<String> {
        // Inside an AppImage the running file is in a mount that is gone after quitting.
        let app = match std::env::var_os("APPIMAGE") {
            Some(image) => PathBuf::from(image),
            None => std::env::current_exe().context("current executable")?,
        };
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName=DictaFlow\nExec={}\n",
            quote(&app.display().to_string())
        ))
    }

    /// Quoting for `Exec`, which is unescaped twice: as a string, then as an argument.
    fn quote(path: &str) -> String {
        let mut quoted = String::from("\"");
        for c in path.chars() {
            match c {
                '"' | '`' | '$' => quoted.extend(["\\\\", c.encode_utf8(&mut [0; 4])]),
                '\\' => quoted.push_str(r"\\\\"),
                '%' => quoted.push_str("%%"),
                c => quoted.push(c),
            }
        }
        quoted.push('"');
        quoted
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn paths_are_quoted_for_a_desktop_entry() {
            assert_eq!(quote("/opt/My Apps/100%"), "\"/opt/My Apps/100%%\"");
            assert_eq!(quote("/a$b"), r#""/a\\$b""#);
        }
    }
}

/// The registry, through Windows' own `reg` command.
#[cfg(windows)]
mod entry {
    use anyhow::{anyhow, Context, Result};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Output};

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "DictaFlow";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn reg(args: &[&str]) -> Result<Output> {
        Command::new("reg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .context("run reg")
    }

    fn command() -> Result<String> {
        let exe = std::env::current_exe().context("current executable")?;
        Ok(format!("\"{}\"", exe.display()))
    }

    fn exists() -> bool {
        reg(&["query", KEY, "/v", NAME]).is_ok_and(|output| output.status.success())
    }

    pub fn is_current() -> bool {
        let (Ok(output), Ok(command)) = (reg(&["query", KEY, "/v", NAME]), command()) else {
            return false;
        };
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains(&command)
    }

    pub fn write() -> Result<()> {
        let output = reg(&[
            "add",
            KEY,
            "/v",
            NAME,
            "/t",
            "REG_SZ",
            "/d",
            &command()?,
            "/f",
        ])?;
        check(output)
    }

    pub fn remove() -> Result<()> {
        if !exists() {
            return Ok(());
        }
        check(reg(&["delete", KEY, "/v", NAME, "/f"])?)
    }

    fn check(output: Output) -> Result<()> {
        if output.status.success() {
            return Ok(());
        }
        let reason = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(anyhow!("the registry could not be changed: {reason}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_at_login_supported_in_dev_build() {
        // Dev/direct-install builds do not embed an App Store provisioning profile.
        assert!(launch_at_login_supported());
    }
}
