import { compact, full, relativeTime } from "../lib/format";
import { TOKEN_KINDS, type SessionUsage } from "../lib/types";

interface Props {
  sessions: SessionUsage[];
}

const VISIBLE = 8;

/** Sessões mais recentes — a granularidade mais fina da agregação. */
export function SessionList({ sessions }: Props) {
  if (sessions.length === 0) return null;

  return (
    <section className="rounded-xl border border-hairline bg-surface p-6">
      <div className="flex items-baseline justify-between gap-4">
        <h2 className="text-sm font-medium text-ink-2">Sessões recentes</h2>
        <span className="text-xs text-muted">
          {sessions.length > VISIBLE ? `${VISIBLE} de ${sessions.length}` : sessions.length}
        </span>
      </div>

      <ul className="mt-4 divide-y divide-hairline">
        {sessions.slice(0, VISIBLE).map((session) => (
          <li key={session.sessionId} className="flex items-center gap-4 py-2.5">
            <div className="min-w-0 flex-1">
              <div className="truncate text-sm text-ink">{session.projectName}</div>
              <div className="mt-0.5 truncate font-mono text-[11px] text-muted">
                {session.sessionId.slice(0, 8)}
              </div>
            </div>

            <div className="hidden shrink-0 items-center gap-3 sm:flex">
              {TOKEN_KINDS.map((kind) => (
                <span
                  key={kind.key}
                  className="flex items-center gap-1.5 text-[11px] text-ink-2 tabular"
                  title={`${kind.label}: ${full(session.totals[kind.key])} tokens`}
                >
                  <span
                    aria-hidden
                    className="size-2 rounded-[2px]"
                    style={{ background: kind.color }}
                  />
                  {compact(session.totals[kind.key])}
                </span>
              ))}
            </div>

            <div className="w-20 shrink-0 text-right text-sm font-medium text-ink tabular">
              {compact(session.totals.total)}
            </div>
            <div className="w-24 shrink-0 text-right text-[11px] text-muted">
              {relativeTime(session.lastActivity)}
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}
