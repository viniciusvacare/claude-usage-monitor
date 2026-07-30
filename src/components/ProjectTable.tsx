import { useMemo, useState } from "react";

import { compact, full, percent, relativeTime } from "../lib/format";
import { TOKEN_KINDS, type ProjectUsage } from "../lib/types";

interface Props {
  projects: ProjectUsage[];
  rangeLabel: string;
}

type SortKey = "total" | "output" | "messages" | "lastActivity";

const COLUMNS: { key: SortKey; label: string; align: string }[] = [
  { key: "messages", label: "Msgs", align: "text-right" },
  { key: "output", label: "Output", align: "text-right" },
  { key: "total", label: "Total", align: "text-right" },
  { key: "lastActivity", label: "Última atividade", align: "text-right" },
];

/** Tabela de consumo por projeto, com a mini-quebra por tipo de token. */
export function ProjectTable({ projects, rangeLabel }: Props) {
  const [sortKey, setSortKey] = useState<SortKey>("total");

  const grandTotal = useMemo(
    () => projects.reduce((sum, project) => sum + project.totals.total, 0),
    [projects],
  );

  const sorted = useMemo(() => {
    const copy = [...projects];
    copy.sort((a, b) => {
      switch (sortKey) {
        case "messages":
          return b.totals.messages - a.totals.messages;
        case "output":
          return b.totals.output - a.totals.output;
        case "lastActivity":
          return b.lastActivity.localeCompare(a.lastActivity);
        default:
          return b.totals.total - a.totals.total;
      }
    });
    return copy;
  }, [projects, sortKey]);

  return (
    <section className="rounded-xl border border-hairline bg-surface p-6">
      <div className="flex flex-wrap items-baseline justify-between gap-4">
        <h2 className="text-sm font-medium text-ink-2">Consumo por projeto</h2>
        <span className="text-xs text-muted">{rangeLabel}</span>
      </div>

      {sorted.length === 0 ? (
        <p className="mt-6 text-sm text-muted">Nenhum projeto com consumo neste intervalo.</p>
      ) : (
        <div className="mt-4 -mx-2 overflow-x-auto">
          <table className="w-full min-w-[640px] border-collapse text-sm">
            <thead>
              <tr className="border-b border-hairline text-xs text-muted">
                <th className="px-2 py-2 text-left font-normal">Projeto</th>
                {COLUMNS.map((column) => (
                  <th key={column.key} className={`px-2 py-2 font-normal ${column.align}`}>
                    <button
                      type="button"
                      onClick={() => setSortKey(column.key)}
                      className={`cursor-pointer transition-colors hover:text-ink ${
                        sortKey === column.key ? "text-ink" : ""
                      }`}
                      aria-label={`Ordenar por ${column.label}`}
                    >
                      {column.label}
                      {sortKey === column.key && " ↓"}
                    </button>
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {sorted.map((project) => (
                <tr
                  key={project.key}
                  className="border-b border-hairline last:border-0 hover:bg-surface-2"
                >
                  <td className="max-w-[280px] px-2 py-3">
                    <div className="truncate font-medium text-ink" title={project.path ?? project.key}>
                      {project.name}
                    </div>
                    <div className="mt-1 flex items-center gap-2">
                      <ShareBar totals={project.totals} />
                      <span className="shrink-0 text-[11px] text-muted tabular">
                        {percent(project.totals.total, grandTotal)}
                      </span>
                    </div>
                    <div className="mt-1 text-[11px] text-muted">
                      {project.sessions} {project.sessions === 1 ? "sessão" : "sessões"}
                    </div>
                  </td>
                  <td className="px-2 py-3 text-right text-ink-2 tabular">
                    {full(project.totals.messages)}
                  </td>
                  <td
                    className="px-2 py-3 text-right text-ink-2 tabular"
                    title={`${full(project.totals.output)} tokens de output`}
                  >
                    {compact(project.totals.output)}
                  </td>
                  <td
                    className="px-2 py-3 text-right font-medium text-ink tabular"
                    title={`${full(project.totals.total)} tokens`}
                  >
                    {compact(project.totals.total)}
                  </td>
                  <td className="px-2 py-3 text-right text-muted">
                    {relativeTime(project.lastActivity)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

/** Barra de 100% com a composição de tokens do projeto. */
function ShareBar({ totals }: { totals: ProjectUsage["totals"] }) {
  if (totals.total <= 0) return null;
  return (
    <span
      className="flex h-1 w-32 gap-px overflow-hidden rounded-full bg-surface-2"
      title={TOKEN_KINDS.map((k) => `${k.label}: ${percent(totals[k.key], totals.total)}`).join(" · ")}
    >
      {TOKEN_KINDS.map((kind) => (
        <span
          key={kind.key}
          style={{
            width: `${(totals[kind.key] / totals.total) * 100}%`,
            background: kind.color,
          }}
        />
      ))}
    </span>
  );
}
