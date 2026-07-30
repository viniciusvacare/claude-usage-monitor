import { compact, full, percent } from "../lib/format";
import { TOKEN_KINDS, type TokenTotals } from "../lib/types";

interface Props {
  title: string;
  subtitle?: string;
  totals: TokenTotals;
}

/**
 * Quebra do consumo por tipo de token.
 *
 * Cache read costuma dominar o total bruto sendo a fração mais barata da
 * conta, então cada linha traz o número e a participação — a cor sozinha
 * nunca carrega a informação.
 */
export function TokenBreakdown({ title, subtitle, totals }: Props) {
  return (
    <section className="rounded-xl border border-hairline bg-surface p-6">
      <div className="flex items-baseline justify-between gap-4">
        <h2 className="text-sm font-medium text-ink-2">{title}</h2>
        {subtitle && <span className="text-xs text-muted">{subtitle}</span>}
      </div>

      <div className="mt-5 space-y-4">
        {TOKEN_KINDS.map((kind) => {
          const value = totals[kind.key];
          const share = totals.total > 0 ? value / totals.total : 0;
          return (
            <div key={kind.key}>
              <div className="flex items-baseline justify-between gap-3">
                <span className="flex min-w-0 items-center gap-2">
                  <span
                    aria-hidden
                    className="size-2.5 shrink-0 rounded-[3px]"
                    style={{ background: kind.color }}
                  />
                  <span className="truncate text-sm text-ink" title={kind.hint}>
                    {kind.label}
                  </span>
                </span>
                <span className="shrink-0 text-sm text-ink tabular" title={`${full(value)} tokens`}>
                  {compact(value)}
                  <span className="ml-2 text-xs text-muted">
                    {percent(value, totals.total)}
                  </span>
                </span>
              </div>
              <div className="mt-1.5 h-1 w-full overflow-hidden rounded-full bg-surface-2">
                <div
                  className="h-full rounded-full"
                  style={{ width: `${share * 100}%`, background: kind.color }}
                />
              </div>
            </div>
          );
        })}
      </div>

      <div className="mt-5 flex items-baseline justify-between border-t border-hairline pt-4">
        <span className="text-sm text-ink-2">Total</span>
        <span className="text-sm font-medium text-ink tabular" title={`${full(totals.total)} tokens`}>
          {compact(totals.total)}
        </span>
      </div>
    </section>
  );
}
