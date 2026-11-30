import { api, formatSize, type TransferEvent } from "./api";

export type TransferRow = TransferEvent & { startedAt: number; remoteName: string };

export function Transfers({ rows, onClear }: { rows: TransferRow[]; onClear: () => void }) {
  if (!rows.length) return null;
  const finished = rows.some((r) => r.state !== "running" && r.state !== "preparing");
  return (
    <section className="transfers">
      <header>
        <span>Transfers</span>
        {finished && (
          <button className="link-btn" onClick={onClear}>
            Clear finished
          </button>
        )}
      </header>
      <ul>
        {[...rows].reverse().map((r) => {
          const pct = r.total ? Math.min(100, (r.transferred / r.total) * 100) : r.state === "done" ? 100 : 0;
          const secs = (Date.now() - r.startedAt) / 1000;
          const speed = secs > 0.5 && r.state === "running" ? `${formatSize(r.transferred / secs)}/s` : "";
          const active = r.state === "running" || r.state === "preparing";
          return (
            <li key={r.id} className={`t-${r.state}`}>
              <span className="t-dir" title={r.direction}>
                {r.direction === "upload" ? "↑" : "↓"}
              </span>
              <div className="t-main">
                <div className="t-line">
                  <strong>{r.label}</strong>
                  <span className="muted">
                    {r.direction === "upload" ? `→ ${r.remoteName}:${r.destDir}` : `→ ${r.destDir}`}
                  </span>
                </div>
                <div className="bar">
                  <div style={{ width: `${pct}%` }} />
                </div>
                <div className="t-line small muted">
                  {r.state === "preparing" && "Preparing…"}
                  {r.state === "running" &&
                    `${formatSize(r.transferred)} of ${formatSize(r.total)} · ${r.filesDone}/${r.filesTotal} files ${speed && "· " + speed}`}
                  {r.state === "done" && `Done · ${r.filesTotal} files · ${formatSize(r.total)}`}
                  {r.state === "cancelled" && "Cancelled"}
                  {r.state === "error" && <span className="err">{r.error}</span>}
                </div>
              </div>
              {active && (
                <button className="t-cancel" title="Cancel" onClick={() => api.transferCancel(r.id)}>
                  ✕
                </button>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
