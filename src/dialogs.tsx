import { KEYCHAIN } from "./api";
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";

/** Promise-based modal dialogs: `await dialogs.confirm(...)`, `await dialogs.prompt(...)`. */

type ConfirmOpts = {
  title: string;
  message: ReactNode;
  confirmLabel?: string;
  danger?: boolean;
  /** Hide the cancel button (plain alert). */
  alert?: boolean;
};

type PromptOpts = {
  title: string;
  message?: ReactNode;
  label: string;
  initial?: string;
  password?: boolean;
  confirmLabel?: string;
  /** Offer a "Save in Keychain" checkbox. */
  remember?: boolean;
  error?: string;
};

export type PromptResult = { value: string; remember: boolean };

type Pending =
  | { kind: "confirm"; opts: ConfirmOpts; resolve: (v: boolean) => void }
  | { kind: "prompt"; opts: PromptOpts; resolve: (v: PromptResult | null) => void };

type Api = {
  confirm: (o: ConfirmOpts) => Promise<boolean>;
  prompt: (o: PromptOpts) => Promise<PromptResult | null>;
};

const Ctx = createContext<Api | null>(null);

export function useDialogs() {
  const v = useContext(Ctx);
  if (!v) throw new Error("useDialogs outside provider");
  return v;
}

export function DialogProvider({ children }: { children: ReactNode }) {
  const [queue, setQueue] = useState<Pending[]>([]);
  const confirm = useCallback(
    (opts: ConfirmOpts) => new Promise<boolean>((resolve) => setQueue((q) => [...q, { kind: "confirm", opts, resolve }])),
    [],
  );
  const prompt = useCallback(
    (opts: PromptOpts) =>
      new Promise<PromptResult | null>((resolve) => setQueue((q) => [...q, { kind: "prompt", opts, resolve }])),
    [],
  );
  const current = queue[0];
  const close = () => setQueue((q) => q.slice(1));

  return (
    <Ctx.Provider value={{ confirm, prompt }}>
      {children}
      {current?.kind === "confirm" && (
        <ConfirmDialog
          opts={current.opts}
          onDone={(v) => {
            current.resolve(v);
            close();
          }}
        />
      )}
      {current?.kind === "prompt" && (
        <PromptDialog
          key={queue.length}
          opts={current.opts}
          onDone={(v) => {
            current.resolve(v);
            close();
          }}
        />
      )}
    </Ctx.Provider>
  );
}

export function Modal({ title, children, onClose, wide }: { title: string; children: ReactNode; onClose: () => void; wide?: boolean }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={`modal ${wide ? "wide" : ""}`} role="dialog" aria-label={title}>
        <h2>{title}</h2>
        {children}
      </div>
    </div>
  );
}

function ConfirmDialog({ opts, onDone }: { opts: ConfirmOpts; onDone: (v: boolean) => void }) {
  return (
    <Modal title={opts.title} onClose={() => onDone(false)}>
      <div className="modal-body">{opts.message}</div>
      <div className="modal-actions">
        {!opts.alert && <button onClick={() => onDone(false)}>Cancel</button>}
        <button autoFocus className={opts.danger ? "danger" : "primary"} onClick={() => onDone(true)}>
          {opts.confirmLabel ?? "OK"}
        </button>
      </div>
    </Modal>
  );
}

function PromptDialog({ opts, onDone }: { opts: PromptOpts; onDone: (v: PromptResult | null) => void }) {
  const [value, setValue] = useState(opts.initial ?? "");
  const [remember, setRemember] = useState(true);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    input.current?.focus();
    // Preselect the name part of a filename, like Finder.
    const dot = (opts.initial ?? "").lastIndexOf(".");
    if (opts.initial && !opts.password) input.current?.setSelectionRange(0, dot > 0 ? dot : opts.initial.length);
  }, [opts]);
  return (
    <Modal title={opts.title} onClose={() => onDone(null)}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (value) onDone({ value, remember: !!opts.remember && remember });
        }}
      >
        {opts.message && <div className="modal-body">{opts.message}</div>}
        {opts.error && <div className="form-error">{opts.error}</div>}
        <label className="field">
          <span>{opts.label}</span>
          <input
            ref={input}
            type={opts.password ? "password" : "text"}
            value={value}
            onChange={(e) => setValue(e.target.value)}
            autoComplete="off"
            spellCheck={false}
          />
        </label>
        {opts.remember && (
          <label className="check">
            <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
            Save in {KEYCHAIN}
          </label>
        )}
        <div className="modal-actions">
          <button type="button" onClick={() => onDone(null)}>
            Cancel
          </button>
          <button type="submit" className="primary" disabled={!value}>
            {opts.confirmLabel ?? "OK"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
