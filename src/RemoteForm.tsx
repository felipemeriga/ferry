import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, asError, KEYCHAIN, type Auth, type Remote } from "./api";
import { Modal } from "./dialogs";

type Props = {
  initial?: Remote;
  homeDir: string;
  onSaved: (r: Remote) => void;
  onClose: () => void;
};

export function RemoteForm({ initial, homeDir, onSaved, onClose }: Props) {
  const [name, setName] = useState(initial?.name ?? "");
  const [host, setHost] = useState(initial?.host ?? "");
  const [port, setPort] = useState(String(initial?.port ?? 22));
  const [user, setUser] = useState(initial?.user ?? "");
  const [authType, setAuthType] = useState<Auth["type"]>(initial?.auth.type ?? "agent");
  const [keyPath, setKeyPath] = useState(initial?.auth.type === "key" ? initial.auth.path : "~/.ssh/id_ed25519");
  const [secret, setSecret] = useState("");
  const [defaultPath, setDefaultPath] = useState(initial?.defaultPath ?? "");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);

  async function browseKey() {
    const picked = await open({ title: "Choose a private key", defaultPath: `${homeDir}/.ssh`, multiple: false, directory: false });
    if (typeof picked === "string") setKeyPath(picked.startsWith(homeDir + "/") ? "~" + picked.slice(homeDir.length) : picked);
  }

  async function save(e: React.FormEvent) {
    e.preventDefault();
    setError("");
    const portNum = Number(port);
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) return setError("Port must be between 1 and 65535");
    const auth: Auth = authType === "key" ? { type: "key", path: keyPath.trim() } : { type: authType };
    const remote: Remote = {
      id: initial?.id ?? "",
      name: name.trim() || host.trim(),
      host: host.trim(),
      port: portNum,
      user: user.trim(),
      auth,
      defaultPath: defaultPath.trim() || null,
    };
    setSaving(true);
    try {
      onSaved(await api.remoteSave(remote, authType === "agent" ? undefined : secret));
    } catch (err) {
      setError(asError(err).message);
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal title={initial ? `Edit ${initial.name}` : "Add remote"} onClose={onClose}>
      <form onSubmit={save} className="form">
        {error && <div className="form-error">{error}</div>}
        <label className="field">
          <span>Name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="My server" autoFocus />
        </label>
        <div className="row">
          <label className="field grow">
            <span>Host</span>
            <input value={host} onChange={(e) => setHost(e.target.value)} placeholder="example.com or 10.0.0.5" spellCheck={false} required />
          </label>
          <label className="field port">
            <span>Port</span>
            <input value={port} onChange={(e) => setPort(e.target.value)} inputMode="numeric" />
          </label>
        </div>
        <label className="field">
          <span>User</span>
          <input value={user} onChange={(e) => setUser(e.target.value)} placeholder="ubuntu" spellCheck={false} required />
        </label>

        <div className="field">
          <span>Authentication</span>
          <div className="segmented">
            {(
              [
                ["agent", "SSH agent"],
                ["key", "Key file"],
                ["password", "Password"],
              ] as const
            ).map(([v, label]) => (
              <button type="button" key={v} className={authType === v ? "on" : ""} onClick={() => setAuthType(v)}>
                {label}
              </button>
            ))}
          </div>
          {authType === "agent" && <small>Uses the keys loaded in ssh-agent (see <code>ssh-add -l</code>).</small>}
        </div>

        {authType === "key" && (
          <>
            <div className="row">
              <label className="field grow">
                <span>Private key</span>
                <input value={keyPath} onChange={(e) => setKeyPath(e.target.value)} spellCheck={false} />
              </label>
              <button type="button" className="align-end" onClick={browseKey}>
                Browse…
              </button>
            </div>
            <label className="field">
              <span>Passphrase (only if the key has one)</span>
              <input type="password" value={secret} onChange={(e) => setSecret(e.target.value)} placeholder={initial ? "Unchanged" : ""} />
              <small>Saved in the {KEYCHAIN}, never in a file.</small>
            </label>
          </>
        )}
        {authType === "password" && (
          <label className="field">
            <span>Password (optional — asked on connect if empty)</span>
            <input type="password" value={secret} onChange={(e) => setSecret(e.target.value)} placeholder={initial ? "Unchanged" : ""} />
            <small>Saved in the {KEYCHAIN}, never in a file.</small>
          </label>
        )}

        <label className="field">
          <span>Start folder (optional)</span>
          <input value={defaultPath} onChange={(e) => setDefaultPath(e.target.value)} placeholder="Login folder" spellCheck={false} />
        </label>

        <div className="modal-actions">
          {initial && initial.auth.type !== "agent" && (
            <button
              type="button"
              className="left"
              onClick={async () => {
                await api.remoteForgetSecret(initial.id);
                setError("");
                onClose();
              }}
            >
              Forget saved secret
            </button>
          )}
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="primary" disabled={saving}>
            {saving ? "Saving…" : "Save"}
          </button>
        </div>
      </form>
    </Modal>
  );
}

export function ImportDialog({
  existing,
  onDone,
  onClose,
}: {
  existing: Remote[];
  onDone: (added: Remote[]) => void;
  onClose: () => void;
}) {
  const [candidates, setCandidates] = useState<Remote[] | null>(null);
  const [checked, setChecked] = useState<Set<number>>(new Set());
  const [error, setError] = useState("");
  const key = (r: Remote) => `${r.user}@${r.host}:${r.port}`;
  const known = new Set(existing.map(key));

  useEffect(() => {
    api.sshConfigImport().then((list) => {
      setCandidates(list);
      setChecked(new Set(list.map((r, i) => (known.has(key(r)) ? -1 : i)).filter((i) => i >= 0)));
    });
    // Read the file once, when the dialog opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function importSelected() {
    try {
      const added: Remote[] = [];
      for (const i of checked) added.push(await api.remoteSave(candidates![i]));
      onDone(added);
    } catch (e) {
      setError(asError(e).message);
    }
  }

  return (
    <Modal title="Import from ~/.ssh/config" onClose={onClose} wide>
      {error && <div className="form-error">{error}</div>}
      {candidates === null ? (
        <p className="muted">Reading ~/.ssh/config…</p>
      ) : candidates.length === 0 ? (
        <p className="muted">No hosts found in ~/.ssh/config.</p>
      ) : (
        <div className="import-list">
          {candidates.map((r, i) => {
            const dup = known.has(key(r));
            return (
              <label key={i} className={`import-row ${dup ? "dup" : ""}`}>
                <input
                  type="checkbox"
                  checked={checked.has(i)}
                  disabled={dup}
                  onChange={(e) => {
                    const next = new Set(checked);
                    e.target.checked ? next.add(i) : next.delete(i);
                    setChecked(next);
                  }}
                />
                <strong>{r.name}</strong>
                <span className="muted">
                  {r.user}@{r.host}
                  {r.port !== 22 ? `:${r.port}` : ""}
                </span>
                <span className="tag">{r.auth.type === "key" ? r.auth.path.split("/").pop() : "agent"}</span>
                {dup && <span className="tag">already added</span>}
              </label>
            );
          })}
        </div>
      )}
      <div className="modal-actions">
        <button onClick={onClose}>Cancel</button>
        <button className="primary" disabled={!checked.size} onClick={importSelected}>
          Import {checked.size || ""}
        </button>
      </div>
    </Modal>
  );
}
