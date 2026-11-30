import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { formatDate, formatSize, parentPath, type Entry, type Listing } from "./api";

type SortKey = "name" | "size" | "modified";

type Props = {
  title: ReactNode;
  listing: Listing | null;
  loading: boolean;
  error: string;
  placeholder?: ReactNode;
  selected: Set<string>;
  onSelect: (s: Set<string>) => void;
  onNavigate: (path: string) => void;
  onRefresh: () => void;
  actions?: ReactNode;
  /** Shown highlighted while files are dragged in from Finder. */
  dropHint?: string | null;
  paneRef?: React.Ref<HTMLElement>;
};

export function FilePane(p: Props) {
  const [showHidden, setShowHidden] = useState(false);
  const [sort, setSort] = useState<{ key: SortKey; asc: boolean }>({ key: "name", asc: true });
  const [pathInput, setPathInput] = useState("");
  const anchor = useRef<number | null>(null);

  useEffect(() => setPathInput(p.listing?.path ?? ""), [p.listing?.path]);

  const entries = useMemo(() => {
    const list = (p.listing?.entries ?? []).filter((e) => showHidden || !e.name.startsWith("."));
    const dir = sort.asc ? 1 : -1;
    return [...list].sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
      let c = 0;
      if (sort.key === "size") c = a.size - b.size;
      else if (sort.key === "modified") c = (a.modified ?? 0) - (b.modified ?? 0);
      if (c === 0) c = a.name.localeCompare(b.name, undefined, { sensitivity: "base", numeric: true });
      return c * dir;
    });
  }, [p.listing, showHidden, sort]);

  function click(e: React.MouseEvent, i: number, entry: Entry) {
    const next = new Set(e.metaKey || e.ctrlKey ? p.selected : []);
    if (e.shiftKey && anchor.current !== null) {
      const [a, b] = [anchor.current, i].sort((x, y) => x - y);
      for (let k = a; k <= b; k++) next.add(entries[k].path);
    } else if ((e.metaKey || e.ctrlKey) && p.selected.has(entry.path)) {
      next.delete(entry.path);
      anchor.current = i;
    } else {
      next.add(entry.path);
      anchor.current = i;
    }
    p.onSelect(next);
  }

  function header(key: SortKey, label: string) {
    const on = sort.key === key;
    return (
      <th className={`col-${key} ${on ? "sorted" : ""}`} onClick={() => setSort({ key, asc: on ? !sort.asc : true })}>
        {label}
        {on && <span className="arrow">{sort.asc ? "▲" : "▼"}</span>}
      </th>
    );
  }

  const parent = p.listing ? parentPath(p.listing.path) : null;

  return (
    <section className={`pane ${p.dropHint ? "drop-target" : ""}`} ref={p.paneRef}>
      <header className="pane-head">
        <div className="pane-title">{p.title}</div>
        <div className="pane-actions">{p.actions}</div>
      </header>
      {p.listing || p.loading || p.error ? (
        <>
          <div className="pathbar">
            <button title="Up one folder" disabled={!parent} onClick={() => parent && p.onNavigate(parent)}>
              ↑
            </button>
            <form
              className="grow"
              onSubmit={(e) => {
                e.preventDefault();
                if (pathInput.trim()) p.onNavigate(pathInput.trim());
              }}
            >
              <input value={pathInput} onChange={(e) => setPathInput(e.target.value)} spellCheck={false} />
            </form>
            <button title="Refresh" onClick={p.onRefresh}>
              ⟳
            </button>
            <button title="Show hidden files" className={showHidden ? "on" : ""} onClick={() => setShowHidden(!showHidden)}>
              .*
            </button>
          </div>
          {p.error && <div className="pane-error">{p.error}</div>}
          <div
            className="table-wrap"
            tabIndex={0}
            onMouseDown={(e) => e.target === e.currentTarget && p.onSelect(new Set())}
            onKeyDown={(e) => {
              if (e.key === "a" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                p.onSelect(new Set(entries.map((x) => x.path)));
              } else if (e.key === "Backspace" && e.metaKey && parent) {
                p.onNavigate(parent);
              } else if (e.key === "Enter" && p.selected.size === 1) {
                const one = entries.find((x) => p.selected.has(x.path));
                if (one?.isDir) p.onNavigate(one.path);
              }
            }}
          >
            <table>
              <thead>
                <tr>
                  {header("name", "Name")}
                  {header("size", "Size")}
                  {header("modified", "Modified")}
                </tr>
              </thead>
              <tbody>
                {entries.map((e, i) => (
                  <tr
                    key={e.path}
                    className={p.selected.has(e.path) ? "sel" : ""}
                    onMouseDown={(ev) => click(ev, i, e)}
                    onDoubleClick={() => e.isDir && p.onNavigate(e.path)}
                  >
                    <td className="col-name">
                      <span className="icon">{e.isDir ? "📁" : "📄"}</span>
                      <span className="name">{e.name}</span>
                      {e.isSymlink && <span className="link" title="Symbolic link">↪</span>}
                    </td>
                    <td className="col-size">{e.isDir ? "—" : formatSize(e.size)}</td>
                    <td className="col-modified">{formatDate(e.modified)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            {p.loading && <div className="pane-loading">Loading…</div>}
            {!p.loading && p.listing && entries.length === 0 && <div className="pane-empty">Empty folder</div>}
          </div>
          <footer className="pane-foot">
            {p.selected.size ? `${p.selected.size} selected · ` : ""}
            {entries.length} items
          </footer>
        </>
      ) : (
        <div className="pane-placeholder">{p.placeholder}</div>
      )}
      {p.dropHint && <div className="drop-overlay">{p.dropHint}</div>}
    </section>
  );
}
