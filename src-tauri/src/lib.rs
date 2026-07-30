//! claude-usage-monitor — monitor de consumo de tokens do Claude Code.
//!
//! O app vive na bandeja do sistema. A janela do dashboard é só uma view do
//! estado mantido pelo [`watcher::Tracker`].

mod aggregator;
mod parser;
mod plan_usage;
mod store;
mod watcher;

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::image::Image;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

use aggregator::{Dashboard, WindowStats};
use plan_usage::PlanUsage;
use watcher::Tracker;

/// Id do ícone na bandeja, usado para recuperá-lo e atualizar o tooltip.
const TRAY_ID: &str = "claude-usage-tray";

/// Evento emitido para o frontend quando dados novos chegam.
const USAGE_UPDATED: &str = "usage-updated";

/// De quanto em quanto tempo o tooltip é redesenhado (a contagem regressiva
/// muda mesmo sem atividade nova).
const TOOLTIP_TICK: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Comandos expostos ao frontend
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    version: String,
    claude_dir: Option<String>,
    claude_dir_exists: bool,
    state_dir: String,
    tracked_files: usize,
    autostart_enabled: bool,
    retention_days: i64,
    window_hours: i64,
}

#[tauri::command]
fn get_dashboard(tracker: State<'_, Arc<Tracker>>, range_days: i64) -> Dashboard {
    tracker.dashboard(range_days)
}

#[tauri::command]
fn get_window(tracker: State<'_, Arc<Tracker>>) -> WindowStats {
    tracker.window()
}

/// Reprocessa todos os JSONL do zero. Útil se o estado local dessincronizar.
#[tauri::command]
fn rescan(app: AppHandle, tracker: State<'_, Arc<Tracker>>) -> usize {
    let added = tracker.full_rescan();
    refresh_tray_tooltip(&app, &tracker);
    let _ = app.emit(USAGE_UPDATED, added);
    added
}

#[tauri::command]
fn get_app_info(app: AppHandle, tracker: State<'_, Arc<Tracker>>) -> AppInfo {
    let claude_dir = tracker.root().map(|p| p.display().to_string());
    AppInfo {
        version: app.package_info().version.to_string(),
        claude_dir_exists: tracker.root().is_some_and(|p| p.is_dir()),
        claude_dir,
        state_dir: tracker.state_dir().display().to_string(),
        tracked_files: tracker.tracked_files(),
        autostart_enabled: app.autolaunch().is_enabled().unwrap_or(false),
        retention_days: aggregator::RETENTION_DAYS,
        window_hours: aggregator::WINDOW_HOURS,
    }
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let manager = app.autolaunch();
    if enabled {
        manager.enable().map_err(|e| e.to_string())?;
    } else {
        manager.disable().map_err(|e| e.to_string())?;
    }
    manager.is_enabled().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Bandeja do sistema
// ---------------------------------------------------------------------------

/// Abrevia contagens grandes: `1.234.567` -> `1.2M`.
fn format_compact(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1_000.0),
        1_000_000..=999_999_999 => format!("{:.1}M", n as f64 / 1_000_000.0),
        _ => format!("{:.1}B", n as f64 / 1_000_000_000.0),
    }
}

fn format_countdown(seconds: i64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h{minutes:02}min")
    } else {
        format!("{minutes}min")
    }
}

fn tooltip_text(window: &WindowStats, plan: Option<&PlanUsage>) -> String {
    // O percentual do plano é o consumo real e cobre a conta inteira, então
    // lidera o tooltip quando está disponível e fresco.
    let headline = match plan {
        Some(p) if !p.stale => format!(
            "Claude — {}% da sessão · {}% da semana",
            p.five_hour_percent, p.seven_day_percent
        ),
        _ => format!("Claude Code — janela de {}h", aggregator::WINDOW_HOURS),
    };

    if !window.active {
        return format!("{headline}\nNenhuma janela ativa no Claude Code");
    }

    format!(
        "{headline}\n{} tokens em {} msgs (Claude Code)\nReset em {}",
        format_compact(window.totals.total),
        window.totals.messages,
        format_countdown(window.seconds_until_reset),
    )
}

fn refresh_tray_tooltip(app: &AppHandle, tracker: &Tracker) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let text = tooltip_text(&tracker.window(), tracker.plan_usage().as_ref());
        let _ = tray.set_tooltip(Some(text));
    }
}

fn show_dashboard(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Abre o dashboard maximizado.
///
/// Usado só na inicialização: depois disso, se o usuário restaurar a janela e
/// fechar para a bandeja, reabrir pela bandeja respeita o tamanho que ele
/// escolheu.
fn show_dashboard_maximized(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.maximize();
    }
    show_dashboard(app);
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Abrir dashboard", true, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "Reprocessar tudo", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Sair", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &refresh, &separator, &quit])?;

    // O ícone do app é a marca segmentada — a 16px na bandeja os quatro
    // segmentos empastam, então aqui vai a variante mono. O Windows não tem
    // ícone template como o macOS, e o azul de meio-tom lê sobre a barra de
    // tarefas clara e a escura.
    let icon = Image::from_bytes(include_bytes!("../icons/tray.png"))?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("Claude Code — carregando…")
        .menu(&menu)
        // No Windows o clique esquerdo abre o dashboard; o menu fica no direito.
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_dashboard(app),
            "refresh" => {
                let app = app.clone();
                // Reprocessar pode levar alguns segundos em históricos grandes:
                // sai da thread da UI para não travar o menu.
                std::thread::spawn(move || {
                    let tracker = app.state::<Arc<Tracker>>().inner().clone();
                    let added = tracker.full_rescan();
                    refresh_tray_tooltip(&app, &tracker);
                    let _ = app.emit(USAGE_UPDATED, added);
                });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_dashboard(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Bootstrap
// ---------------------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Precisa vir primeiro: a segunda execução encerra aqui, antes de
        // qualquer outro plugin subir.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // Em vez de outro ícone na bandeja, traz a janela para frente.
            show_dashboard(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            // Iniciado pelo Windows, o app sobe direto para a bandeja.
            Some(vec!["--tray"]),
        ))
        .invoke_handler(tauri::generate_handler![
            get_dashboard,
            get_window,
            get_app_info,
            get_autostart,
            set_autostart,
            rescan,
        ])
        .setup(|app| {
            let handle = app.handle().clone();

            let state_dir = handle
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("claude-usage-monitor"));
            let tracker = Arc::new(Tracker::new(state_dir, parser::claude_projects_dir()));
            app.manage(tracker.clone());

            build_tray(&handle)?;

            // O primeiro scan pode percorrer dezenas de MB de histórico: roda
            // fora da thread principal para a bandeja aparecer na hora.
            {
                let handle = handle.clone();
                let tracker = tracker.clone();
                std::thread::spawn(move || {
                    let added = tracker.bootstrap();
                    refresh_tray_tooltip(&handle, &tracker);
                    let _ = handle.emit(USAGE_UPDATED, added);

                    let on_change = {
                        let handle = handle.clone();
                        let tracker = tracker.clone();
                        move |added: usize| {
                            refresh_tray_tooltip(&handle, &tracker);
                            let _ = handle.emit(USAGE_UPDATED, added);
                        }
                    };
                    watcher::spawn(tracker, on_change);
                });
            }

            // Ticker leve só para a contagem regressiva do tooltip.
            {
                let handle = handle.clone();
                let tracker = tracker.clone();
                std::thread::spawn(move || loop {
                    std::thread::sleep(TOOLTIP_TICK);
                    refresh_tray_tooltip(&handle, &tracker);
                });
            }

            // `--tray` (autostart) mantém a janela escondida no boot.
            let start_hidden = std::env::args().any(|a| a == "--tray");
            if !start_hidden {
                show_dashboard_maximized(&handle);
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            // Fechar a janela esconde o app; sair mesmo só pelo menu da bandeja.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("erro ao iniciar o claude-usage-monitor");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_formatting() {
        assert_eq!(format_compact(0), "0");
        assert_eq!(format_compact(999), "999");
        assert_eq!(format_compact(1_500), "1.5k");
        assert_eq!(format_compact(1_234_567), "1.2M");
        assert_eq!(format_compact(2_500_000_000), "2.5B");
    }

    #[test]
    fn countdown_formatting() {
        assert_eq!(format_countdown(0), "0min");
        assert_eq!(format_countdown(59), "0min");
        assert_eq!(format_countdown(90 * 60), "1h30min");
        assert_eq!(format_countdown(5 * 3600), "5h00min");
    }

    fn active_window() -> WindowStats {
        WindowStats {
            active: true,
            seconds_until_reset: 3 * 3600 + 12 * 60,
            totals: aggregator::TokenTotals {
                total: 1_234_567,
                messages: 42,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn plan(five_hour: u16, stale: bool) -> PlanUsage {
        PlanUsage {
            five_hour_percent: five_hour,
            seven_day_percent: 17,
            extra_percent: None,
            sampled_at: "2026-07-30T09:39:01Z".into(),
            stale,
            last_reset_at: None,
        }
    }

    #[test]
    fn tooltip_covers_idle_and_active() {
        assert!(tooltip_text(&WindowStats::default(), None).contains("Nenhuma janela ativa"));

        let text = tooltip_text(&active_window(), None);
        assert!(text.contains("1.2M"));
        assert!(text.contains("42 msgs"));
        assert!(text.contains("3h12min"));
    }

    #[test]
    fn tooltip_leads_with_the_real_plan_usage() {
        let text = tooltip_text(&active_window(), Some(&plan(25, false)));
        assert!(text.starts_with("Claude — 25% da sessão · 17% da semana"));
        // A contagem de tokens continua abaixo, rotulada como Claude Code.
        assert!(text.contains("1.2M tokens em 42 msgs (Claude Code)"));
    }

    #[test]
    fn stale_plan_usage_is_not_shown() {
        // App desktop fechado: melhor não mostrar percentual nenhum do que
        // mostrar um número velho como se fosse atual.
        let text = tooltip_text(&active_window(), Some(&plan(25, true)));
        assert!(!text.contains("25%"));
        assert!(text.contains("janela de 5h"));
    }
}
