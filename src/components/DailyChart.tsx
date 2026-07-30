import { useMemo } from "react";
import {
  Bar,
  BarChart,
  CartesianGrid,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";

import { compact, full, longDate, percent, shortDate } from "../lib/format";
import { TOKEN_KINDS, type DayUsage } from "../lib/types";

interface Props {
  daily: DayUsage[];
}

interface Row {
  date: string;
  label: string;
  input: number;
  output: number;
  cacheCreation: number;
  cacheRead: number;
  total: number;
}

/** Barras empilhadas de consumo por dia, quebradas por tipo de token. */
export function DailyChart({ daily }: Props) {
  const rows = useMemo<Row[]>(
    () =>
      daily.map((day) => ({
        date: day.date,
        label: shortDate(day.date),
        input: day.totals.input,
        output: day.totals.output,
        cacheCreation: day.totals.cacheCreation,
        cacheRead: day.totals.cacheRead,
        total: day.totals.total,
      })),
    [daily],
  );

  const hasData = rows.some((row) => row.total > 0);
  // Com 30 dias os rótulos colidem; mostra ~10 marcações independente do range.
  const tickInterval = Math.max(0, Math.ceil(rows.length / 10) - 1);
  const busiest = rows.reduce((max, row) => Math.max(max, row.total), 0);

  return (
    <section className="rounded-xl border border-hairline bg-surface p-6">
      <div className="flex flex-wrap items-baseline justify-between gap-x-6 gap-y-2">
        <h2 className="text-sm font-medium text-ink-2">Consumo por dia</h2>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
          {TOKEN_KINDS.map((kind) => (
            <span key={kind.key} className="flex items-center gap-1.5 text-xs text-ink-2">
              <span
                aria-hidden
                className="size-2.5 rounded-[3px]"
                style={{ background: kind.color }}
              />
              {kind.label}
            </span>
          ))}
        </div>
      </div>

      <div className="mt-6 h-72">
        {hasData ? (
          <ResponsiveContainer width="100%" height="100%">
            <BarChart data={rows} margin={{ top: 4, right: 4, bottom: 0, left: 4 }}>
              <CartesianGrid
                vertical={false}
                stroke="var(--grid)"
                strokeDasharray="2 4"
              />
              <XAxis
                dataKey="label"
                interval={tickInterval}
                tickLine={false}
                axisLine={{ stroke: "var(--axis)" }}
                tick={{ fill: "var(--text-muted)", fontSize: 11 }}
                dy={4}
              />
              <YAxis
                width={48}
                tickLine={false}
                axisLine={false}
                tick={{ fill: "var(--text-muted)", fontSize: 11 }}
                tickFormatter={(value: number) => compact(value)}
              />
              <Tooltip
                cursor={{ fill: "var(--surface-2)" }}
                content={<DayTooltip />}
                wrapperStyle={{ outline: "none" }}
              />
              {TOKEN_KINDS.map((kind, index) => (
                <Bar
                  key={kind.key}
                  dataKey={kind.key}
                  stackId="tokens"
                  name={kind.label}
                  fill={kind.color}
                  // Fio da cor da superfície separa os segmentos empilhados.
                  stroke="var(--surface-1)"
                  strokeWidth={1}
                  // Só o topo da pilha recebe o arredondamento.
                  radius={index === TOKEN_KINDS.length - 1 ? [4, 4, 0, 0] : undefined}
                  isAnimationActive={false}
                />
              ))}
            </BarChart>
          </ResponsiveContainer>
        ) : (
          <div className="flex h-full items-center justify-center text-sm text-muted">
            Nenhum consumo registrado neste intervalo
          </div>
        )}
      </div>

      {hasData && (
        <p className="mt-4 text-xs text-muted">
          Pico de {compact(busiest)} tokens em um único dia
        </p>
      )}
    </section>
  );
}

interface TooltipPayload {
  payload?: Row;
}

function DayTooltip({
  active,
  payload,
}: {
  active?: boolean;
  payload?: TooltipPayload[];
}) {
  const row = payload?.[0]?.payload;
  if (!active || !row) return null;

  return (
    <div className="rounded-lg border border-hairline bg-surface px-3 py-2 shadow-lg">
      <div className="text-xs font-medium text-ink">{longDate(row.date)}</div>
      <div className="mt-2 space-y-1">
        {TOKEN_KINDS.map((kind) => (
          <div key={kind.key} className="flex items-center gap-3 text-xs">
            <span
              aria-hidden
              className="size-2 rounded-[2px]"
              style={{ background: kind.color }}
            />
            <span className="flex-1 text-ink-2">{kind.label}</span>
            <span className="text-ink tabular">{full(row[kind.key])}</span>
            <span className="w-10 text-right text-muted tabular">
              {percent(row[kind.key], row.total)}
            </span>
          </div>
        ))}
      </div>
      <div className="mt-2 flex justify-between gap-6 border-t border-hairline pt-2 text-xs">
        <span className="text-ink-2">Total</span>
        <span className="font-medium text-ink tabular">{full(row.total)}</span>
      </div>
    </div>
  );
}
