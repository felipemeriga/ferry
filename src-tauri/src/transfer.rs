//! Uploads and downloads. Each transfer runs on its own thread with its own SSH
//! connection, so browsing stays responsive while files move.

use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use ssh2::{FileStat, OpenFlags, OpenType, Sftp};
use tauri::{AppHandle, Emitter};

use crate::{
    AppState, conn,
    error::{AppError, Result},
    files::{rjoin, stat_is_dir, stat_is_symlink},
    store::Remote,
};

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub id: String,
    pub remote_id: String,
    pub direction: Direction,
    pub label: String,
    pub dest_dir: String,
    pub transferred: u64,
    pub total: u64,
    pub files_done: usize,
    pub files_total: usize,
    pub current: String,
    /// "preparing" | "running" | "done" | "error" | "cancelled"
    pub state: &'static str,
    pub error: Option<String>,
}

enum Item {
    MkDir(String),
    Copy { src: String, dst: String, size: u64, mode: u32 },
}

const MAX_DEPTH: usize = 64;
const BUF: usize = 256 * 1024;

pub struct Job {
    pub id: String,
    pub remote: Remote,
    pub secret: Option<String>,
    pub direction: Direction,
    pub sources: Vec<String>,
    pub dest_dir: String,
}

pub fn spawn(app: AppHandle, state: Arc<AppState>, job: Job, cancel: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let label = match job.sources.as_slice() {
            [one] => base_name(one),
            many => format!("{} items", many.len()),
        };
        let mut p = Progress {
            id: job.id.clone(),
            remote_id: job.remote.id.clone(),
            direction: job.direction,
            label,
            dest_dir: job.dest_dir.clone(),
            transferred: 0,
            total: 0,
            files_done: 0,
            files_total: 0,
            current: String::new(),
            state: "preparing",
            error: None,
        };
        let emit = |p: &Progress| {
            let _ = app.emit("transfer", p);
        };
        emit(&p);

        match run(&emit, &job, &cancel, &mut p) {
            Ok(()) => p.state = "done",
            Err(_) if cancel.load(Ordering::Relaxed) => p.state = "cancelled",
            Err(e) => {
                p.state = "error";
                p.error = Some(e.message);
            }
        }
        p.current.clear();
        emit(&p);
        state.transfers.lock().unwrap().remove(&job.id);
    });
}

fn base_name(p: &str) -> String {
    let t = p.trim_end_matches('/');
    t.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(t).to_string()
}

pub(crate) fn run(emit: &dyn Fn(&Progress), job: &Job, cancel: &AtomicBool, p: &mut Progress) -> Result<()> {
    let conn = conn::connect(&job.remote, job.secret.as_deref())?;
    // Generous per-operation timeout: a single large write can take a while.
    conn.sess.set_timeout(120_000);
    let sftp = &conn.sftp;

    let mut items = Vec::new();
    for src in &job.sources {
        let name = base_name(src);
        match job.direction {
            Direction::Upload => plan_upload(Path::new(src), rjoin(&job.dest_dir, &name), &mut items, 0)?,
            Direction::Download => {
                let st = sftp
                    .stat(Path::new(src))
                    .map_err(|e| AppError::from(e).prefixed(&format!("Cannot read {src}")))?;
                let dst = Path::new(&job.dest_dir).join(&name);
                plan_download(sftp, src, &st, dst, &mut items, 0)?;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::other("cancelled"));
        }
    }
    p.total = items.iter().map(|i| if let Item::Copy { size, .. } = i { *size } else { 0 }).sum();
    p.files_total = items.iter().filter(|i| matches!(i, Item::Copy { .. })).count();
    p.state = "running";
    emit(p);

    let mut last_emit = Instant::now();
    for item in &items {
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::other("cancelled"));
        }
        match item {
            Item::MkDir(dir) => match job.direction {
                Direction::Upload => {
                    if sftp.stat(Path::new(dir)).is_err() {
                        sftp.mkdir(Path::new(dir), 0o755)
                            .map_err(|e| AppError::from(e).prefixed(&format!("Cannot create {dir}")))?;
                    }
                }
                Direction::Download => fs::create_dir_all(dir)?,
            },
            Item::Copy { src, dst, mode, .. } => {
                p.current = src.clone();
                let mut tick = |n: u64, p: &mut Progress| {
                    p.transferred += n;
                    if last_emit.elapsed() >= Duration::from_millis(100) {
                        emit(p);
                        last_emit = Instant::now();
                    }
                };
                let res = match job.direction {
                    Direction::Upload => upload_file(sftp, src, dst, *mode, cancel, p, &mut tick),
                    Direction::Download => download_file(sftp, src, dst, *mode, cancel, p, &mut tick),
                };
                if let Err(e) = res {
                    // Don't leave a half-written file behind.
                    match job.direction {
                        Direction::Upload => {
                            let _ = sftp.unlink(Path::new(dst));
                        }
                        Direction::Download => {
                            let _ = fs::remove_file(dst);
                        }
                    }
                    return Err(e);
                }
                p.files_done += 1;
            }
        }
    }
    Ok(())
}

fn plan_upload(src: &Path, dst: String, items: &mut Vec<Item>, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(AppError::other("Folder is nested too deeply"));
    }
    let md = fs::metadata(src)
        .map_err(|e| AppError::new("IO", format!("Cannot read {}: {e}", src.display())))?;
    if md.is_dir() {
        items.push(Item::MkDir(dst.clone()));
        let mut children: Vec<_> = fs::read_dir(src)?.filter_map(|e| e.ok()).collect();
        children.sort_by_key(|e| e.file_name());
        for child in children {
            let name = child.file_name().to_string_lossy().into_owned();
            plan_upload(&child.path(), rjoin(&dst, &name), items, depth + 1)?;
        }
    } else if md.is_file() {
        items.push(Item::Copy {
            src: src.to_string_lossy().into_owned(),
            dst,
            size: md.len(),
            mode: md.permissions().mode() & 0o777,
        });
    }
    // Sockets, FIFOs etc. are skipped.
    Ok(())
}

fn plan_download(
    sftp: &Sftp,
    src: &str,
    st: &FileStat,
    dst: PathBuf,
    items: &mut Vec<Item>,
    depth: usize,
) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(AppError::other("Folder is nested too deeply"));
    }
    if stat_is_dir(st) {
        items.push(Item::MkDir(dst.to_string_lossy().into_owned()));
        let mut children = sftp
            .readdir(Path::new(src))
            .map_err(|e| AppError::from(e).prefixed(&format!("Cannot list {src}")))?;
        children.sort_by(|a, b| a.0.cmp(&b.0));
        for (path, child_st) in children {
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            let child_src = rjoin(src, &name);
            // readdir reports symlinks themselves; resolve them to copy their target.
            let resolved = if stat_is_symlink(&child_st) {
                match sftp.stat(Path::new(&child_src)) {
                    Ok(s) => s,
                    Err(_) => continue, // broken link
                }
            } else {
                child_st
            };
            plan_download(sftp, &child_src, &resolved, dst.join(&name), items, depth + 1)?;
        }
    } else if st.perm.is_some_and(|m| m & 0o170000 == 0o100000) {
        items.push(Item::Copy {
            src: src.to_string(),
            dst: dst.to_string_lossy().into_owned(),
            size: st.size.unwrap_or(0),
            mode: st.perm.unwrap_or(0o644) & 0o777,
        });
    }
    Ok(())
}

fn upload_file(
    sftp: &Sftp,
    src: &str,
    dst: &str,
    mode: u32,
    cancel: &AtomicBool,
    p: &mut Progress,
    tick: &mut impl FnMut(u64, &mut Progress),
) -> Result<()> {
    let mut input = fs::File::open(src)?;
    let mut output = sftp
        .open_mode(
            Path::new(dst),
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE,
            mode as i32,
            OpenType::File,
        )
        .map_err(|e| AppError::from(e).prefixed(&format!("Cannot write {dst}")))?;
    let mut buf = vec![0u8; BUF];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::other("cancelled"));
        }
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        output
            .write_all(&buf[..n])
            .map_err(|e| AppError::new("SESSION", format!("Upload of {src} failed: {e}")))?;
        tick(n as u64, p);
    }
    output.flush().ok();
    Ok(())
}

fn download_file(
    sftp: &Sftp,
    src: &str,
    dst: &str,
    mode: u32,
    cancel: &AtomicBool,
    p: &mut Progress,
    tick: &mut impl FnMut(u64, &mut Progress),
) -> Result<()> {
    let mut input = sftp
        .open(Path::new(src))
        .map_err(|e| AppError::from(e).prefixed(&format!("Cannot read {src}")))?;
    let mut output = fs::File::create(dst)
        .map_err(|e| AppError::new("IO", format!("Cannot write {dst}: {e}")))?;
    let mut buf = vec![0u8; BUF];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::other("cancelled"));
        }
        let n = input
            .read(&mut buf)
            .map_err(|e| AppError::new("SESSION", format!("Download of {src} failed: {e}")))?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n])?;
        tick(n as u64, p);
    }
    if mode != 0 {
        let _ = fs::set_permissions(dst, fs::Permissions::from_mode(mode));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Auth;

    fn progress() -> Progress {
        Progress {
            id: "t".into(),
            remote_id: "t".into(),
            direction: Direction::Upload,
            label: String::new(),
            dest_dir: String::new(),
            transferred: 0,
            total: 0,
            files_done: 0,
            files_total: 0,
            current: String::new(),
            state: "preparing",
            error: None,
        }
    }

    /// Uploads a folder tree to /tmp on a real server, downloads it back,
    /// compares the bytes, then deletes the remote copy. Same env vars as
    /// conn::tests::live_connect_and_list.
    #[test]
    #[ignore]
    fn live_round_trip() {
        let remote = Remote {
            id: "test".into(),
            name: "test".into(),
            host: std::env::var("FERRY_TEST_HOST").unwrap(),
            port: 22,
            user: std::env::var("FERRY_TEST_USER").unwrap(),
            auth: Auth::Key { path: std::env::var("FERRY_TEST_KEY").unwrap() },
            default_path: None,
        };
        let local = tempfile::tempdir().unwrap();
        let tree = local.path().join("tree");
        fs::create_dir_all(tree.join("sub/deeper")).unwrap();
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        fs::write(tree.join("big.bin"), &big).unwrap();
        fs::write(tree.join("sub/a.txt"), b"hello").unwrap();
        fs::write(tree.join("sub/deeper/empty"), b"").unwrap();
        fs::set_permissions(tree.join("sub/a.txt"), fs::Permissions::from_mode(0o755)).unwrap();

        let remote_dir = format!("/tmp/ferry-test-{}", uuid::Uuid::new_v4());
        let cancel = AtomicBool::new(false);
        let events = std::cell::Cell::new(0);
        let emit = |_: &Progress| events.set(events.get() + 1);

        let conn = conn::connect(&remote, None).unwrap();
        crate::files::remote_mkdir(&conn.sftp, &remote_dir).unwrap();

        let up = Job {
            id: "up".into(),
            remote: remote.clone(),
            secret: None,
            direction: Direction::Upload,
            sources: vec![tree.to_string_lossy().into_owned()],
            dest_dir: remote_dir.clone(),
        };
        let mut p = progress();
        run(&emit, &up, &cancel, &mut p).unwrap();
        assert_eq!(p.files_total, 3);
        assert_eq!(p.transferred, 3_000_005);

        let back = local.path().join("back");
        fs::create_dir(&back).unwrap();
        let down = Job {
            direction: Direction::Download,
            sources: vec![rjoin(&remote_dir, "tree")],
            dest_dir: back.to_string_lossy().into_owned(),
            ..up
        };
        let mut p = progress();
        run(&emit, &down, &cancel, &mut p).unwrap();

        assert_eq!(fs::read(back.join("tree/big.bin")).unwrap(), big);
        assert_eq!(fs::read(back.join("tree/sub/a.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(back.join("tree/sub/deeper/empty")).unwrap(), b"");
        let mode = fs::metadata(back.join("tree/sub/a.txt")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "exec bit survives the round trip");

        crate::files::remote_remove(&conn.sftp, &remote_dir).unwrap();
        assert!(conn.sftp.stat(Path::new(&remote_dir)).is_err(), "remote test dir removed");
        println!("round trip ok, {} progress events", events.get());
    }
}
