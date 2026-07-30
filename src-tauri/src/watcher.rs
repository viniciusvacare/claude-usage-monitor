//! Orquestra descoberta, leitura incremental e observação dos arquivos JSONL.
//!
//! O `Tracker` é o único dono do estado: agrega os eventos em memória e mantém
//! os offsets/cache em disco sincronizados. O watcher é orientado a eventos
//! (`notify` + debounce), então em idle o processo fica bloqueado num `recv()`
//! sem consumir CPU.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use notify_debouncer_full::notify::RecursiveMode;
use notify_debouncer_full::{new_debouncer, DebounceEventResult};

use crate::aggregator::{Aggregator, Dashboard, WindowStats};
use crate::parser::{self, UsageEvent};
use crate::plan_usage::{self, PlanUsage};
use crate::store::Store;

/// Janela de debounce: agrupa a rajada de writes de uma mesma resposta.
const DEBOUNCE: Duration = Duration::from_millis(750);

/// Intervalo entre tentativas de anexar o watcher quando `~/.claude/projects`
/// ainda não existe.
const RETRY_INTERVAL: Duration = Duration::from_secs(30);

pub struct Tracker {
    root: Option<PathBuf>,
    plan_usage_path: Option<PathBuf>,
    aggregator: Mutex<Aggregator>,
    store: Mutex<Store>,
}

impl Tracker {
    pub fn new(state_dir: PathBuf, root: Option<PathBuf>) -> Self {
        Self {
            root,
            plan_usage_path: plan_usage::history_path(),
            aggregator: Mutex::new(Aggregator::new()),
            store: Mutex::new(Store::load(state_dir)),
        }
    }

    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    pub fn state_dir(&self) -> PathBuf {
        self.store.lock().unwrap().dir().to_path_buf()
    }

    pub fn tracked_files(&self) -> usize {
        self.store.lock().unwrap().tracked_files()
    }

    /// Carrega o cache do disco, aplica a retenção e faz o primeiro scan.
    ///
    /// Retorna quantos eventos novos vieram dos arquivos JSONL.
    pub fn bootstrap(&self) -> usize {
        let cached = self.store.lock().unwrap().load_events();
        let pruned = {
            let mut agg = self.aggregator.lock().unwrap();
            agg.ingest(cached);
            agg.prune(Utc::now())
        };

        if pruned {
            // A poda mudou o conteúdo: reescreve o cache compactado.
            let agg = self.aggregator.lock().unwrap();
            if let Err(err) = self.store.lock().unwrap().rewrite_events(agg.events()) {
                eprintln!("[tracker] falha ao compactar cache: {err}");
            }
        }

        self.scan_all()
    }

    /// Varre todos os JSONL conhecidos, lendo só os bytes novos de cada um.
    pub fn scan_all(&self) -> usize {
        let Some(root) = &self.root else {
            return 0;
        };
        let files = parser::discover_jsonl_files(root);
        {
            let mut store = self.store.lock().unwrap();
            store.forget_missing(&files);
        }
        self.scan_paths(&files)
    }

    /// Lê o conteúdo novo de arquivos específicos.
    pub fn scan_paths(&self, paths: &[PathBuf]) -> usize {
        let mut fresh: Vec<UsageEvent> = Vec::new();

        for path in paths {
            let offset = self.store.lock().unwrap().offset(path);
            match parser::scan_file(path, offset) {
                Ok(result) => {
                    if result.restarted {
                        eprintln!(
                            "[tracker] {} foi truncado/recriado; relendo do início",
                            path.display()
                        );
                    }
                    self.store.lock().unwrap().set_offset(path, result.new_offset);
                    fresh.extend(result.events);
                }
                // Arquivo sumiu ou está travado no meio de um write: o próximo
                // ciclo pega. Não é motivo para derrubar o scan inteiro.
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => eprintln!("[tracker] erro lendo {}: {err}", path.display()),
            }
        }

        // O dedup do agregador decide o que é realmente novo — só isso vai
        // para o cache, senão um rescan duplicaria linhas no `events.jsonl`.
        let accepted = self.aggregator.lock().unwrap().ingest(fresh);

        let mut store = self.store.lock().unwrap();
        if let Err(err) = store.append_events(&accepted) {
            eprintln!("[tracker] falha ao gravar cache: {err}");
        }
        if let Err(err) = store.save_offsets() {
            eprintln!("[tracker] falha ao gravar offsets: {err}");
        }

        accepted.len()
    }

    /// Esquece todo o estado e reprocessa os arquivos do zero.
    pub fn full_rescan(&self) -> usize {
        {
            let mut store = self.store.lock().unwrap();
            if let Err(err) = store.reset() {
                eprintln!("[tracker] falha ao limpar estado: {err}");
            }
        }
        *self.aggregator.lock().unwrap() = Aggregator::new();
        self.scan_all()
    }

    pub fn dashboard(&self, range_days: i64) -> Dashboard {
        let mut dashboard = self
            .aggregator
            .lock()
            .unwrap()
            .dashboard(Utc::now(), range_days);
        dashboard.plan = self.plan_usage();
        dashboard
    }

    pub fn window(&self) -> WindowStats {
        self.aggregator.lock().unwrap().current_window(Utc::now())
    }

    /// Consumo real do plano publicado pelo app desktop do Claude.
    ///
    /// O arquivo é pequeno e só muda a cada ~5 min, então é relido sob demanda
    /// em vez de ganhar um watcher próprio.
    pub fn plan_usage(&self) -> Option<PlanUsage> {
        let path = self.plan_usage_path.as_ref()?;
        plan_usage::read(path, Utc::now())
    }
}

/// Sobe a thread do watcher. `on_change` roda sempre que eventos novos entram.
///
/// A thread nunca retorna: fica bloqueada esperando eventos do sistema de
/// arquivos e reanexa o watcher se `~/.claude/projects` só aparecer depois.
pub fn spawn<F>(tracker: Arc<Tracker>, on_change: F)
where
    F: Fn(usize) + Send + 'static,
{
    std::thread::Builder::new()
        .name("claude-usage-watcher".into())
        .spawn(move || loop {
            let Some(root) = tracker.root().map(Path::to_path_buf) else {
                eprintln!("[watcher] diretório do Claude Code não encontrado");
                return;
            };

            if !root.is_dir() {
                std::thread::sleep(RETRY_INTERVAL);
                continue;
            }

            if let Err(err) = watch_loop(&root, &tracker, &on_change) {
                eprintln!("[watcher] {err}; tentando de novo em 30s");
                std::thread::sleep(RETRY_INTERVAL);
            }
        })
        .expect("falha ao criar thread do watcher");
}

fn watch_loop<F>(root: &Path, tracker: &Arc<Tracker>, on_change: &F) -> anyhow::Result<()>
where
    F: Fn(usize),
{
    let (tx, rx) = channel();
    let mut debouncer = new_debouncer(DEBOUNCE, None, tx)?;
    debouncer.watch(root, RecursiveMode::Recursive)?;

    loop {
        // O timeout serve de rede de segurança: se o watcher perder um evento
        // (rename, share de rede, sessão RDP), o rescan periódico corrige.
        // Como só relemos os bytes novos, o custo é desprezível.
        let batch = match rx.recv_timeout(Duration::from_secs(300)) {
            Ok(DebounceEventResult::Ok(events)) => events,
            Ok(DebounceEventResult::Err(errors)) => {
                for err in errors {
                    eprintln!("[watcher] {err}");
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {
                let added = tracker.scan_all();
                if added > 0 {
                    on_change(added);
                }
                continue;
            }
            // O debouncer morreu: sai para que `spawn` reconstrua tudo.
            Err(RecvTimeoutError::Disconnected) => {
                anyhow::bail!("canal do watcher desconectado")
            }
        };

        let mut touched: Vec<PathBuf> = batch
            .into_iter()
            .flat_map(|event| event.paths.clone())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jsonl")))
            .collect();
        touched.sort();
        touched.dedup();

        if touched.is_empty() {
            continue;
        }

        let added = tracker.scan_paths(&touched);
        if added > 0 {
            on_change(added);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const LINE: &str = r#"{"type":"assistant","timestamp":"TS","message":{"id":"MSGID","model":"claude-opus-5","usage":{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":10,"cache_read_input_tokens":5}},"requestId":"REQID","cwd":"D:\\projetos\\demo","sessionId":"sess-1"}"#;

    fn line_at(n: usize, timestamp: &str) -> String {
        LINE.replace("MSGID", &format!("msg_{n}"))
            .replace("REQID", &format!("req_{n}"))
            .replace("TS", timestamp)
    }

    /// Timestamp de agora, para os eventos caírem dentro do intervalo padrão
    /// do dashboard independente de quando o teste roda.
    fn line(n: usize) -> String {
        line_at(n, &Utc::now().to_rfc3339())
    }

    fn setup() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
        let state = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("D--projetos-demo");
        std::fs::create_dir_all(&proj).unwrap();
        let file = proj.join("sess-1.jsonl");
        std::fs::write(&file, format!("{}\n", line(1))).unwrap();
        (state, root, file)
    }

    #[test]
    fn scans_incrementally_and_persists_state() {
        let (state, root, file) = setup();
        let state_dir = state.path().to_path_buf();

        let tracker = Tracker::new(state_dir.clone(), Some(root.path().to_path_buf()));
        assert_eq!(tracker.bootstrap(), 1);
        assert_eq!(tracker.tracked_files(), 1);

        // Um segundo scan não reprocessa nada.
        assert_eq!(tracker.scan_all(), 0);

        let mut f = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        writeln!(f, "{}", line(2)).unwrap();
        drop(f);
        assert_eq!(tracker.scan_all(), 1);

        let d = tracker.dashboard(30);
        assert_eq!(d.event_count, 2);
        assert_eq!(d.all_time_totals.total, (100 + 50 + 10 + 5) * 2);
        assert_eq!(d.projects.len(), 1);
        assert_eq!(d.projects[0].name, "demo");

        // Um Tracker novo sobre o mesmo estado recupera o histórico do cache
        // sem reler o JSONL.
        drop(tracker);
        let reopened = Tracker::new(state_dir, Some(root.path().to_path_buf()));
        assert_eq!(reopened.bootstrap(), 0, "nada novo nos arquivos");
        assert_eq!(reopened.dashboard(30).event_count, 2, "histórico veio do cache");
    }

    #[test]
    fn full_rescan_rebuilds_without_duplicating() {
        let (state, root, _file) = setup();
        let tracker = Tracker::new(state.path().to_path_buf(), Some(root.path().to_path_buf()));
        tracker.bootstrap();

        assert_eq!(tracker.full_rescan(), 1);
        assert_eq!(tracker.dashboard(30).event_count, 1);

        // E o cache em disco também não ficou duplicado.
        let cached = Store::load(state.path().to_path_buf()).load_events();
        assert_eq!(cached.len(), 1);
    }

    /// Dois arquivos cujos eventos se intercalam no tempo: tudo precisa chegar
    /// ao cache, senão o histórico some no próximo reinício.
    #[test]
    fn caches_every_event_when_files_are_out_of_order() {
        let state = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();

        let old_ts = (Utc::now() - chrono::Duration::hours(30)).to_rfc3339();
        for (dir, name, body) in [
            // `a-*` é varrido primeiro mas contém o evento mais recente.
            ("a-projeto", "s1.jsonl", line(1)),
            ("b-projeto", "s2.jsonl", line_at(2, &old_ts)),
        ] {
            let proj = root.path().join(dir);
            std::fs::create_dir_all(&proj).unwrap();
            std::fs::write(proj.join(name), format!("{body}\n")).unwrap();
        }

        let tracker = Tracker::new(state.path().to_path_buf(), Some(root.path().to_path_buf()));
        assert_eq!(tracker.scan_all(), 2);

        let cached = Store::load(state.path().to_path_buf()).load_events();
        assert_eq!(cached.len(), 2, "os dois eventos foram para o cache");

        // E o reinício recupera exatamente os mesmos dois.
        let reopened = Tracker::new(state.path().to_path_buf(), Some(root.path().to_path_buf()));
        reopened.bootstrap();
        assert_eq!(reopened.dashboard(0).event_count, 2);
    }

    #[test]
    fn missing_root_is_not_fatal() {
        let state = tempfile::tempdir().unwrap();
        let tracker = Tracker::new(
            state.path().to_path_buf(),
            Some(PathBuf::from("Z:\\nao\\existe")),
        );
        assert_eq!(tracker.bootstrap(), 0);
        assert!(!tracker.dashboard(7).window.active);
    }
}
