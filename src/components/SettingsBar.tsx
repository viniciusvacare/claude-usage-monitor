import type { AppInfo } from "../lib/types";

interface Props {
  info: AppInfo | null;
  rangeDays: number;
  ranges: { days: number; label: string }[];
  onRangeChange: (days: number) => void;
  onRescan: () => void;
  rescanning: boolean;
  onAutostartChange: (enabled: boolean) => void;
}

/** Faixa de controles: intervalo do gráfico, autostart e reprocessamento. */
export function SettingsBar({
  info,
  rangeDays,
  ranges,
  onRangeChange,
  onRescan,
  rescanning,
  onAutostartChange,
}: Props) {
  return (
    <div className="flex flex-wrap items-center gap-3">
      <div
        className="flex rounded-lg border border-hairline p-0.5"
        role="group"
        aria-label="Intervalo do histórico"
      >
        {ranges.map((range) => (
          <button
            key={range.days}
            type="button"
            onClick={() => onRangeChange(range.days)}
            aria-pressed={rangeDays === range.days}
            className={`cursor-pointer rounded-md px-3 py-1.5 text-xs transition-colors ${
              rangeDays === range.days
                ? "bg-surface-2 text-ink"
                : "text-muted hover:text-ink-2"
            }`}
          >
            {range.label}
          </button>
        ))}
      </div>

      <label className="flex cursor-pointer items-center gap-2 rounded-lg border border-hairline px-3 py-1.5 text-xs text-ink-2">
        <input
          type="checkbox"
          checked={info?.autostartEnabled ?? false}
          onChange={(event) => onAutostartChange(event.target.checked)}
          disabled={!info}
          className="size-3.5 cursor-pointer accent-[var(--accent)]"
        />
        Iniciar com o Windows
      </label>

      <button
        type="button"
        onClick={onRescan}
        disabled={rescanning}
        title="Descarta o estado local e relê todos os arquivos de sessão"
        className="cursor-pointer rounded-lg border border-hairline px-3 py-1.5 text-xs text-ink-2 transition-colors hover:text-ink disabled:cursor-wait disabled:text-muted"
      >
        {rescanning ? "Reprocessando…" : "Reprocessar tudo"}
      </button>
    </div>
  );
}
