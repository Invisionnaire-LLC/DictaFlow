//! The log file (`app.log`). It stays small, and only the user can read it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Mutex;

use tracing::Level;
use tracing_subscriber::{filter::Targets, fmt, prelude::*};

/// A bigger log is cut down to its newest `KEEP_BYTES`.
const MAX_BYTES: u64 = 1024 * 1024;
const KEEP_BYTES: usize = 512 * 1024;

/// Log to `app.log`, or to the terminal if it can't be opened.
pub fn init() {
    let filter = std::env::var("RUST_LOG")
        .ok()
        .and_then(|rules| rules.parse().ok())
        .unwrap_or_else(|| {
            Targets::new()
                .with_default(Level::INFO)
                .with_target("dictaflow", Level::DEBUG)
        });
    let log = tracing_subscriber::registry().with(filter);
    match path().and_then(|path| LogFile::open(path).ok()) {
        Some(file) => {
            let file = fmt::layer().with_writer(Mutex::new(file)).with_ansi(false);
            log.with(file).init();
        }
        None => log.with(fmt::layer()).init(),
    }
}

/// Delete everything logged so far.
pub fn clear() -> io::Result<()> {
    match path().filter(|path| path.exists()) {
        Some(path) => fs::write(path, ""),
        None => Ok(()),
    }
}

/// ~/Library/Logs/DictaFlow on macOS (where Console.app looks); the app dir elsewhere.
fn path() -> Option<PathBuf> {
    let dir = if cfg!(all(target_os = "macos", not(test))) {
        dirs::home_dir()?.join("Library/Logs/DictaFlow")
    } else {
        crate::fs_util::app_dir()?.join("logs")
    };
    Some(dir.join("app.log"))
}

struct LogFile {
    path: PathBuf,
    /// Opened for appending, so it goes on at the new end after a trim or `clear`.
    file: File,
}

impl LogFile {
    fn open(path: PathBuf) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().append(true).create(true).open(&path)?;
        // Neither is a reason to go without a log.
        #[cfg(unix)]
        let _ = file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600));
        let log = Self { path, file };
        let _ = log.trim();
        Ok(log)
    }

    /// Drop the oldest lines when the log is too big.
    fn trim(&self) -> io::Result<()> {
        if self.file.metadata()?.len() <= MAX_BYTES {
            return Ok(());
        }
        let log = fs::read(&self.path)?;
        let newest = &log[log.len().saturating_sub(KEEP_BYTES)..];
        let line_end = newest.iter().position(|&byte| byte == b'\n');
        fs::write(&self.path, &newest[line_end.map_or(0, |at| at + 1)..])
    }
}

impl Write for LogFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let _ = self.trim();
        self.file.write(line)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_newest_lines_and_can_be_cleared() {
        let path = path().unwrap();
        assert!(path.starts_with(std::env::temp_dir()));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let line = |n: usize| format!("{n:07} something happened\n");
        // As big as the log of someone who used an older version for months.
        fs::write(&path, (0..400_000).map(line).collect::<String>()).unwrap();

        let mut log = LogFile::open(path.clone()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        for n in 400_000..450_000 {
            log.write_all(line(n).as_bytes()).unwrap();
            assert!(fs::metadata(&path).unwrap().len() <= MAX_BYTES + 100);
        }
        // Whole lines, in order, up to the last one.
        let kept = fs::read_to_string(&path).unwrap();
        assert!(kept.len() >= KEEP_BYTES - 100);
        let first = 450_000 - kept.lines().count();
        assert_eq!(kept, (first..450_000).map(line).collect::<String>());

        clear().unwrap();
        log.write_all(b"after\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "after\n");
    }
}
