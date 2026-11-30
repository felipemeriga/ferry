//! Host key verification against ~/.ssh/known_hosts, the same file OpenSSH uses.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
};

use base64::{Engine, engine::general_purpose::{STANDARD, STANDARD_NO_PAD}};
use serde_json::json;
use ssh2::{CheckResult, HashType, KnownHostFileKind, Session};

use crate::{
    error::{AppError, Result},
    store::home_dir,
};

pub fn path() -> PathBuf {
    home_dir().join(".ssh/known_hosts")
}

fn host_pattern(host: &str, port: u16) -> String {
    if port == 22 { host.to_string() } else { format!("[{host}]:{port}") }
}

/// The key type is the first string inside the SSH wire-format key blob.
fn key_type_from_blob(blob: &[u8]) -> Option<String> {
    let len = u32::from_be_bytes(blob.get(..4)?.try_into().ok()?) as usize;
    let name = blob.get(4..4 + len)?;
    String::from_utf8(name.to_vec()).ok()
}

const ALL_METHODS: &[&str] = &[
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "rsa-sha2-512",
    "rsa-sha2-256",
    "ssh-rsa",
];

/// Host key algorithms to offer, putting the types already recorded for this
/// host first. Otherwise the server may present a different key type than the
/// one OpenSSH saved, which would look like a changed key.
pub fn preferred_key_types(host: &str, port: u16) -> Option<String> {
    let text = fs::read_to_string(path()).ok()?;
    let wanted = host_pattern(host, port);
    let mut methods: Vec<&str> = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(hosts), Some(kind)) = (fields.next(), fields.next()) else { continue };
        if hosts.starts_with(['#', '@', '|']) || !hosts.split(',').any(|h| h == wanted) {
            continue;
        }
        let expanded: &[&str] = match kind {
            "ssh-rsa" => &["rsa-sha2-512", "rsa-sha2-256", "ssh-rsa"],
            other => match ALL_METHODS.iter().find(|m| **m == other) {
                Some(m) => std::slice::from_ref(m),
                None => &[],
            },
        };
        for m in expanded {
            if !methods.contains(m) {
                methods.push(m);
            }
        }
    }
    if methods.is_empty() {
        return None;
    }
    for m in ALL_METHODS {
        if !methods.contains(m) {
            methods.push(m);
        }
    }
    Some(methods.join(","))
}

pub fn verify(sess: &Session, host: &str, port: u16) -> Result<()> {
    let (key, _) = sess
        .host_key()
        .ok_or_else(|| AppError::new("SSH", "The server did not send a host key"))?;
    let fingerprint = sess
        .host_key_hash(HashType::Sha256)
        .map(|h| format!("SHA256:{}", STANDARD_NO_PAD.encode(h)))
        .unwrap_or_default();
    let detail = json!({
        "host": host,
        "port": port,
        "keyType": key_type_from_blob(key).unwrap_or_else(|| "unknown".into()),
        "fingerprint": fingerprint,
        "key": STANDARD.encode(key),
    });

    let mut kh = sess.known_hosts()?;
    if let Ok(text) = fs::read_to_string(path()) {
        // Line by line, so one entry libssh2 can't parse doesn't hide the rest.
        for line in text.lines().map(str::trim) {
            if !line.is_empty() && !line.starts_with('#') {
                let _ = kh.read_str(line, KnownHostFileKind::OpenSSH);
            }
        }
    }

    match kh.check_port(host, port, key) {
        CheckResult::Match => Ok(()),
        CheckResult::NotFound => Err(AppError::new(
            "HOST_KEY_UNKNOWN",
            format!("{host} is not in your known_hosts yet"),
        )
        .with_detail(detail)),
        CheckResult::Mismatch => Err(AppError::new(
            "HOST_KEY_CHANGED",
            format!(
                "The host key for {host} does not match the one in {}. Someone could be \
                 intercepting the connection, or the server was reinstalled. If you are sure \
                 it was reinstalled, remove the old key with: ssh-keygen -R {}",
                path().display(),
                host_pattern(host, port)
            ),
        )
        .with_detail(detail)),
        CheckResult::Failure => Err(AppError::new("SSH", "Could not check known_hosts")),
    }
}

/// Appends the host key to known_hosts (what `ssh` does when you answer "yes").
pub fn trust(host: &str, port: u16, key_b64: &str) -> Result<()> {
    let blob = STANDARD
        .decode(key_b64)
        .map_err(|_| AppError::other("Invalid host key"))?;
    let kind = key_type_from_blob(&blob).ok_or_else(|| AppError::other("Invalid host key"))?;
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(AppError::other("Invalid host"));
    }

    let file = path();
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let needs_newline = fs::read(&file)
        .map(|b| !b.is_empty() && !b.ends_with(b"\n"))
        .unwrap_or(false);
    let mut f = OpenOptions::new().create(true).append(true).open(&file)?;
    if needs_newline {
        writeln!(f)?;
    }
    writeln!(f, "{} {} {}", host_pattern(host, port), kind, key_b64)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_key_type_from_blob() {
        let mut blob = 11u32.to_be_bytes().to_vec();
        blob.extend_from_slice(b"ssh-ed25519");
        blob.extend_from_slice(&[0, 0, 0, 32]);
        assert_eq!(key_type_from_blob(&blob).as_deref(), Some("ssh-ed25519"));
        assert_eq!(key_type_from_blob(&[0, 0]), None);
    }

    #[test]
    fn pattern_includes_non_default_port() {
        assert_eq!(host_pattern("h", 22), "h");
        assert_eq!(host_pattern("h", 2222), "[h]:2222");
    }
}
