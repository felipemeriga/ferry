import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { api, asError, isMac, joinPath, KEYCHAIN, type AppError, type Listing, type Remote } from "./api";
import { DialogProvider, useDialogs } from "./dialogs";
import { FilePane } from "./FilePane";
import { ImportDialog, RemoteForm } from "./RemoteForm";
import { Transfers, type TransferRow } from "./Transfers";
import "./styles.css";

type PaneState = { listing: Listing | null; loading: boolean; error: string; selected: Set<string> };
const emptyPane: PaneState = { listing: null, loading: false, error: "", selected: new Set() };
type Status = "idle" | "connecting" | "connected" | "error";

function baseName(p: string) {
  return p.replace(/\/+$/, "").split("/").pop() || p;
}

export default function App() {
  return (
    <DialogProvider>
      <Ferry />
    </DialogProvider>
  );
}

function Ferry() {
  const dialogs = useDialogs();
  const [home, setHome] = useState("");
  const [remotes, setRemotes] = useState<Remote[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [status, setStatus] = useState<Record<string, Status>>({});
  const [statusMsg, setStatusMsg] = useState<Record<string, string>>({});
  /** Last folder per remote, so switching remotes keeps your place. */
  const remotePaths = useRef<Record<string, string>>({});
  const [local, setLocal] = useState<PaneState>(emptyPane);
  const [remote, setRemote] = useState<PaneState>(emptyPane);
  const [transfers, setTransfers] = useState<TransferRow[]>([]);
  const [form, setForm] = useState<{ remote?: Remote } | null>(null);
  const [importing, setImporting] = useState(false);
  const [dropHint, setDropHint] = useState<string | null>(null);
  const [toast, setToast] = useState<{ text: string; error?: boolean } | null>(null);
  const remotePaneRef = useRef<HTMLElement>(null);

  const active = remotes.find((r) => r.id === activeId) ?? null;
  const connected = !!activeId && status[activeId] === "connected";

  // Refs for event listeners registered once.
  const live = useRef({ active, connected, local, remote, remotes });
  live.current = { active, connected, local, remote, remotes };

  const showToast = useCallback((text: string, error = false) => {
    setToast({ text, error });
    window.setTimeout(() => setToast((t) => (t?.text === text ? null : t)), error ? 6000 : 3000);
  }, []);

  // ── Listings ──────────────────────────────────────────────────────
  const loadLocal = useCallback(async (path: string) => {
    setLocal((s) => ({ ...s, loading: true, error: "" }));
    try {
      const listing = await api.listLocal(path);
      setLocal({ listing, loading: false, error: "", selected: new Set() });
    } catch (e) {
      setLocal((s) => ({ ...s, loading: false, error: asError(e).message }));
    }
  }, []);

  const loadRemote = useCallback(async (id: string, path: string) => {
    setRemote((s) => ({ ...s, loading: true, error: "" }));
    try {
      const listing = await api.listRemote(id, path);
      remotePaths.current[id] = listing.path;
      setRemote((s) =>
        live.current.active?.id === id ? { listing, loading: false, error: "", selected: new Set() } : s,
      );
    } catch (e) {
      const err = asError(e);
      if (err.code === "NOT_CONNECTED" || err.code === "SESSION") {
        setStatus((s) => ({ ...s, [id]: "error" }));
        setStatusMsg((s) => ({ ...s, [id]: err.message }));
      }
      setRemote((s) => ({ ...s, loading: false, error: err.message }));
    }
  }, []);

  useEffect(() => {
    api.localHome().then((h) => {
      setHome(h);
      loadLocal(h);
    });
    api.remotesList().then(setRemotes);
  }, [loadLocal]);

  // ── Connecting ────────────────────────────────────────────────────
  const connect = useCallback(
    async (r: Remote, secret?: string, remember = false, lastError?: string): Promise<void> => {
      setStatus((s) => ({ ...s, [r.id]: "connecting" }));
      setStatusMsg((s) => ({ ...s, [r.id]: "" }));
      try {
        const start = await api.connect(r.id, secret, remember);
        setStatus((s) => ({ ...s, [r.id]: "connected" }));
        await loadRemote(r.id, remotePaths.current[r.id] ?? start);
      } catch (e) {
        const err = asError(e) as AppError;
        const fail = () => {
          setStatus((s) => ({ ...s, [r.id]: "error" }));
          setStatusMsg((s) => ({ ...s, [r.id]: err.message }));
        };
        if (err.code === "HOST_KEY_UNKNOWN" && err.detail) {
          const d = err.detail;
          const ok = await dialogs.confirm({
            title: "Trust this server?",
            confirmLabel: "Trust and connect",
            message: (
              <>
                <p>
                  This is the first connection to <strong>{d.host}</strong>. Check that the fingerprint matches the
                  server before continuing:
                </p>
                <p className="mono box">
                  {d.keyType}
                  <br />
                  {d.fingerprint}
                </p>
                <p className="muted">It will be added to ~/.ssh/known_hosts, the same as answering “yes” in ssh.</p>
              </>
            ),
          });
          if (!ok) return fail();
          await api.trustHostKey(d.host, d.port, d.key);
          return connect(r, secret, remember);
        }
        if (err.code === "HOST_KEY_CHANGED") {
          fail();
          await dialogs.confirm({
            title: "Host key changed",
            alert: true,
            danger: true,
            confirmLabel: "Close",
            message: <p>{err.message}</p>,
          });
          return;
        }
        const kind = err.detail?.kind as "password" | "passphrase" | undefined;
        if ((err.code === "NEED_SECRET" || (err.code === "AUTH_FAILED" && secret !== undefined)) && kind) {
          const res = await dialogs.prompt({
            title: `Connect to ${r.name}`,
            label: kind === "password" ? `Password for ${r.user}@${r.host}` : "Key passphrase",
            password: true,
            remember: true,
            confirmLabel: "Connect",
            error: err.code === "AUTH_FAILED" ? err.message : lastError,
          });
          if (!res) return fail();
          return connect(r, res.value, res.remember, undefined);
        }
        fail();
      }
    },
    [dialogs, loadRemote],
  );

  function selectRemote(r: Remote) {
    setActiveId(r.id);
    live.current.active = r;
    setRemote(emptyPane);
    if (status[r.id] === "connected") loadRemote(r.id, remotePaths.current[r.id] ?? ".");
    else if (status[r.id] !== "connecting") connect(r);
  }

  async function disconnect(r: Remote) {
    await api.disconnect(r.id);
    setStatus((s) => ({ ...s, [r.id]: "idle" }));
    if (activeId === r.id) setRemote(emptyPane);
  }

  async function deleteRemote(r: Remote) {
    const ok = await dialogs.confirm({
      title: `Remove ${r.name}?`,
      message: <p>The saved connection and any secret in the {KEYCHAIN} are removed. Nothing on the server changes.</p>,
      confirmLabel: "Remove",
      danger: true,
    });
    if (!ok) return;
    await api.remoteDelete(r.id);
    setRemotes((list) => list.filter((x) => x.id !== r.id));
    if (activeId === r.id) {
      setActiveId(null);
      setRemote(emptyPane);
    }
  }

  // ── Transfers ─────────────────────────────────────────────────────
  useEffect(() => {
    const un = api.onTransfer((ev) => {
      setTransfers((rows) => {
        const i = rows.findIndex((r) => r.id === ev.id);
        const remoteName = live.current.remotes.find((r) => r.id === ev.remoteId)?.name ?? "";
        const row = { ...ev, startedAt: i >= 0 ? rows[i].startedAt : Date.now(), remoteName };
        if (i < 0) return [...rows, row];
        const next = [...rows];
        next[i] = row;
        return next;
      });
      if (ev.state === "done" || ev.state === "error") {
        const { active, local, remote } = live.current;
        if (ev.direction === "download" && local.listing?.path === ev.destDir) loadLocal(ev.destDir);
        if (ev.direction === "upload" && active?.id === ev.remoteId && remote.listing?.path === ev.destDir)
          loadRemote(ev.remoteId, ev.destDir);
        if (ev.state === "done") showToast(`${ev.direction === "upload" ? "Uploaded" : "Downloaded"} ${ev.label}`);
      }
    });
    return () => {
      un.then((f) => f());
    };
  }, [loadLocal, loadRemote, showToast]);

  const startTransfer = useCallback(
    async (direction: "upload" | "download", sources: string[]) => {
      const { active, connected, local, remote } = live.current;
      if (!active || !connected || !sources.length) return;
      const target = direction === "upload" ? remote.listing : local.listing;
      if (!target) return;
      const existing = new Set(target.entries.map((e) => e.name));
      const clashes = sources.map(baseName).filter((n) => existing.has(n));
      if (clashes.length) {
        const ok = await dialogs.confirm({
          title: "Replace existing items?",
          message: (
            <>
              <p>
                {clashes.length === 1 ? (
                  <>
                    <strong>{clashes[0]}</strong> already exists in {target.path}.
                  </>
                ) : (
                  <>
                    {clashes.length} items already exist in {target.path}.
                  </>
                )}{" "}
                Files with the same name are overwritten; folders are merged.
              </p>
            </>
          ),
          confirmLabel: "Replace",
          danger: true,
        });
        if (!ok) return;
      }
      try {
        await api.transferStart(active.id, direction, sources, target.path);
      } catch (e) {
        showToast(asError(e).message, true);
      }
    },
    [dialogs, showToast],
  );

  // Drag files from Finder onto the remote pane to upload them.
  useEffect(() => {
    const overRemote = (pos: { x: number; y: number }) => {
      const rect = remotePaneRef.current?.getBoundingClientRect();
      if (!rect) return false;
      const x = pos.x / window.devicePixelRatio;
      const y = pos.y / window.devicePixelRatio;
      return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
    };
    const un = getCurrentWebview().onDragDropEvent((event) => {
      const { active, connected, remote } = live.current;
      const p = event.payload;
      if (p.type === "leave" || !active || !connected || !remote.listing) return setDropHint(null);
      if (p.type === "enter" || p.type === "over") {
        setDropHint(overRemote(p.position) ? `Upload to ${active.name}:${remote.listing.path}` : null);
      } else if (p.type === "drop") {
        setDropHint(null);
        if (overRemote(p.position)) startTransfer("upload", p.paths);
      }
    });
    return () => {
      un.then((f) => f());
    };
  }, [startTransfer]);

  // ── Remote file actions ───────────────────────────────────────────
  async function newFolder() {
    if (!active || !remote.listing) return;
    const res = await dialogs.prompt({ title: "New folder", label: "Name", confirmLabel: "Create" });
    if (!res) return;
    try {
      await api.remoteMkdir(active.id, joinPath(remote.listing.path, res.value));
      loadRemote(active.id, remote.listing.path);
    } catch (e) {
      showToast(asError(e).message, true);
    }
  }

  async function rename() {
    if (!active || !remote.listing || remote.selected.size !== 1) return;
    const from = [...remote.selected][0];
    const res = await dialogs.prompt({ title: "Rename", label: "New name", initial: baseName(from), confirmLabel: "Rename" });
    if (!res || res.value === baseName(from)) return;
    try {
      await api.remoteRename(active.id, from, joinPath(remote.listing.path, res.value));
      loadRemote(active.id, remote.listing.path);
    } catch (e) {
      showToast(asError(e).message, true);
    }
  }

  async function remove() {
    if (!active || !remote.listing || !remote.selected.size) return;
    const paths = [...remote.selected];
    const ok = await dialogs.confirm({
      title: paths.length === 1 ? `Delete ${baseName(paths[0])}?` : `Delete ${paths.length} items?`,
      message: (
        <p>
          This permanently deletes them on <strong>{active.name}</strong>, including everything inside folders. It
          cannot be undone.
        </p>
      ),
      confirmLabel: "Delete",
      danger: true,
    });
    if (!ok) return;
    try {
      await api.remoteRemove(active.id, paths);
    } catch (e) {
      showToast(asError(e).message, true);
    }
    loadRemote(active.id, remote.listing.path);
  }

  // ── Render ────────────────────────────────────────────────────────
  const activeTransfers = transfers.filter((t) => t.state === "running" || t.state === "preparing").length;

  return (
    <div className="app">
      <aside className="sidebar">
        <div className="brand">
          <span className="logo">⛴</span> Ferry
        </div>
        <div className="side-label">Remotes</div>
        <ul className="remotes">
          {remotes.map((r) => {
            const st = status[r.id] ?? "idle";
            return (
              <li
                key={r.id}
                className={`${r.id === activeId ? "active" : ""}`}
                onClick={() => selectRemote(r)}
                title={statusMsg[r.id] || `${r.user}@${r.host}${r.port !== 22 ? ":" + r.port : ""}`}
              >
                <span className={`dot ${st}`} />
                <div className="r-text">
                  <div className="r-name">{r.name}</div>
                  <div className="r-host">
                    {r.user}@{r.host}
                  </div>
                </div>
                <div className="r-actions" onClick={(e) => e.stopPropagation()}>
                  <button title="Edit" onClick={() => setForm({ remote: r })}>
                    ✎
                  </button>
                  <button title="Remove" onClick={() => deleteRemote(r)}>
                    🗑
                  </button>
                </div>
              </li>
            );
          })}
          {!remotes.length && <li className="empty">No remotes yet</li>}
        </ul>
        <div className="side-buttons">
          <button className="primary" onClick={() => setForm({})}>
            + Add remote
          </button>
          <button onClick={() => setImporting(true)}>Import ~/.ssh/config</button>
        </div>
      </aside>

      <main className="main">
        <div className="panes">
          <FilePane
            title={<>💻 {isMac ? "This Mac" : "This computer"}</>}
            listing={local.listing}
            loading={local.loading}
            error={local.error}
            selected={local.selected}
            onSelect={(selected) => setLocal((s) => ({ ...s, selected }))}
            onNavigate={loadLocal}
            onRefresh={() => local.listing && loadLocal(local.listing.path)}
          />

          <div className="transfer-buttons">
            <button
              className="primary"
              title="Upload selected to the remote folder"
              disabled={!connected || !local.selected.size || !remote.listing}
              onClick={() => startTransfer("upload", [...local.selected])}
            >
              →
            </button>
            <button
              className="primary"
              title="Download selected to the local folder"
              disabled={!connected || !remote.selected.size || !local.listing}
              onClick={() => startTransfer("download", [...remote.selected])}
            >
              ←
            </button>
          </div>

          <FilePane
            paneRef={remotePaneRef}
            title={
              active ? (
                <>
                  🌐 {active.name}
                  <span className="muted small"> {status[active.id] === "connecting" ? "connecting…" : ""}</span>
                </>
              ) : (
                <>🌐 Remote</>
              )
            }
            listing={connected ? remote.listing : null}
            loading={connected && remote.loading}
            error={connected ? remote.error : ""}
            selected={remote.selected}
            onSelect={(selected) => setRemote((s) => ({ ...s, selected }))}
            onNavigate={(p) => active && loadRemote(active.id, p)}
            onRefresh={() => active && remote.listing && loadRemote(active.id, remote.listing.path)}
            dropHint={dropHint}
            actions={
              connected && active ? (
                <>
                  <button onClick={newFolder}>New folder</button>
                  <button disabled={remote.selected.size !== 1} onClick={rename}>
                    Rename
                  </button>
                  <button className="danger-text" disabled={!remote.selected.size} onClick={remove}>
                    Delete
                  </button>
                  <button onClick={() => disconnect(active)}>Disconnect</button>
                </>
              ) : null
            }
            placeholder={
              !active ? (
                <p>Choose a remote on the left, or add one.</p>
              ) : status[active.id] === "connecting" ? (
                <p>Connecting to {active.host}…</p>
              ) : (
                <div>
                  {statusMsg[active.id] && <p className="err">{statusMsg[active.id]}</p>}
                  <button className="primary" onClick={() => connect(active)}>
                    Connect
                  </button>
                </div>
              )
            }
          />
        </div>

        <Transfers
          rows={transfers}
          onClear={() => setTransfers((rows) => rows.filter((r) => r.state === "running" || r.state === "preparing"))}
        />
        <footer className="statusbar">
          <span>{connected && active ? `Connected to ${active.user}@${active.host}` : "Not connected"}</span>
          <span>{activeTransfers ? `${activeTransfers} transfer${activeTransfers > 1 ? "s" : ""} running` : ""}</span>
        </footer>
      </main>

      {form && (
        <RemoteForm
          initial={form.remote}
          homeDir={home}
          onClose={() => setForm(null)}
          onSaved={(saved) => {
            setRemotes((list) => (list.some((r) => r.id === saved.id) ? list.map((r) => (r.id === saved.id ? saved : r)) : [...list, saved]));
            setForm(null);
            // Saving may have changed host/auth (the backend drops the old
            // connection), so always connect fresh.
            setActiveId(saved.id);
            live.current.active = saved;
            setRemote(emptyPane);
            connect(saved);
          }}
        />
      )}
      {importing && (
        <ImportDialog
          existing={remotes}
          onClose={() => setImporting(false)}
          onDone={(added) => {
            setRemotes((list) => [...list, ...added]);
            setImporting(false);
            showToast(`Imported ${added.length} remote${added.length === 1 ? "" : "s"}`);
          }}
        />
      )}
      {toast && <div className={`toast ${toast.error ? "error" : ""}`}>{toast.text}</div>}
    </div>
  );
}
