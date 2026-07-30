import { useCountdown } from "../hooks/useUsageData";
import { clockTime, compact, countdown, full, relativeTime } from "../lib/format";
import type { PlanUsage, WindowStats } from "../lib/types";

interface Props {
  window: WindowStats;
  plan: PlanUsage | null;
  windowHours: number;
}

/**
 * Cartão da janela rolante de 5h.
 *
 * Quando o app desktop do Claude está publicando o consumo do plano, o
 * percentual real lidera — é a única medida de cota que existe. A contagem de
 * tokens fica como detalhe: ela só enxerga o Claude Code e não tem teto
 * conhecido para virar percentual.
 */
export function UsageCard({ window: win, plan, windowHours }: Props) {
  const remaining = useCountdown(win.secondsUntilReset, win.active);
  const windowSeconds = windowHours * 3600;
  const elapsed = win.active ? Math.min(1, (windowSeconds - remaining) / windowSeconds) : 0;
  const live = plan && !plan.stale ? plan : null;

  return (
    <section className="rounded-xl border border-hairline bg-surface p-6">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h2 className="text-sm font-medium text-ink-2">
            Janela atual de {windowHours}h
          </h2>
          <p className="mt-1 text-xs text-muted">
            {win.active
              ? `Aberta às ${clockTime(win.startedAt)} · reseta às ${clockTime(win.resetsAt)}`
              : "Nenhuma sessão ativa nas últimas horas"}
          </p>
        </div>

        <div
          className="flex items-center gap-2 rounded-full border border-hairline px-3 py-1 text-xs"
          title={win.active ? "Janela de consumo aberta" : "Janela expirada"}
        >
          <span
            aria-hidden
            className="size-2 rounded-full"
            style={{ background: win.active ? "var(--good)" : "var(--text-muted)" }}
          />
          <span className="text-ink-2">{win.active ? "Ativa" : "Ociosa"}</span>
        </div>
      </div>

      <div className="mt-6 flex flex-wrap items-end gap-x-10 gap-y-4">
        {live ? (
          <div>
            <div className="text-5xl leading-none font-semibold text-ink tabular">
              {live.fiveHourPercent}%
            </div>
            <div className="mt-2 text-xs text-muted">da sessão consumido</div>
          </div>
        ) : (
          <div>
            <div
              className="text-5xl leading-none font-semibold text-ink"
              title={`${full(win.totals.total)} tokens`}
            >
              {compact(win.totals.total)}
            </div>
            <div className="mt-2 text-xs text-muted">
              tokens em {full(win.totals.messages)}{" "}
              {win.totals.messages === 1 ? "resposta" : "respostas"}
            </div>
          </div>
        )}

        <div>
          <div className="text-2xl leading-none font-medium text-ink tabular">
            {win.active ? countdown(remaining) : "—"}
          </div>
          <div className="mt-2 text-xs text-muted">até o reset</div>
        </div>

        {live && (
          <div>
            <div
              className="text-2xl leading-none font-medium text-ink"
              title={`${full(win.totals.total)} tokens`}
            >
              {compact(win.totals.total)}
            </div>
            <div className="mt-2 text-xs text-muted">tokens no Claude Code</div>
          </div>
        )}

        {win.projects.length > 0 && (
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm text-ink-2" title={win.projects.join(", ")}>
              {win.projects.slice(0, 3).join(" · ")}
              {win.projects.length > 3 && ` +${win.projects.length - 3}`}
            </div>
            <div className="mt-2 text-xs text-muted">
              {win.projects.length === 1 ? "projeto nesta janela" : "projetos nesta janela"}
            </div>
          </div>
        )}
      </div>

      {live ? (
        <div className="mt-6 space-y-4">
          <QuotaBar label="Sessão (5h)" percent={live.fiveHourPercent} />
          <QuotaBar label="Semana" percent={live.sevenDayPercent} />
          {live.extraPercent !== null && live.extraPercent > 0 && (
            <QuotaBar label="Uso extra" percent={live.extraPercent} />
          )}
          <p className="text-[11px] text-muted">
            Consumo real do plano (conta inteira), medido {relativeTime(live.sampledAt)} pelo
            app do Claude
          </p>
        </div>
      ) : (
        <div className="mt-6">
          <div
            className="h-1.5 w-full overflow-hidden rounded-full bg-surface-2"
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.round(elapsed * 100)}
            aria-label="Tempo decorrido da janela"
          >
            <div
              className="h-full rounded-full transition-[width] duration-500"
              style={{ width: `${elapsed * 100}%`, background: "var(--accent)" }}
            />
          </div>
          <div className="mt-2 flex justify-between text-[11px] text-muted tabular">
            <span>{clockTime(win.startedAt)}</span>
            <span>{clockTime(win.resetsAt)}</span>
          </div>
          {plan?.stale && (
            <p className="mt-3 text-[11px] text-muted">
              O consumo real do plano some quando o app do Claude está fechado — a última
              amostra é de {relativeTime(plan.sampledAt)}.
            </p>
          )}
        </div>
      )}
    </section>
  );
}

/** Cor de alerta conforme a cota se esgota. O número acompanha sempre. */
function quotaColor(percent: number): string {
  if (percent >= 90) return "#d03b3b";
  if (percent >= 75) return "#ec835a";
  if (percent >= 50) return "#fab219";
  return "var(--accent)";
}

function QuotaBar({ label, percent }: { label: string; percent: number }) {
  const clamped = Math.max(0, Math.min(100, percent));
  return (
    <div>
      <div className="flex items-baseline justify-between text-xs">
        <span className="text-ink-2">{label}</span>
        <span className="text-ink tabular">{percent}%</span>
      </div>
      <div
        className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-surface-2"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={clamped}
        aria-label={label}
      >
        <div
          className="h-full rounded-full transition-[width] duration-500"
          style={{ width: `${clamped}%`, background: quotaColor(clamped) }}
        />
      </div>
    </div>
  );
}
