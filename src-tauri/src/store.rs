//! Saved remotes (JSON in the app config dir) and their secrets (macOS Keychain).

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

const KEYCHAIN_SERVICE: &str = "dev.ferry.app";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Auth {
    /// Keys loaded in ssh-agent (what `ssh-add -l` shows).
    Agent,
    /// A private key file; its passphrase, if any, can live in the Keychain.
    Key { path: String },
    /// Password (also tried as keyboard-interactive); can live in the Keychain.
    Password,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Remote {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: Auth,
    /// Folder to open on connect; the login directory when empty.
    #[serde(default)]
    pub default_path: Option<String>,
}

pub struct Store {
    path: PathBuf,
    remotes: Mutex<Vec<Remote>>,
}

impl Store {
    pub fn load(path: PathBuf) -> Self {
        let remotes = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self { path, remotes: Mutex::new(remotes) }
    }

    pub fn list(&self) -> Vec<Remote> {
        self.remotes.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Result<Remote> {
        self.remotes
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.id == id)
            .cloned()
            .ok_or_else(|| AppError::other("Remote not found"))
    }

    pub fn upsert(&self, mut remote: Remote) -> Result<Remote> {
        validate(&remote)?;
        let mut list = self.remotes.lock().unwrap();
        if remote.id.is_empty() {
            remote.id = uuid::Uuid::new_v4().to_string();
        }
        match list.iter_mut().find(|r| r.id == remote.id) {
            Some(existing) => *existing = remote.clone(),
            None => list.push(remote.clone()),
        }
        persist(&self.path, &list)?;
        Ok(remote)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let mut list = self.remotes.lock().unwrap();
        list.retain(|r| r.id != id);
        persist(&self.path, &list)
    }
}

fn validate(r: &Remote) -> Result<()> {
    if r.name.trim().is_empty() || r.host.trim().is_empty() || r.user.trim().is_empty() {
        return Err(AppError::other("Name, host and user are required"));
    }
    if r.port == 0 {
        return Err(AppError::other("Port must be between 1 and 65535"));
    }
    if let Auth::Key { path } = &r.auth {
        if path.trim().is_empty() {
            return Err(AppError::other("Choose a key file"));
        }
    }
    Ok(())
}

fn persist(path: &Path, list: &[Remote]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(list).unwrap())?;
    fs::rename(&tmp, path)?;
    Ok(())
}

// ── Keychain ─────────────────────────────────────────────────────────

fn entry(id: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(KEYCHAIN_SERVICE, id).map_err(|e| AppError::other(format!("Keychain: {e}")))
}

pub fn get_secret(id: &str) -> Option<String> {
    entry(id).ok()?.get_password().ok()
}

pub fn set_secret(id: &str, secret: &str) -> Result<()> {
    entry(id)?
        .set_password(secret)
        .map_err(|e| AppError::other(format!("Could not save to Keychain: {e}")))
}

pub fn delete_secret(id: &str) {
    if let Ok(e) = entry(id) {
        let _ = e.delete_credential();
    }
}

// ── ~/.ssh/config import ─────────────────────────────────────────────

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn expand_tilde(p: &str) -> PathBuf {
    if p == "~" {
        home_dir()
    } else if let Some(rest) = p.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(p)
    }
}

/// Reads ~/.ssh/config and returns one candidate remote per concrete `Host`
/// alias (wildcard patterns and `Match` blocks are skipped).
pub fn import_ssh_config() -> Vec<Remote> {
    let path = home_dir().join(".ssh/config");
    let text = fs::read_to_string(path).unwrap_or_default();
    let default_user = std::env::var("USER").unwrap_or_else(|_| "root".into());
    parse_ssh_config(&text, &default_user, |p| expand_tilde(p).exists())
}

#[derive(Default, Clone)]
struct HostBlock {
    alias: String,
    hostname: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identity: Option<String>,
}

fn unquote(s: &str) -> &str {
    s.trim().trim_matches('"')
}

pub(crate) fn parse_ssh_config(
    text: &str,
    default_user: &str,
    key_exists: impl Fn(&str) -> bool,
) -> Vec<Remote> {
    let mut blocks: Vec<HostBlock> = Vec::new();
    // Indices into `blocks` that the current section applies to.
    let mut current: Vec<usize> = Vec::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.find(|c: char| c.is_whitespace() || c == '=') {
            Some(i) => (&line[..i], line[i..].trim_start_matches(|c: char| c.is_whitespace() || c == '=')),
            None => continue,
        };
        let value = unquote(value);
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                current.clear();
                for pattern in value.split_whitespace() {
                    if pattern.contains(['*', '?', '!']) {
                        continue;
                    }
                    blocks.push(HostBlock { alias: pattern.to_string(), ..Default::default() });
                    current.push(blocks.len() - 1);
                }
            }
            "match" => current.clear(),
            "hostname" => current.iter().for_each(|&i| {
                blocks[i].hostname.get_or_insert(value.to_string());
            }),
            "user" => current.iter().for_each(|&i| {
                blocks[i].user.get_or_insert(value.to_string());
            }),
            "port" => {
                if let Ok(p) = value.parse() {
                    current.iter().for_each(|&i| {
                        blocks[i].port.get_or_insert(p);
                    });
                }
            }
            "identityfile" => current.iter().for_each(|&i| {
                blocks[i].identity.get_or_insert(value.to_string());
            }),
            _ => {}
        }
    }

    blocks
        .into_iter()
        .map(|b| {
            let auth = match b.identity {
                // A key path that doesn't exist on this machine falls back to the agent.
                Some(path) if key_exists(&path) => Auth::Key { path },
                _ => Auth::Agent,
            };
            Remote {
                id: String::new(),
                name: b.alias.clone(),
                host: b.hostname.unwrap_or(b.alias),
                port: b.port.unwrap_or(22),
                user: b.user.unwrap_or_else(|| default_user.to_string()),
                auth,
                default_path: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hosts_and_skips_wildcards() {
        let cfg = r#"
Host *
  IdentityFile ~/.ssh/id_ed25519

Host box other
  HostName 10.0.0.5
  User felipe
  Port 2222
  IdentityFile "~/.ssh/box.key"

Host missing-key
  HostName example.com
  IdentityFile /nope/id_rsa

Match host foo
  User ignored

Host plain
"#;
        let r = parse_ssh_config(cfg, "me", |p| p != "/nope/id_rsa");
        let names: Vec<_> = r.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["box", "other", "missing-key", "plain"]);

        assert_eq!(r[0].host, "10.0.0.5");
        assert_eq!(r[0].user, "felipe");
        assert_eq!(r[0].port, 2222);
        assert_eq!(r[0].auth, Auth::Key { path: "~/.ssh/box.key".into() });
        assert_eq!(r[1].host, "10.0.0.5");

        assert_eq!(r[2].auth, Auth::Agent, "missing key file falls back to agent");
        assert_eq!(r[3].host, "plain");
        assert_eq!(r[3].user, "me");
        assert_eq!(r[3].port, 22);
    }

    #[test]
    fn first_value_wins_and_equals_syntax() {
        let cfg = "Host a\n  User=first\n  User second\n";
        let r = parse_ssh_config(cfg, "me", |_| true);
        assert_eq!(r[0].user, "first");
    }
}
