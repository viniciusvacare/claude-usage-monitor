//! Agregação dos eventos de consumo por sessão, projeto, dia e janela de 5h.
//!
//! O Claude Code opera em janelas rolantes de 5 horas: a janela abre com a
//! primeira mensagem depois de um período ocioso e expira 5h depois. Aqui ela é
//! reconstruída a partir dos timestamps:
//!
//! * o início da janela é o horário exato da primeira atividade do bloco;
//! * uma nova janela começa quando o evento cai fora das 5h da janela atual
//!   **ou** quando houve mais de 5h de silêncio desde o último evento.
//!
//! O início **não** é arredondado para a hora cheia. Várias ferramentas de
//! linha de comando arredondam, mas o painel de limites do próprio Claude
//! mostra resets fora da hora cheia — arredondar encurtava a janela em até
//! 59 minutos e fazia o app anunciar um reset que ainda não tinha acontecido.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::parser::UsageEvent;

/// Duração da janela rolante do Claude Code.
pub const WINDOW_HOURS: i64 = 5;

/// Por quantos dias os eventos brutos ficam guardados em disco.
pub const RETENTION_DAYS: i64 = 90;

// ---------------------------------------------------------------------------
// Tipos expostos ao frontend
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenTotals {
    pub input: u64,
    pub output: u64,
    pub cache_creation: u64,
    pub cache_read: u64,
    pub total: u64,
    pub messages: u64,
}

impl TokenTotals {
    fn add(&mut self, e: &UsageEvent) {
        self.input += e.input_tokens;
        self.output += e.output_tokens;
        self.cache_creation += e.cache_creation_tokens;
        self.cache_read += e.cache_read_tokens;
        self.total += e.total_tokens();
        self.messages += 1;
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowStats {
    /// `false` quando não houve nenhuma atividade nas últimas 5h.
    pub active: bool,
    /// Início da janela (RFC3339, UTC). `None` se não há janela aberta.
    pub started_at: Option<String>,
    /// Momento em que a janela expira (RFC3339, UTC).
    pub resets_at: Option<String>,
    /// Segundos restantes até o reset (0 quando inativa).
    pub seconds_until_reset: i64,
    pub totals: TokenTotals,
    /// Projetos que contribuíram para a janela atual, do maior para o menor.
    pub projects: Vec<String>,
}

impl Default for WindowStats {
    fn default() -> Self {
        Self {
            active: false,
            started_at: None,
            resets_at: None,
            seconds_until_reset: 0,
            totals: TokenTotals::default(),
            projects: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayUsage {
    /// Data local no formato `YYYY-MM-DD`.
    pub date: String,
    pub totals: TokenTotals,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUsage {
    /// Nome da pasta codificada — identificador estável.
    pub key: String,
    /// Nome legível derivado do `cwd`.
    pub name: String,
    pub path: Option<String>,
    pub sessions: u64,
    pub last_activity: String,
    pub totals: TokenTotals,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUsage {
    pub session_id: String,
    pub project_key: String,
    pub project_name: String,
    pub started_at: String,
    pub last_activity: String,
    pub totals: TokenTotals,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    pub window: WindowStats,
    /// Consumo real do plano, quando o app desktop do Claude está publicando.
    pub plan: Option<crate::plan_usage::PlanUsage>,
    pub daily: Vec<DayUsage>,
    pub projects: Vec<ProjectUsage>,
    pub sessions: Vec<SessionUsage>,
    /// Totais do intervalo pedido.
    pub range_totals: TokenTotals,
    /// Totais de tudo que está retido em memória.
    pub all_time_totals: TokenTotals,
    pub range_days: i64,
    pub event_count: usize,
    pub generated_at: String,
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

/// Coleção de eventos deduplicados, ordenada por timestamp.
#[derive(Debug, Default)]
pub struct Aggregator {
    events: Vec<UsageEvent>,
    seen: HashSet<String>,
    /// Último `cwd` conhecido por pasta de projeto.
    project_paths: HashMap<String, String>,
}

impl Aggregator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn events(&self) -> &[UsageEvent] {
        &self.events
    }

    /// Insere eventos novos, ignorando os já vistos.
    ///
    /// Devolve os que foram de fato aceitos — e não um contador — porque a
    /// inserção reordena `self.events` por timestamp: depois do `sort`, "os N
    /// últimos" não são "os N recém-chegados". Quem persiste o cache precisa
    /// exatamente destes.
    pub fn ingest(&mut self, events: impl IntoIterator<Item = UsageEvent>) -> Vec<UsageEvent> {
        let mut accepted = Vec::new();
        for event in events {
            if !self.seen.insert(event.dedup_key.clone()) {
                continue;
            }
            if let Some(cwd) = &event.project_path {
                if let Some(root) = project_root_from_cwd(cwd, &event.project_key) {
                    self.project_paths.insert(event.project_key.clone(), root);
                }
            }
            self.events.push(event.clone());
            accepted.push(event);
        }
        if !accepted.is_empty() {
            self.events.sort_by_key(|e| e.timestamp);
        }
        accepted
    }

    /// Descarta eventos mais antigos que `RETENTION_DAYS`.
    ///
    /// Retorna `true` se algo foi removido — o chamador usa isso para saber que
    /// o cache em disco precisa ser reescrito.
    pub fn prune(&mut self, now: DateTime<Utc>) -> bool {
        let cutoff = now - Duration::days(RETENTION_DAYS);
        let before = self.events.len();
        self.events.retain(|e| e.timestamp >= cutoff);
        if self.events.len() == before {
            return false;
        }
        self.seen = self.events.iter().map(|e| e.dedup_key.clone()).collect();
        true
    }

    /// Nomes legíveis dos projetos, desambiguados entre si.
    ///
    /// O último segmento do `cwd` costuma bastar (`example-app`), mas sozinho
    /// engana quando o Claude Code roda dentro de um subdiretório: `src-tauri`
    /// apareceria como se fosse um projeto irmão de `claude-usage-monitor`.
    /// Então cada projeto recebe o menor sufixo do caminho que o identifica —
    /// e, se estiver aninhado sob outro projeto rastreado, no mínimo dois
    /// segmentos (`claude-usage-monitor/src-tauri`).
    pub fn display_names(&self) -> HashMap<String, String> {
        let keys: Vec<&String> = self.project_paths.keys().collect();

        let segments = |key: &str| -> Vec<String> {
            match self.project_paths.get(key) {
                Some(path) => path
                    .split(['\\', '/'])
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
                None => vec![key.to_string()],
            }
        };

        let mut names = HashMap::new();
        for key in &keys {
            let own = segments(key);
            let nested_under_another = keys.iter().any(|other| {
                other != key && is_ancestor(&segments(other), &own)
            });

            let min_depth = if nested_under_another { 2 } else { 1 };
            // Cresce o sufixo até ele não colidir com o de nenhum outro projeto.
            let depth = (min_depth..=own.len())
                .find(|depth| {
                    let candidate = suffix(&own, *depth);
                    !keys.iter().any(|other| {
                        other != key && suffix(&segments(other), *depth) == candidate
                    })
                })
                .unwrap_or(own.len().max(1));

            names.insert((*key).clone(), suffix(&own, depth));
        }
        names
    }

    /// Nome legível de um projeto isolado.
    ///
    /// Só os testes usam: a desambiguação depende do conjunto todo, então o
    /// código de produção chama [`Aggregator::display_names`] uma vez e reusa
    /// o mapa.
    #[cfg(test)]
    fn project_name(&self, key: &str) -> String {
        self.display_names()
            .remove(key)
            .unwrap_or_else(|| key.to_string())
    }

    /// Blocos de 5h reconstruídos a partir do histórico.
    ///
    /// Cada item é `(início_da_janela, eventos)`.
    fn windows(&self) -> Vec<(DateTime<Utc>, &[UsageEvent])> {
        let mut blocks: Vec<(DateTime<Utc>, &[UsageEvent])> = Vec::new();
        if self.events.is_empty() {
            return blocks;
        }

        let window = Duration::hours(WINDOW_HOURS);
        let mut block_start_index = 0usize;
        let mut block_start = self.events[0].timestamp;
        let mut previous = self.events[0].timestamp;

        for (index, event) in self.events.iter().enumerate().skip(1) {
            let overflows = event.timestamp - block_start >= window;
            let idle_gap = event.timestamp - previous >= window;
            if overflows || idle_gap {
                blocks.push((block_start, &self.events[block_start_index..index]));
                block_start_index = index;
                block_start = event.timestamp;
            }
            previous = event.timestamp;
        }
        blocks.push((block_start, &self.events[block_start_index..]));
        blocks
    }

    /// Estado da janela de 5h vigente em `now`.
    pub fn current_window(&self, now: DateTime<Utc>) -> WindowStats {
        self.current_window_named(now, &self.display_names())
    }

    fn current_window_named(
        &self,
        now: DateTime<Utc>,
        names: &HashMap<String, String>,
    ) -> WindowStats {
        let window = Duration::hours(WINDOW_HOURS);
        let Some((start, events)) = self.windows().pop() else {
            return WindowStats::default();
        };
        let resets_at = start + window;
        if resets_at <= now {
            // A última janela já expirou — nenhuma está aberta.
            return WindowStats::default();
        }

        let mut totals = TokenTotals::default();
        let mut by_project: HashMap<&str, u64> = HashMap::new();
        for e in events {
            totals.add(e);
            *by_project.entry(e.project_key.as_str()).or_default() += e.total_tokens();
        }

        let mut projects: Vec<(&str, u64)> = by_project.into_iter().collect();
        projects.sort_by(|a, b| b.1.cmp(&a.1));

        WindowStats {
            active: true,
            started_at: Some(start.to_rfc3339()),
            resets_at: Some(resets_at.to_rfc3339()),
            seconds_until_reset: (resets_at - now).num_seconds().max(0),
            totals,
            projects: projects
                .into_iter()
                .map(|(key, _)| name_of(names, key))
                .collect(),
        }
    }

    /// Monta o payload completo consumido pelo dashboard.
    ///
    /// `range_days` limita as séries por dia/projeto/sessão; `0` ou negativo
    /// significa "tudo que estiver retido".
    pub fn dashboard(&self, now: DateTime<Utc>, range_days: i64) -> Dashboard {
        let cutoff = if range_days > 0 {
            // Inclui o dia corrente inteiro: `range_days = 7` são os últimos 7
            // dias locais, não 7 × 24h para trás.
            Some(start_of_local_day(now - Duration::days(range_days - 1)))
        } else {
            None
        };

        let in_range = |e: &UsageEvent| cutoff.is_none_or(|c| e.timestamp >= c);
        let names = self.display_names();

        let mut range_totals = TokenTotals::default();
        let mut all_time_totals = TokenTotals::default();
        let mut daily: HashMap<String, TokenTotals> = HashMap::new();
        let mut projects: HashMap<&str, ProjectAcc> = HashMap::new();
        let mut sessions: HashMap<&str, SessionAcc> = HashMap::new();

        for e in &self.events {
            all_time_totals.add(e);
            if !in_range(e) {
                continue;
            }
            range_totals.add(e);
            daily.entry(local_date_key(e.timestamp)).or_default().add(e);

            let project = projects.entry(e.project_key.as_str()).or_default();
            project.totals.add(e);
            project.sessions.insert(e.session_id.as_str());
            project.last = project.last.max(Some(e.timestamp));

            let session = sessions.entry(e.session_id.as_str()).or_default();
            session.totals.add(e);
            session.project_key = e.project_key.as_str();
            session.first = Some(session.first.map_or(e.timestamp, |f| f.min(e.timestamp)));
            session.last = session.last.max(Some(e.timestamp));
        }

        // Série diária densa: dias sem uso viram zero para o gráfico não pular.
        let daily = build_dense_daily(&daily, now, range_days);

        let mut projects: Vec<ProjectUsage> = projects
            .into_iter()
            .map(|(key, acc)| ProjectUsage {
                key: key.to_string(),
                name: name_of(&names, key),
                path: self.project_paths.get(key).cloned(),
                sessions: acc.sessions.len() as u64,
                last_activity: acc.last.map(|t| t.to_rfc3339()).unwrap_or_default(),
                totals: acc.totals,
            })
            .collect();
        projects.sort_by(|a, b| b.totals.total.cmp(&a.totals.total));

        let mut sessions: Vec<SessionUsage> = sessions
            .into_iter()
            .map(|(id, acc)| SessionUsage {
                session_id: id.to_string(),
                project_key: acc.project_key.to_string(),
                project_name: name_of(&names, acc.project_key),
                started_at: acc.first.map(|t| t.to_rfc3339()).unwrap_or_default(),
                last_activity: acc.last.map(|t| t.to_rfc3339()).unwrap_or_default(),
                totals: acc.totals,
            })
            .collect();
        sessions.sort_by(|a, b| b.last_activity.cmp(&a.last_activity));
        sessions.truncate(50);

        Dashboard {
            window: self.current_window_named(now, &names),
            // Preenchido pelo Tracker, que é quem conhece o caminho do arquivo.
            plan: None,
            daily,
            projects,
            sessions,
            range_totals,
            all_time_totals,
            range_days,
            event_count: self.events.len(),
            generated_at: now.to_rfc3339(),
        }
    }
}

#[derive(Default)]
struct ProjectAcc<'a> {
    totals: TokenTotals,
    sessions: HashSet<&'a str>,
    last: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct SessionAcc<'a> {
    totals: TokenTotals,
    project_key: &'a str,
    first: Option<DateTime<Utc>>,
    last: Option<DateTime<Utc>>,
}

// ---------------------------------------------------------------------------
// Helpers de data
// ---------------------------------------------------------------------------

/// Normaliza um caminho (ou uma chave de pasta) para comparação.
///
/// O Claude Code nomeia a pasta da sessão trocando os separadores do caminho
/// por `-`. Mapear tudo que não é alfanumérico para `-` reproduz isso sem
/// depender dos detalhes exatos do codificador deles.
fn encode_path(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// Raiz do projeto correspondente a `project_key`, derivada de um `cwd`.
///
/// O `cwd` de uma linha pode apontar para um subdiretório — ele acompanha o
/// diretório atual da sessão, que muda quando se roda um comando em outra
/// pasta. Aceitá-lo de qualquer jeito faria o projeto ser renomeado para o
/// último subdiretório visitado (`src-tauri` no lugar de `claude-usage-monitor`).
/// Então cortamos segmentos do fim até a codificação bater com a pasta real.
fn project_root_from_cwd(cwd: &str, project_key: &str) -> Option<String> {
    let target = encode_path(project_key);
    let mut path = cwd.trim_end_matches(['\\', '/']).to_string();
    loop {
        if encode_path(&path) == target {
            return Some(path);
        }
        let cut = path.rfind(['\\', '/'])?;
        path.truncate(cut);
    }
}

/// Nome de exibição de um projeto, caindo na chave crua se ele não tiver `cwd`.
fn name_of(names: &HashMap<String, String>, key: &str) -> String {
    names.get(key).cloned().unwrap_or_else(|| key.to_string())
}

/// Últimos `depth` segmentos de um caminho, unidos por `/`.
fn suffix(segments: &[String], depth: usize) -> String {
    let depth = depth.clamp(1, segments.len().max(1));
    segments[segments.len().saturating_sub(depth)..].join("/")
}

/// `true` se `ancestor` é um prefixo estrito de `path`.
fn is_ancestor(ancestor: &[String], path: &[String]) -> bool {
    ancestor.len() < path.len()
        && ancestor
            .iter()
            .zip(path)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// Chave `YYYY-MM-DD` no fuso local — o usuário pensa em dias locais.
fn local_date_key(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

fn start_of_local_day(t: DateTime<Utc>) -> DateTime<Utc> {
    let local = t.with_timezone(&Local);
    Local
        .with_ymd_and_hms(local.year(), local.month(), local.day(), 0, 0, 0)
        .single()
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or(t)
}

fn build_dense_daily(
    sparse: &HashMap<String, TokenTotals>,
    now: DateTime<Utc>,
    range_days: i64,
) -> Vec<DayUsage> {
    if range_days > 0 {
        let today = now.with_timezone(&Local).date_naive();
        (0..range_days)
            .rev()
            .map(|offset| {
                let date = (today - Duration::days(offset)).format("%Y-%m-%d").to_string();
                let totals = sparse.get(&date).copied().unwrap_or_default();
                DayUsage { date, totals }
            })
            .collect()
    } else {
        let mut days: Vec<DayUsage> = sparse
            .iter()
            .map(|(date, totals)| DayUsage {
                date: date.clone(),
                totals: *totals,
            })
            .collect();
        days.sort_by(|a, b| a.date.cmp(&b.date));
        days
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(key: &str, minutes_ago: i64, tokens: u64, project: &str) -> UsageEvent {
        UsageEvent {
            timestamp: Utc::now() - Duration::minutes(minutes_ago),
            project_key: project.to_string(),
            project_path: Some(format!("D:\\projetos\\{project}")),
            session_id: format!("sess-{project}"),
            model: Some("claude-opus-5".into()),
            input_tokens: tokens,
            output_tokens: tokens,
            cache_creation_tokens: tokens,
            cache_read_tokens: tokens,
            dedup_key: key.to_string(),
        }
    }

    #[test]
    fn dedupes_by_key() {
        let mut agg = Aggregator::new();
        assert_eq!(agg.ingest([event("a", 10, 100, "p1")]).len(), 1);
        assert!(agg.ingest([event("a", 10, 100, "p1")]).is_empty());
        assert_eq!(agg.ingest([event("b", 5, 100, "p1")]).len(), 1);
        assert_eq!(agg.events().len(), 2);
    }

    #[test]
    fn ingest_returns_accepted_events_not_the_sorted_tail() {
        let mut agg = Aggregator::new();
        agg.ingest([event("recent", 5, 1, "p")]);

        // Um evento mais antigo entra depois e é reordenado para trás. Quem
        // persiste o cache precisa dele, não do que ficou no fim da lista.
        let accepted = agg.ingest([event("older", 500, 1, "p")]);
        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0].dedup_key, "older");
        assert_eq!(agg.events().last().unwrap().dedup_key, "recent");
    }

    #[test]
    fn keeps_events_sorted() {
        let mut agg = Aggregator::new();
        agg.ingest([event("late", 1, 1, "p"), event("early", 100, 1, "p")]);
        assert_eq!(agg.events()[0].dedup_key, "early");
        assert_eq!(agg.events()[1].dedup_key, "late");
    }

    #[test]
    fn current_window_sums_recent_activity() {
        let mut agg = Aggregator::new();
        agg.ingest([
            event("a", 60, 100, "p1"),
            event("b", 30, 200, "p1"),
            event("c", 5, 50, "p2"),
        ]);

        let w = agg.current_window(Utc::now());
        assert!(w.active);
        assert_eq!(w.totals.messages, 3);
        assert_eq!(w.totals.total, (100 + 200 + 50) * 4);
        assert!(w.seconds_until_reset > 0);
        assert!(w.seconds_until_reset <= WINDOW_HOURS * 3600);
        // p1 consumiu mais, então vem primeiro.
        assert_eq!(w.projects, vec!["p1", "p2"]);
    }

    /// Regressão: o início da janela é o horário exato da primeira atividade.
    ///
    /// Arredondar para a hora cheia adiantava o reset em até 59 minutos — o app
    /// mostrava 4h32 restantes enquanto o painel do Claude mostrava 4h53.
    #[test]
    fn window_start_is_not_rounded_to_the_hour() {
        let now = Utc::now();
        let first = now - Duration::minutes(28);
        let mut e = event("a", 0, 10, "p");
        e.timestamp = first;

        let mut agg = Aggregator::new();
        agg.ingest([e]);

        let w = agg.current_window(now);
        assert_eq!(w.started_at.as_deref(), Some(first.to_rfc3339()).as_deref());
        assert_eq!(
            w.resets_at.as_deref(),
            Some((first + Duration::hours(WINDOW_HOURS)).to_rfc3339()).as_deref(),
        );
        // 5h - 28min = 4h32min. Com arredondamento cairia para 4h04min.
        let remaining_minutes = w.seconds_until_reset / 60;
        assert_eq!(remaining_minutes, 4 * 60 + 32);
    }

    #[test]
    fn window_excludes_previous_block() {
        let mut agg = Aggregator::new();
        // Evento de 8h atrás abre uma janela que já expirou; o de 10min está
        // numa janela nova.
        agg.ingest([event("old", 8 * 60, 999, "p1"), event("new", 10, 5, "p1")]);

        let w = agg.current_window(Utc::now());
        assert!(w.active);
        assert_eq!(w.totals.messages, 1);
        assert_eq!(w.totals.total, 20);
    }

    #[test]
    fn window_inactive_when_idle_longer_than_five_hours() {
        let mut agg = Aggregator::new();
        agg.ingest([event("old", 7 * 60, 100, "p1")]);
        let w = agg.current_window(Utc::now());
        assert!(!w.active);
        assert_eq!(w.totals.total, 0);
        assert_eq!(w.seconds_until_reset, 0);
    }

    #[test]
    fn window_splits_on_long_idle_gap_within_five_hours_of_now() {
        let mut agg = Aggregator::new();
        // Dois eventos separados por mais de 5h: blocos diferentes, mesmo que o
        // segundo esteja logo depois.
        agg.ingest([event("a", 6 * 60, 10, "p"), event("b", 1, 20, "p")]);
        let w = agg.current_window(Utc::now());
        assert_eq!(w.totals.messages, 1);
        assert_eq!(w.totals.total, 80);
    }

    #[test]
    fn dashboard_rolls_up_projects_and_days() {
        let mut agg = Aggregator::new();
        agg.ingest([
            event("a", 60, 100, "alpha"),
            event("b", 120, 300, "beta"),
            event("c", 10, 50, "beta"),
        ]);

        let d = agg.dashboard(Utc::now(), 7);
        assert_eq!(d.daily.len(), 7, "série densa cobre o intervalo inteiro");
        assert_eq!(d.range_totals.messages, 3);
        assert_eq!(d.range_totals.total, (100 + 300 + 50) * 4);
        assert_eq!(d.projects.len(), 2);
        assert_eq!(d.projects[0].key, "beta", "ordenado por consumo");
        assert_eq!(d.projects[0].totals.total, 350 * 4);
        assert_eq!(d.projects[0].name, "beta");
        assert_eq!(d.sessions.len(), 2);
    }

    #[test]
    fn dashboard_range_filters_old_events() {
        let mut agg = Aggregator::new();
        agg.ingest([
            event("old", 20 * 24 * 60, 100, "p"),
            event("recent", 30, 7, "p"),
        ]);

        let d = agg.dashboard(Utc::now(), 7);
        assert_eq!(d.range_totals.messages, 1);
        assert_eq!(d.range_totals.total, 28);
        assert_eq!(d.all_time_totals.messages, 2);
    }

    #[test]
    fn prune_drops_events_past_retention() {
        let mut agg = Aggregator::new();
        agg.ingest([
            event("ancient", (RETENTION_DAYS + 5) * 24 * 60, 1, "p"),
            event("fresh", 5, 1, "p"),
        ]);
        assert!(agg.prune(Utc::now()));
        assert_eq!(agg.events().len(), 1);
        assert_eq!(agg.events()[0].dedup_key, "fresh");
        assert!(!agg.prune(Utc::now()), "segunda passada não muda nada");

        // A chave podada pode ser reinserida sem virar duplicata fantasma.
        assert_eq!(agg.ingest([event("ancient", 1, 1, "p")]).len(), 1);
    }

    fn with_paths(pairs: &[(&str, &str)]) -> Aggregator {
        let mut agg = Aggregator::new();
        for (index, (key, path)) in pairs.iter().enumerate() {
            let mut e = event(&format!("k{index}"), 1, 1, "x");
            e.project_key = (*key).into();
            e.project_path = Some((*path).into());
            agg.ingest([e]);
        }
        agg
    }

    #[test]
    fn project_name_uses_cwd_leaf() {
        let agg = with_paths(&[("D--projetos-example-app", "D:\\projetos\\example-app")]);
        assert_eq!(agg.project_name("D--projetos-example-app"), "example-app");
        assert_eq!(agg.project_name("desconhecido"), "desconhecido");
    }

    #[test]
    fn nested_project_keeps_its_parent_in_the_name() {
        // Rodar o Claude Code dentro de `src-tauri` não pode fazer o
        // subdiretório parecer um projeto irmão do repositório.
        let agg = with_paths(&[
            ("D--projetos-app", "D:\\projetos\\app"),
            ("D--projetos-app-src-tauri", "D:\\projetos\\app\\src-tauri"),
        ]);
        assert_eq!(agg.project_name("D--projetos-app"), "app");
        assert_eq!(agg.project_name("D--projetos-app-src-tauri"), "app/src-tauri");
    }

    #[test]
    fn same_leaf_in_different_repos_is_disambiguated() {
        let agg = with_paths(&[
            ("D--projetos-alpha-frontend", "D:\\projetos\\alpha\\frontend"),
            ("D--projetos-beta-frontend", "D:\\projetos\\beta\\frontend"),
            ("D--projetos-gamma", "D:\\projetos\\gamma"),
        ]);
        assert_eq!(agg.project_name("D--projetos-alpha-frontend"), "alpha/frontend");
        assert_eq!(agg.project_name("D--projetos-beta-frontend"), "beta/frontend");
        // Sem colisão, o nome curto continua curto.
        assert_eq!(agg.project_name("D--projetos-gamma"), "gamma");
    }

    #[test]
    fn cwd_from_a_subdirectory_does_not_rename_the_project() {
        // O `cwd` acompanha o diretório atual da sessão: rodar `cargo test` em
        // `src-tauri` grava esse caminho em linhas do mesmo projeto.
        let mut agg = Aggregator::new();
        for (index, cwd) in [
            "D:\\projetos\\claude-usage-monitor",
            "D:\\projetos\\claude-usage-monitor\\src-tauri",
            "D:\\projetos\\claude-usage-monitor\\src\\components",
        ]
        .iter()
        .enumerate()
        {
            let mut e = event(&format!("e{index}"), 1, 1, "x");
            e.project_key = "D--projetos-claude-usage-monitor".into();
            e.project_path = Some((*cwd).into());
            agg.ingest([e]);
        }

        assert_eq!(
            agg.project_name("D--projetos-claude-usage-monitor"),
            "claude-usage-monitor",
            "o subdiretório visitado por último não pode virar o nome do projeto"
        );
    }

    #[test]
    fn project_root_reconstruction() {
        let key = "D--projetos-claude-usage-monitor";
        assert_eq!(
            project_root_from_cwd("D:\\projetos\\claude-usage-monitor", key).as_deref(),
            Some("D:\\projetos\\claude-usage-monitor")
        );
        assert_eq!(
            project_root_from_cwd("D:\\projetos\\claude-usage-monitor\\src-tauri\\src", key)
                .as_deref(),
            Some("D:\\projetos\\claude-usage-monitor")
        );
        // Caixa do drive e barras invertidas não importam.
        assert_eq!(
            project_root_from_cwd("d:/projetos/claude-usage-monitor/", key).as_deref(),
            Some("d:/projetos/claude-usage-monitor")
        );
        // `cwd` de outro projeto nunca é aceito.
        assert!(project_root_from_cwd("D:\\projetos\\outro", key).is_none());
        assert!(project_root_from_cwd("D:\\", key).is_none());
    }

    #[test]
    fn display_names_feed_the_dashboard_and_the_window() {
        let mut agg = with_paths(&[
            ("D--projetos-app", "D:\\projetos\\app"),
            ("D--projetos-app-src-tauri", "D:\\projetos\\app\\src-tauri"),
        ]);
        let mut recent = event("recente", 2, 10, "x");
        recent.project_key = "D--projetos-app-src-tauri".into();
        recent.project_path = Some("D:\\projetos\\app\\src-tauri".into());
        agg.ingest([recent]);

        let d = agg.dashboard(Utc::now(), 7);
        let nested = d
            .projects
            .iter()
            .find(|p| p.key == "D--projetos-app-src-tauri")
            .unwrap();
        assert_eq!(nested.name, "app/src-tauri");
        assert!(d.window.projects.contains(&"app/src-tauri".to_string()));
    }

    #[test]
    fn empty_aggregator_is_safe() {
        let agg = Aggregator::new();
        let w = agg.current_window(Utc::now());
        assert!(!w.active);
        let d = agg.dashboard(Utc::now(), 30);
        assert_eq!(d.daily.len(), 30);
        assert!(d.projects.is_empty());
        assert_eq!(d.range_totals.total, 0);
    }
}
