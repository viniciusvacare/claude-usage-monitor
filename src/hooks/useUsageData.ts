import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import type { AppInfo, Dashboard } from "../lib/types";

interface UsageData {
  dashboard: Dashboard | null;
  info: AppInfo | null;
  loading: boolean;
  error: string | null;
  /** `true` enquanto o reprocessamento completo está em andamento. */
  rescanning: boolean;
  refresh: () => Promise<void>;
  rescan: () => Promise<void>;
  setAutostart: (enabled: boolean) => Promise<void>;
}

/**
 * Fonte única dos dados do dashboard.
 *
 * O backend emite `usage-updated` quando o watcher encontra tokens novos —
 * não há polling do lado do frontend.
 */
export function useUsageData(rangeDays: number): UsageData {
  const [dashboard, setDashboard] = useState<Dashboard | null>(null);
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [loading, setLoading] = useState(true);
  const [rescanning, setRescanning] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // O listener de eventos é registrado uma vez, mas precisa buscar sempre com
  // o intervalo mais recente — daí a ref.
  const rangeRef = useRef(rangeDays);
  rangeRef.current = rangeDays;

  const refresh = useCallback(async () => {
    try {
      const [next, appInfo] = await Promise.all([
        invoke<Dashboard>("get_dashboard", { rangeDays: rangeRef.current }),
        invoke<AppInfo>("get_app_info"),
      ]);
      setDashboard(next);
      setInfo(appInfo);
      setError(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh, rangeDays]);

  useEffect(() => {
    const unlisten = listen("usage-updated", () => {
      void refresh();
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [refresh]);

  const rescan = useCallback(async () => {
    setRescanning(true);
    try {
      await invoke<number>("rescan");
      await refresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setRescanning(false);
    }
  }, [refresh]);

  const setAutostart = useCallback(async (enabled: boolean) => {
    try {
      const applied = await invoke<boolean>("set_autostart", { enabled });
      setInfo((prev) => (prev ? { ...prev, autostartEnabled: applied } : prev));
      setError(null);
    } catch (err) {
      setError(String(err));
    }
  }, []);

  return { dashboard, info, loading, error, rescanning, refresh, rescan, setAutostart };
}

/**
 * Contagem regressiva até o reset da janela.
 *
 * O backend entrega os segundos restantes no momento da consulta; o tique de
 * 1s é local para o número não ficar congelado entre atualizações.
 */
export function useCountdown(secondsFromBackend: number, active: boolean): number {
  const [seconds, setSeconds] = useState(secondsFromBackend);

  useEffect(() => {
    setSeconds(secondsFromBackend);
  }, [secondsFromBackend]);

  useEffect(() => {
    if (!active) return;
    const id = window.setInterval(() => {
      setSeconds((prev) => Math.max(0, prev - 1));
    }, 1000);
    return () => window.clearInterval(id);
  }, [active]);

  return seconds;
}
