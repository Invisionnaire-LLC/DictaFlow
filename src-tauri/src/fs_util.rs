//! Small filesystem helpers shared across persistence modules.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use fs2::FileExt;

/// Per-user data directory (`~/Library/Application Support/DictaFlow` on macOS).
/// Holds settings, history, dictionary, the Whisper model, and recordings.
pub fn app_dir() -> Option<PathBuf> {
    Some(data_root()?.join("DictaFlow"))
}

#[cfg(not(test))]
fn data_root() -> Option<PathBuf> {
    dirs::data_local_dir()
}

/// Tests get an empty folder of their own, so none can touch the user's real data.
#[cfg(test)]
fn data_root() -> Option<PathBuf> {
    static ROOT: once_cell::sync::Lazy<PathBuf> = once_cell::sync::Lazy::new(|| {
        let root = std::env::temp_dir().join(format!("dictaflow-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    });
    Some(ROOT.clone())
}

/// Create a folder that, on Unix, only the user can open. That also protects what is in it,
/// such as recordings and files from older versions. On Windows the user's profile does.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // It may be a link to a disk that has no permissions; the app works there too.
        if let Err(e) = fs::set_permissions(dir, fs::Permissions::from_mode(0o700)) {
            eprintln!("could not make {} private: {e}", dir.display());
        }
    }
    Ok(())
}

/// Write `contents` to `path` atomically: write to a sibling `.tmp` then rename,
/// so a crash mid-write never leaves a half-written file at `path`. On Unix only
/// the user can read it: these files hold dictated text and, on Linux, the API key.
pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // A leftover from a crash would keep its old permissions, so always start anew.
    let _ = fs::remove_file(&tmp);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&tmp)
        .and_then(|mut file| file.write_all(contents.as_bytes()))
        .with_context(|| format!("write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}

/// Run `f` while holding an exclusive lock on `lock_name` next to `path`, so
/// read-modify-write cycles on `path` never interleave.
pub fn with_file_lock<T>(path: &Path, lock_name: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent", path.display()))?;
    fs::create_dir_all(dir)?;
    let lock_file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(lock_name))?;
    lock_file
        .lock_exclusive()
        .with_context(|| format!("lock {lock_name}"))?;
    f()
}

/// Move an unparseable file aside (`<name>.<label>.broken-<unix>.json`) so the
/// next save starts fresh instead of failing forever.
pub fn backup_corrupt_file(path: &Path, label: &str) {
    if !path.exists() {
        return;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = path.with_extension(format!("{label}.broken-{stamp}.json"));
    match fs::rename(path, &backup) {
        Ok(()) => tracing::warn!("backed up corrupt file to {}", backup.display()),
        Err(e) => tracing::warn!("could not back up corrupt {}: {:?}", path.display(), e),
    }
}

/// The backups `backup_corrupt_file` made of `path`.
pub fn corrupt_backups(path: &Path, label: &str) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem().and_then(OsStr::to_str)) else {
        return Vec::new();
    };
    files_named(dir, &format!("{stem}.{label}.broken-"), ".json")
}

/// The files in `dir` whose names start with `prefix` and end with `suffix`.
pub fn files_named(dir: &Path, prefix: &str, suffix: &str) -> Vec<PathBuf> {
    let Ok(files) = fs::read_dir(dir) else {
        return Vec::new();
    };
    files
        .filter_map(|file| Some(file.ok()?.path()))
        .filter(|path| {
            path.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(suffix))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_backups_it_made() {
        let path = app_dir().unwrap().join("backups").join("words.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for name in ["words.json.tmp", "words.lock", "words.other.broken-1.json"] {
            fs::write(path.with_file_name(name), "keep").unwrap();
        }
        assert!(corrupt_backups(&path, "words").is_empty());

        fs::write(&path, "damaged").unwrap();
        backup_corrupt_file(&path, "words");
        let backups = corrupt_backups(&path, "words");
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), "damaged");
    }

    #[test]
    fn tests_never_use_the_real_data_folder() {
        let dir = app_dir().unwrap();
        assert!(dir.starts_with(std::env::temp_dir()));
        assert!(!dir.starts_with(dirs::data_local_dir().unwrap().join("DictaFlow")));
    }

    #[cfg(unix)]
    #[test]
    fn the_data_folder_becomes_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = app_dir().unwrap().join("private-dir");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        create_private_dir(&dir).unwrap();
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn written_files_are_private_even_after_a_leftover_temp_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = app_dir().unwrap().join("write-atomic");
        fs::create_dir_all(&dir).unwrap();
        let (path, tmp) = (dir.join("words.txt"), dir.join("words.txt.tmp"));
        for file in [&path, &tmp] {
            fs::write(file, "old").unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
        }

        write_atomic(&path, "new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!tmp.exists());
    }
}
