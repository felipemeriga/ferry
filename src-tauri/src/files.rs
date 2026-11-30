//! Directory listings (local and remote) and remote file operations.

use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::Serialize;
use ssh2::{FileStat, Sftp};

use crate::error::{AppError, Result};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
}

const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFLNK: u32 = 0o120000;

pub fn stat_is_dir(st: &FileStat) -> bool {
    st.perm.is_some_and(|p| p & S_IFMT == S_IFDIR)
}

pub fn stat_is_symlink(st: &FileStat) -> bool {
    st.perm.is_some_and(|p| p & S_IFMT == S_IFLNK)
}

/// Joins remote (POSIX) paths regardless of the local OS.
pub fn rjoin(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub fn list_local(path: &str) -> Result<Listing> {
    let dir = fs::canonicalize(path)
        .map_err(|e| AppError::new("IO", format!("Cannot open {path}: {e}")))?;
    let mut entries = Vec::new();
    for item in fs::read_dir(&dir)? {
        let Ok(item) = item else { continue };
        let p = item.path();
        let is_symlink = fs::symlink_metadata(&p).map(|m| m.file_type().is_symlink()).unwrap_or(false);
        // Follow symlinks for type/size; a broken link shows as a plain entry.
        let md = fs::metadata(&p).ok();
        entries.push(Entry {
            name: item.file_name().to_string_lossy().into_owned(),
            path: p.to_string_lossy().into_owned(),
            is_dir: md.as_ref().is_some_and(|m| m.is_dir()),
            is_symlink,
            size: md.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: md
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
        });
    }
    Ok(Listing { path: dir.to_string_lossy().into_owned(), entries })
}

pub fn list_remote(sftp: &Sftp, path: &str) -> Result<Listing> {
    let dir = sftp
        .realpath(Path::new(path))
        .map_err(|e| AppError::from(e).prefixed(&format!("Cannot open {path}")))?;
    let dir_s = dir.to_string_lossy().into_owned();
    let mut entries = Vec::new();
    for (p, st) in sftp.readdir(&dir).map_err(|e| AppError::from(e).prefixed(&format!("Cannot list {dir_s}")))? {
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let is_symlink = stat_is_symlink(&st);
        let target = if is_symlink { sftp.stat(&p).ok() } else { None };
        let eff = target.as_ref().unwrap_or(&st);
        entries.push(Entry {
            path: rjoin(&dir_s, &name),
            name,
            is_dir: stat_is_dir(eff),
            is_symlink,
            size: eff.size.unwrap_or(0),
            modified: eff.mtime,
        });
    }
    Ok(Listing { path: dir_s, entries })
}

pub fn remote_mkdir(sftp: &Sftp, path: &str) -> Result<()> {
    sftp.mkdir(Path::new(path), 0o755)
        .map_err(|e| AppError::from(e).prefixed(&format!("Cannot create {path}")))
}

pub fn remote_rename(sftp: &Sftp, from: &str, to: &str) -> Result<()> {
    if sftp.lstat(Path::new(to)).is_ok() {
        return Err(AppError::other(format!("{to} already exists")));
    }
    sftp.rename(Path::new(from), Path::new(to), None)
        .map_err(|e| AppError::from(e).prefixed(&format!("Cannot rename {from}")))
}

/// Deletes files and folders (recursively). Symlinks are removed, never followed.
pub fn remote_remove(sftp: &Sftp, path: &str) -> Result<()> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." || trimmed == "~" {
        return Err(AppError::other("Refusing to delete this path"));
    }
    remove_inner(sftp, Path::new(path), 0)
}

fn remove_inner(sftp: &Sftp, path: &Path, depth: usize) -> Result<()> {
    if depth > 128 {
        return Err(AppError::other("Folder is nested too deeply"));
    }
    let st = sftp.lstat(path)?;
    if stat_is_dir(&st) {
        for (child, _) in sftp.readdir(path)? {
            remove_inner(sftp, &child, depth + 1)?;
        }
        sftp.rmdir(path)
            .map_err(|e| AppError::from(e).prefixed(&format!("Cannot delete {}", path.display())))
    } else {
        sftp.unlink(path)
            .map_err(|e| AppError::from(e).prefixed(&format!("Cannot delete {}", path.display())))
    }
}

pub fn local_home() -> PathBuf {
    crate::store::home_dir()
}

impl AppError {
    pub fn prefixed(mut self, context: &str) -> Self {
        let readable = match self.message.as_str() {
            m if m.contains("no such file") || m.contains("No such file") => "no such file or folder",
            m if m.contains("permission denied") || m.contains("Permission denied") => "permission denied",
            m => m,
        }
        .to_string();
        self.message = format!("{context}: {readable}");
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_remote_paths() {
        assert_eq!(rjoin("/", "a"), "/a");
        assert_eq!(rjoin("/home/x", "a"), "/home/x/a");
        assert_eq!(rjoin("/home/x/", "a"), "/home/x/a");
    }

    #[test]
    fn lists_local_dir() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("f.txt"), b"hello").unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        let l = list_local(dir.path().to_str().unwrap()).unwrap();
        let f = l.entries.iter().find(|e| e.name == "f.txt").unwrap();
        assert_eq!(f.size, 5);
        assert!(!f.is_dir);
        assert!(l.entries.iter().find(|e| e.name == "sub").unwrap().is_dir);
    }
}
