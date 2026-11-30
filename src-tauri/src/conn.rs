//! Opening an authenticated SSH + SFTP session for a saved remote.

use std::{
    fs,
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use ssh2::{KeyboardInteractivePrompt, MethodType, Prompt, Session, Sftp};

use crate::{
    error::{AppError, Result},
    known_hosts,
    store::{Auth, Remote, expand_tilde},
};

pub struct Conn {
    pub sess: Session,
    pub sftp: Sftp,
}

pub fn connect(remote: &Remote, secret: Option<&str>) -> Result<Conn> {
    let host = remote.host.trim();
    let addrs: Vec<_> = (host, remote.port)
        .to_socket_addrs()
        .map_err(|e| AppError::new("NETWORK", format!("Could not resolve {host}: {e}")))?
        .collect();

    let mut last_err = None;
    let mut tcp = None;
    for addr in &addrs {
        match TcpStream::connect_timeout(addr, Duration::from_secs(10)) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = tcp.ok_or_else(|| {
        AppError::new(
            "NETWORK",
            format!(
                "Could not connect to {host}:{}: {}",
                remote.port,
                last_err.map(|e| e.to_string()).unwrap_or_else(|| "no address found".into())
            ),
        )
    })?;

    let mut sess = Session::new()?;
    if let Some(pref) = known_hosts::preferred_key_types(host, remote.port) {
        let _ = sess.method_pref(MethodType::HostKey, &pref);
    }
    sess.set_tcp_stream(tcp);
    sess.set_timeout(30_000);
    sess.handshake()
        .map_err(|e| AppError::new("NETWORK", format!("SSH handshake with {host} failed: {e}")))?;

    known_hosts::verify(&sess, host, remote.port)?;
    authenticate(&sess, remote, secret)?;

    let sftp = sess
        .sftp()
        .map_err(|e| AppError::new("SSH", format!("The server refused SFTP: {e}")))?;
    sess.set_keepalive(true, 30);
    Ok(Conn { sess, sftp })
}

fn need_secret(kind: &str, message: &str) -> AppError {
    AppError::new("NEED_SECRET", message).with_detail(json!({ "kind": kind }))
}

fn auth_failed(kind: Option<&str>, message: String) -> AppError {
    let e = AppError::new("AUTH_FAILED", message);
    match kind {
        Some(k) => e.with_detail(json!({ "kind": k })),
        None => e,
    }
}

/// Answers every keyboard-interactive prompt with the password.
struct PasswordPrompt<'a>(&'a str);

impl KeyboardInteractivePrompt for PasswordPrompt<'_> {
    fn prompt<'b>(&mut self, _user: &str, _instructions: &str, prompts: &[Prompt<'b>]) -> Vec<String> {
        prompts.iter().map(|_| self.0.to_string()).collect()
    }
}

fn authenticate(sess: &Session, remote: &Remote, secret: Option<&str>) -> Result<()> {
    let user = remote.user.trim();
    match &remote.auth {
        Auth::Agent => {
            sess.userauth_agent(user).map_err(|e| {
                auth_failed(
                    None,
                    format!(
                        "No key in ssh-agent was accepted for {user}@{} ({e}). Check `ssh-add -l`, or choose a key file.",
                        remote.host
                    ),
                )
            })?;
        }
        Auth::Key { path } => {
            let key = expand_tilde(path.trim());
            if !key.is_file() {
                return Err(auth_failed(None, format!("Key file not found: {}", key.display())));
            }
            if secret.is_none() && key_is_encrypted(&key) {
                return Err(need_secret("passphrase", "This key is protected by a passphrase"));
            }
            sess.userauth_pubkey_file(user, None, &key, secret).map_err(|e| {
                let kind = key_is_encrypted(&key).then_some("passphrase");
                auth_failed(kind, format!("The server did not accept {} for {user} ({e})", key.display()))
            })?;
        }
        Auth::Password => {
            let Some(password) = secret else {
                return Err(need_secret("password", "Enter the password"));
            };
            if sess.userauth_password(user, password).is_err() {
                sess.userauth_keyboard_interactive(user, &mut PasswordPrompt(password))
                    .map_err(|_| {
                        auth_failed(
                            Some("password"),
                            "Wrong password, or the server does not allow password login".into(),
                        )
                    })?;
            }
        }
    }
    if sess.authenticated() {
        Ok(())
    } else {
        Err(auth_failed(None, "Authentication failed".into()))
    }
}

/// Whether a private key file needs a passphrase (PEM or OpenSSH format).
pub fn key_is_encrypted(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else { return false };
    if text.contains("ENCRYPTED") {
        return true;
    }
    if !text.contains("BEGIN OPENSSH PRIVATE KEY") {
        return false;
    }
    let body: String = text
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect::<Vec<_>>()
        .concat();
    let Ok(raw) = STANDARD.decode(body.trim()) else { return false };
    // "openssh-key-v1\0", then the cipher name as an SSH string.
    const MAGIC: &[u8] = b"openssh-key-v1\0";
    let Some(rest) = raw.strip_prefix(MAGIC) else { return false };
    let Some(len) = rest.get(..4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize) else {
        return false;
    };
    rest.get(4..4 + len).is_some_and(|cipher| cipher != b"none")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn openssh_key(cipher: &str) -> String {
        let mut raw = b"openssh-key-v1\0".to_vec();
        raw.extend_from_slice(&(cipher.len() as u32).to_be_bytes());
        raw.extend_from_slice(cipher.as_bytes());
        format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----\n",
            STANDARD.encode(raw)
        )
    }

    fn write_tmp(content: &str) -> tempfile::NamedTempFile {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(content.as_bytes()).unwrap();
        f
    }

    #[test]
    fn detects_encrypted_keys() {
        assert!(!key_is_encrypted(write_tmp(&openssh_key("none")).path()));
        assert!(key_is_encrypted(write_tmp(&openssh_key("aes256-ctr")).path()));
        assert!(key_is_encrypted(
            write_tmp("-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nabc\n").path()
        ));
        assert!(!key_is_encrypted(write_tmp("-----BEGIN RSA PRIVATE KEY-----\nabc\n").path()));
    }

    /// Talks to a real server. Run with:
    /// FERRY_TEST_HOST=.. FERRY_TEST_USER=.. FERRY_TEST_KEY=.. cargo test -- --ignored live
    #[test]
    #[ignore]
    fn live_connect_and_list() {
        let remote = Remote {
            id: "test".into(),
            name: "test".into(),
            host: std::env::var("FERRY_TEST_HOST").unwrap(),
            port: 22,
            user: std::env::var("FERRY_TEST_USER").unwrap(),
            auth: Auth::Key { path: std::env::var("FERRY_TEST_KEY").unwrap() },
            default_path: None,
        };
        let conn = connect(&remote, None).unwrap();
        let home = conn.sftp.realpath(Path::new(".")).unwrap();
        let listing = crate::files::list_remote(&conn.sftp, home.to_str().unwrap()).unwrap();
        assert!(!listing.entries.is_empty());
        println!("{} has {} entries", listing.path, listing.entries.len());
    }
}
