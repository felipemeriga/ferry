import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Auth = { type: "agent" } | { type: "key"; path: string } | { type: "password" };

export interface Remote {
  id: string;
  name: string;
  host: string;
  port: number;
  user: string;
  auth: Auth;
  defaultPath?: string | null;
}

export interface Entry {
  name: string;
  path: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  modified: number | null;
}

export interface Listing {
  path: string;
  entries: Entry[];
}

export interface AppError {
  code: string;
  message: string;
  detail?: Record<string, any>;
}

export type TransferState = "preparing" | "running" | "done" | "error" | "cancelled";

export interface TransferEvent {
  id: string;
  remoteId: string;
  direction: "upload" | "download";
  label: string;
  destDir: string;
  transferred: number;
  total: number;
  filesDone: number;
  filesTotal: number;
  current: string;
  state: TransferState;
  error: string | null;
}

export function asError(e: unknown): AppError {
  if (e && typeof e === "object" && "message" in e) return e as AppError;
  return { code: "ERROR", message: String(e) };
}

export const api = {
  remotesList: () => invoke<Remote[]>("remotes_list"),
  remoteSave: (remote: Remote, secret?: string) => invoke<Remote>("remote_save", { remote, secret: secret || null }),
  remoteDelete: (id: string) => invoke<void>("remote_delete", { id }),
  remoteForgetSecret: (id: string) => invoke<void>("remote_forget_secret", { id }),
  sshConfigImport: () => invoke<Remote[]>("ssh_config_import"),

  connect: (id: string, secret?: string, remember = false) =>
    invoke<string>("connect", { id, secret: secret || null, remember }),
  disconnect: (id: string) => invoke<void>("disconnect", { id }),
  trustHostKey: (host: string, port: number, key: string) => invoke<void>("trust_host_key", { host, port, key }),

  localHome: () => invoke<string>("local_home"),
  listLocal: (path: string) => invoke<Listing>("list_local", { path }),
  listRemote: (id: string, path: string) => invoke<Listing>("list_remote", { id, path }),
  remoteMkdir: (id: string, path: string) => invoke<void>("remote_mkdir", { id, path }),
  remoteRename: (id: string, from: string, to: string) => invoke<void>("remote_rename", { id, from, to }),
  remoteRemove: (id: string, paths: string[]) => invoke<void>("remote_remove", { id, paths }),

  transferStart: (remoteId: string, direction: "upload" | "download", sources: string[], destDir: string) =>
    invoke<string>("transfer_start", { remoteId, direction, sources, destDir }),
  transferCancel: (id: string) => invoke<void>("transfer_cancel", { id }),
  onTransfer: (cb: (e: TransferEvent) => void): Promise<UnlistenFn> =>
    listen<TransferEvent>("transfer", (ev) => cb(ev.payload)),
};

export function joinPath(dir: string, name: string) {
  return dir.endsWith("/") ? dir + name : `${dir}/${name}`;
}

export function parentPath(p: string) {
  if (p === "/" || p === "") return null;
  const trimmed = p.replace(/\/+$/, "");
  const i = trimmed.lastIndexOf("/");
  return i <= 0 ? "/" : trimmed.slice(0, i);
}

export function formatSize(n: number) {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) {
    v /= 1024;
    u++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[u]}`;
}

export function formatDate(secs: number | null) {
  if (!secs) return "";
  const d = new Date(secs * 1000);
  const sameYear = d.getFullYear() === new Date().getFullYear();
  return d.toLocaleString(undefined, {
    day: "2-digit",
    month: "short",
    ...(sameYear ? { hour: "2-digit", minute: "2-digit" } : { year: "numeric" }),
  });
}

export const isMac = navigator.userAgent.includes("Mac");
/** Where secrets are stored, for UI text. */
export const KEYCHAIN = isMac ? "macOS Keychain" : "system keyring";
