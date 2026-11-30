mod conn;
mod error;
mod files;
mod known_hosts;
mod store;
mod transfer;

use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use tauri::{AppHandle, Manager, State};

use crate::{
    conn::Conn,
    error::{AppError, Result},
    files::Listing,
    store::{Remote, Store},
    transfer::Direction,
};

pub struct AppState {
    store: Store,
    /// Browsing connection per remote id.
    conns: Mutex<HashMap<String, Arc<Mutex<Conn>>>>,
    /// The secret that last worked for each connected remote, kept in memory
    /// only, so transfers (which open their own connection) can reuse it.
    secrets: Mutex<HashMap<String, Option<String>>>,
    /// Cancel flags of running transfers.
    transfers: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

type AppStateRef<'a> = State<'a, Arc<AppState>>;

impl AppState {
    fn conn(&self, id: &str) -> Result<Arc<Mutex<Conn>>> {
        self.conns
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::new("NOT_CONNECTED", "Not connected"))
    }

    fn secret(&self, id: &str) -> Option<String> {
        self.secrets.lock().unwrap().get(id).cloned().flatten()
    }

    fn open(&self, id: &str, secret: Option<String>) -> Result<()> {
        let remote = self.store.get(id)?;
        let conn = conn::connect(&remote, secret.as_deref())?;
        self.conns.lock().unwrap().insert(id.to_string(), Arc::new(Mutex::new(conn)));
        self.secrets.lock().unwrap().insert(id.to_string(), secret);
        Ok(())
    }

    fn drop_conn(&self, id: &str) {
        self.conns.lock().unwrap().remove(id);
        self.secrets.lock().unwrap().remove(id);
    }

    /// Runs `f` on the remote's browsing connection. With `retry`, a dropped
    /// connection (laptop slept, server restarted) is reopened once. Only
    /// read-only operations use `retry`, so nothing is ever done twice.
    fn with_conn<T>(&self, id: &str, retry: bool, f: impl Fn(&Conn) -> Result<T>) -> Result<T> {
        let conn = self.conn(id)?;
        let first = f(&conn.lock().unwrap());
        match first {
            Err(e) if retry && e.is_transport() => {
                self.open(id, self.secret(id))?;
                let conn = self.conn(id)?;
                let guard = conn.lock().unwrap();
                f(&guard)
            }
            other => other,
        }
    }
}

/// ssh2 is blocking: keep it off the async runtime's worker threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::other(e.to_string()))?
}

// ── Remotes ──────────────────────────────────────────────────────────

#[tauri::command]
fn remotes_list(state: AppStateRef<'_>) -> Vec<Remote> {
    state.store.list()
}

#[tauri::command]
fn remote_save(state: AppStateRef<'_>, remote: Remote, secret: Option<String>) -> Result<Remote> {
    let changed = !remote.id.is_empty() && state.store.get(&remote.id).ok().as_ref() != Some(&remote);
    let saved = state.store.upsert(remote)?;
    if changed {
        state.drop_conn(&saved.id);
    }
    if let Some(s) = secret.filter(|s| !s.is_empty()) {
        store::set_secret(&saved.id, &s)?;
    }
    Ok(saved)
}

#[tauri::command]
fn remote_delete(state: AppStateRef<'_>, id: String) -> Result<()> {
    state.drop_conn(&id);
    store::delete_secret(&id);
    state.store.delete(&id)
}

#[tauri::command]
fn remote_forget_secret(id: String) {
    store::delete_secret(&id);
}

#[tauri::command]
fn ssh_config_import() -> Vec<Remote> {
    store::import_ssh_config()
}

// ── Connections ──────────────────────────────────────────────────────

/// Connects and returns the folder to open first.
#[tauri::command]
async fn connect(
    state: AppStateRef<'_>,
    id: String,
    secret: Option<String>,
    remember: bool,
) -> Result<String> {
    let st = state.inner().clone();
    blocking(move || {
        let remote = st.store.get(&id)?;
        let typed = secret.filter(|s| !s.is_empty());
        let effective = typed.clone().or_else(|| match remote.auth {
            store::Auth::Agent => None,
            _ => store::get_secret(&id),
        });
        st.open(&id, effective)?;
        if let (Some(s), true) = (&typed, remember) {
            store::set_secret(&id, s)?;
        }
        let start = remote.default_path.filter(|p| !p.trim().is_empty()).unwrap_or_else(|| ".".into());
        st.with_conn(&id, false, |c| {
            let p = c
                .sftp
                .realpath(Path::new(&start))
                .or_else(|_| c.sftp.realpath(Path::new(".")))?;
            Ok(p.to_string_lossy().into_owned())
        })
    })
    .await
}

#[tauri::command]
fn disconnect(state: AppStateRef<'_>, id: String) {
    state.drop_conn(&id);
}

#[tauri::command]
fn trust_host_key(host: String, port: u16, key: String) -> Result<()> {
    known_hosts::trust(&host, port, &key)
}

// ── Files ────────────────────────────────────────────────────────────

#[tauri::command]
fn local_home() -> String {
    files::local_home().to_string_lossy().into_owned()
}

#[tauri::command]
async fn list_local(path: String) -> Result<Listing> {
    blocking(move || files::list_local(&path)).await
}

#[tauri::command]
async fn list_remote(state: AppStateRef<'_>, id: String, path: String) -> Result<Listing> {
    let st = state.inner().clone();
    blocking(move || st.with_conn(&id, true, |c| files::list_remote(&c.sftp, &path))).await
}

#[tauri::command]
async fn remote_mkdir(state: AppStateRef<'_>, id: String, path: String) -> Result<()> {
    let st = state.inner().clone();
    blocking(move || st.with_conn(&id, false, |c| files::remote_mkdir(&c.sftp, &path))).await
}

#[tauri::command]
async fn remote_rename(state: AppStateRef<'_>, id: String, from: String, to: String) -> Result<()> {
    let st = state.inner().clone();
    blocking(move || st.with_conn(&id, false, |c| files::remote_rename(&c.sftp, &from, &to))).await
}

#[tauri::command]
async fn remote_remove(state: AppStateRef<'_>, id: String, paths: Vec<String>) -> Result<()> {
    let st = state.inner().clone();
    blocking(move || {
        st.with_conn(&id, false, |c| {
            paths.iter().try_for_each(|p| files::remote_remove(&c.sftp, p))
        })
    })
    .await
}

// ── Transfers ────────────────────────────────────────────────────────

#[tauri::command]
fn transfer_start(
    app: AppHandle,
    state: AppStateRef<'_>,
    remote_id: String,
    direction: Direction,
    sources: Vec<String>,
    dest_dir: String,
) -> Result<String> {
    if sources.is_empty() {
        return Err(AppError::other("Nothing selected"));
    }
    // Transfers reuse the browsing connection's credentials, so require one.
    state.conn(&remote_id)?;
    let remote = state.store.get(&remote_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let cancel = Arc::new(AtomicBool::new(false));
    state.transfers.lock().unwrap().insert(id.clone(), cancel.clone());
    let job = transfer::Job {
        id: id.clone(),
        secret: state.secret(&remote_id),
        remote,
        direction,
        sources,
        dest_dir,
    };
    transfer::spawn(app, state.inner().clone(), job, cancel);
    Ok(id)
}

#[tauri::command]
fn transfer_cancel(state: AppStateRef<'_>, id: String) {
    if let Some(flag) = state.transfers.lock().unwrap().get(&id) {
        flag.store(true, Ordering::Relaxed);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let path = app.path().app_config_dir()?.join("remotes.json");
            app.manage(Arc::new(AppState {
                store: Store::load(path),
                conns: Mutex::default(),
                secrets: Mutex::default(),
                transfers: Mutex::default(),
            }));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            remotes_list,
            remote_save,
            remote_delete,
            remote_forget_secret,
            ssh_config_import,
            connect,
            disconnect,
            trust_host_key,
            local_home,
            list_local,
            list_remote,
            remote_mkdir,
            remote_rename,
            remote_remove,
            transfer_start,
            transfer_cancel,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
