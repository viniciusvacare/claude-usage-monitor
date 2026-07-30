/** Espelho dos tipos serializados pelo backend Rust (`aggregator.rs`). */

export interface TokenTotals {
  input: number;
  output: number;
  cacheCreation: number;
  cacheRead: number;
  total: number;
  messages: number;
}

export interface WindowStats {
  active: boolean;
  startedAt: string | null;
  resetsAt: string | null;
  secondsUntilReset: number;
  totals: TokenTotals;
  projects: string[];
}

export interface DayUsage {
  date: string;
  totals: TokenTotals;
}

export interface ProjectUsage {
  key: string;
  name: string;
  path: string | null;
  sessions: number;
  lastActivity: string;
  totals: TokenTotals;
}

export interface SessionUsage {
  sessionId: string;
  projectKey: string;
  projectName: string;
  startedAt: string;
  lastActivity: string;
  totals: TokenTotals;
}

/**
 * Consumo real do plano, lido do histórico que o app desktop do Claude mantém
 * em `%APPDATA%\Claude\plan-usage-history.json`. Cobre a conta inteira (chat,
 * Cowork e Code), ao contrário da contagem de tokens deste app.
 */
export interface PlanUsage {
  fiveHourPercent: number;
  sevenDayPercent: number;
  extraPercent: number | null;
  sampledAt: string;
  /** Amostra velha demais — o app desktop provavelmente está fechado. */
  stale: boolean;
  lastResetAt: string | null;
}

export interface Dashboard {
  window: WindowStats;
  plan: PlanUsage | null;
  daily: DayUsage[];
  projects: ProjectUsage[];
  sessions: SessionUsage[];
  rangeTotals: TokenTotals;
  allTimeTotals: TokenTotals;
  rangeDays: number;
  eventCount: number;
  generatedAt: string;
}

export interface AppInfo {
  version: string;
  claudeDir: string | null;
  claudeDirExists: boolean;
  stateDir: string;
  trackedFiles: number;
  autostartEnabled: boolean;
  retentionDays: number;
  windowHours: number;
}

/** Os quatro tipos de token, na ordem em que ocupam os slots da paleta. */
export const TOKEN_KINDS = [
  {
    key: "input" as const,
    label: "Input",
    color: "var(--series-1)",
    hint: "Prompt enviado — preço cheio",
  },
  {
    key: "output" as const,
    label: "Output",
    color: "var(--series-2)",
    hint: "Resposta gerada — o token mais caro",
  },
  {
    key: "cacheCreation" as const,
    label: "Cache write",
    color: "var(--series-3)",
    hint: "Gravação do cache — ~25% acima do input",
  },
  {
    key: "cacheRead" as const,
    label: "Cache read",
    color: "var(--series-4)",
    hint: "Leitura do cache — ~10% do preço do input",
  },
];

export type TokenKind = (typeof TOKEN_KINDS)[number]["key"];
