import { useState } from "react";

import { DailyChart } from "./components/DailyChart";
import { ProjectTable } from "./components/ProjectTable";
import { SessionList } from "./components/SessionList";
import { SettingsBar } from "./components/SettingsBar";
import { TokenBreakdown } from "./components/TokenBreakdown";
import { UsageCard } from "./components/UsageCard";
import { useUsageData } from "./hooks/useUsageData";
import { compact, full, relativeTime } from "./lib/format";

const RANGES = [
  { days: 7, label: "7 dias" },
  { days: 14, label: "14 dias" },
  { days: 30, label: "30 dias" },
];

export default function App() {
  const [rangeDays, setRangeDays] = useState(7);
  const { dashboard, info, loading, error, rescanning, rescan, setAutostart } =
    useUsageData(rangeDays);

  const rangeLabel = RANGES.find((r) => r.days === rangeDays)?.label ?? `${rangeDays} dias`;

  return (
    // Largura generosa porque a janela abre maximizada, mas ainda limitada —
    // esticar as tabelas até 2560px deixaria as linhas ilegíveis.
    <div className="mx-auto min-h-full max-w-[1700px] px-6 py-6">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h1 className="text-lg font-semibold text-ink">Claude Usage Monitor</h1>
          <p className="mt-1 text-xs text-muted">
            {dashboard
              ? `${full(dashboard.eventCount)} respostas monitoradas · atualizado ${relativeTime(
                  dashboard.generatedAt,
                )}`
              : "Lendo as sessões do Claude Code…"}
          </p>
        </div>

        <SettingsBar
          info={info}
          rangeDays={rangeDays}
          ranges={RANGES}
          onRangeChange={setRangeDays}
          onRescan={() => void rescan()}
          rescanning={rescanning}
          onAutostartChange={(enabled) => void setAutostart(enabled)}
        />
      </header>

      {error && (
        <p className="mt-6 rounded-lg border border-hairline bg-surface p-4 text-sm text-ink-2">
          Não foi possível ler os dados: {error}
        </p>
      )}

      {info && !info.claudeDirExists && (
        <p className="mt-6 rounded-lg border border-hairline bg-surface p-4 text-sm text-ink-2">
          A pasta de sessões do Claude Code não foi encontrada em{" "}
          <code className="text-ink">{info.claudeDir ?? "—"}</code>. O monitor passa a
          contabilizar automaticamente assim que ela existir.
        </p>
      )}

      {loading && !dashboard ? (
        <div className="mt-24 text-center text-sm text-muted">Carregando…</div>
      ) : dashboard ? (
        <main className="mt-6 space-y-6 pb-8">
          <div className="grid gap-6 lg:grid-cols-[3fr_2fr]">
            <UsageCard
              window={dashboard.window}
              plan={dashboard.plan}
              windowHours={info?.windowHours ?? 5}
            />
            <TokenBreakdown
              title="Janela atual por tipo de token"
              subtitle={dashboard.window.active ? undefined : "sem atividade"}
              totals={dashboard.window.totals}
            />
          </div>

          <DailyChart daily={dashboard.daily} />

          <div className="grid gap-6 lg:grid-cols-[3fr_2fr]">
            <ProjectTable projects={dashboard.projects} rangeLabel={rangeLabel} />
            <TokenBreakdown
              title={`Últimos ${rangeLabel}`}
              subtitle={`${full(dashboard.rangeTotals.messages)} respostas`}
              totals={dashboard.rangeTotals}
            />
          </div>

          <SessionList sessions={dashboard.sessions} />

          <footer className="flex flex-wrap gap-x-6 gap-y-1 border-t border-hairline pt-4 text-[11px] text-muted">
            <span>v{info?.version ?? "—"}</span>
            <span>{info?.trackedFiles ?? 0} arquivos de sessão</span>
            <span>
              {compact(dashboard.allTimeTotals.total)} tokens em {info?.retentionDays ?? 90} dias
              retidos
            </span>
            <span className="truncate" title={info?.claudeDir ?? ""}>
              {info?.claudeDir}
            </span>
          </footer>
        </main>
      ) : null}
    </div>
  );
}
