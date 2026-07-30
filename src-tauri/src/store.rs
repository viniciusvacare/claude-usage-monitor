//! Persistência local: offsets de leitura + cache dos eventos já processados.
//!
//! Dois arquivos no diretório de dados do app:
//!
//! * `offsets.json` — pequeno, reescrito de forma atômica a cada flush. Guarda
//!   até que byte cada JSONL já foi lido.
//! * `events.jsonl` — cache append-only dos eventos normalizados. É o que
//!   permite manter o histórico sem reprocessar gigabytes de sessão a cada
//!   inicialização. Só é reescrito por inteiro quando há poda por retenção.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::parser::UsageEvent;

const OFFSETS_FILE: &str = "offsets.json";
const EVENTS_FILE: &str = "events.jsonl";
const STATE_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct OffsetsFile {
    version: u32,
    /// Caminho absoluto do JSONL -> offset em bytes já consumido.
    files: HashMap<String, u64>,
}

impl Default for OffsetsFile {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            files: HashMap::new(),
        }
    }
}

#[derive(Debug)]
pub struct Store {
    dir: PathBuf,
    offsets: HashMap<String, u64>,
    dirty: bool,
}

impl Store {
    /// Abre (ou cria) o estado em `dir`.
    pub fn load(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let offsets = std::fs::read_to_string(dir.join(OFFSETS_FILE))
            .ok()
            .and_then(|raw| serde_json::from_str::<OffsetsFile>(&raw).ok())
            .filter(|f| f.version == STATE_VERSION)
            .map(|f| f.files)
            .unwrap_or_default();

        Self {
            dir,
            offsets,
            dirty: false,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn tracked_files(&self) -> usize {
        self.offsets.len()
    }

    pub fn offset(&self, path: &Path) -> u64 {
        self.offsets.get(&key(path)).copied().unwrap_or(0)
    }

    pub fn set_offset(&mut self, path: &Path, offset: u64) {
        let entry = self.offsets.entry(key(path)).or_insert(0);
        if *entry != offset {
            *entry = offset;
            self.dirty = true;
        }
    }

    /// Esquece offsets e cache — força o próximo scan a reler tudo do zero.
    pub fn reset(&mut self) -> std::io::Result<()> {
        self.offsets.clear();
        self.dirty = true;
        let events = self.dir.join(EVENTS_FILE);
        if events.exists() {
            std::fs::remove_file(events)?;
        }
        self.save_offsets()
    }

    /// Remove do estado os arquivos que não existem mais em disco.
    pub fn forget_missing(&mut self, existing: &[PathBuf]) {
        let live: std::collections::HashSet<String> = existing.iter().map(|p| key(p)).collect();
        let before = self.offsets.len();
        self.offsets.retain(|k, _| live.contains(k));
        if self.offsets.len() != before {
            self.dirty = true;
        }
    }

    /// Grava `offsets.json` se houve mudança desde o último flush.
    pub fn save_offsets(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let payload = OffsetsFile {
            version: STATE_VERSION,
            files: self.offsets.clone(),
        };
        let json = serde_json::to_vec_pretty(&payload)?;
        write_atomic(&self.dir.join(OFFSETS_FILE), &json)?;
        self.dirty = false;
        Ok(())
    }

    /// Relê o cache de eventos. Linhas corrompidas são puladas.
    pub fn load_events(&self) -> Vec<UsageEvent> {
        let path = self.dir.join(EVENTS_FILE);
        let Ok(file) = File::open(&path) else {
            return Vec::new();
        };
        BufReader::with_capacity(64 * 1024, file)
            .lines()
            .map_while(Result::ok)
            .filter_map(|line| serde_json::from_str::<UsageEvent>(&line).ok())
            .collect()
    }

    /// Acrescenta eventos novos ao cache.
    pub fn append_events(&self, events: &[UsageEvent]) -> std::io::Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(EVENTS_FILE))?;
        let mut writer = BufWriter::new(file);
        for event in events {
            serde_json::to_writer(&mut writer, event)?;
            writer.write_all(b"\n")?;
        }
        writer.flush()
    }

    /// Reescreve o cache inteiro — usado depois da poda por retenção.
    pub fn rewrite_events(&self, events: &[UsageEvent]) -> std::io::Result<()> {
        let mut buf = Vec::with_capacity(events.len() * 160);
        for event in events {
            serde_json::to_writer(&mut buf, event)?;
            buf.push(b'\n');
        }
        write_atomic(&self.dir.join(EVENTS_FILE), &buf)
    }
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Escreve via arquivo temporário + rename, para nunca deixar um estado
/// truncado se o app for morto no meio da gravação.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    // No Windows o rename falha se o destino existir.
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn sample(key: &str) -> UsageEvent {
        UsageEvent {
            timestamp: Utc::now(),
            project_key: "proj".into(),
            project_path: Some("D:\\projetos\\proj".into()),
            session_id: "sess".into(),
            model: Some("claude-opus-5".into()),
            input_tokens: 10,
            output_tokens: 20,
            cache_creation_tokens: 30,
            cache_read_tokens: 40,
            dedup_key: key.into(),
        }
    }

    #[test]
    fn offsets_survive_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let path = Path::new("D:\\projetos\\x\\sess.jsonl");

        let mut store = Store::load(tmp.path().to_path_buf());
        assert_eq!(store.offset(path), 0);
        store.set_offset(path, 4096);
        store.save_offsets().unwrap();

        let reloaded = Store::load(tmp.path().to_path_buf());
        assert_eq!(reloaded.offset(path), 4096);
        assert_eq!(reloaded.tracked_files(), 1);
    }

    #[test]
    fn offset_lookup_is_case_insensitive() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::load(tmp.path().to_path_buf());
        store.set_offset(Path::new("D:\\Projetos\\X\\S.jsonl"), 99);
        assert_eq!(store.offset(Path::new("d:\\projetos\\x\\s.jsonl")), 99);
    }

    #[test]
    fn events_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::load(tmp.path().to_path_buf());

        store.append_events(&[sample("a"), sample("b")]).unwrap();
        store.append_events(&[sample("c")]).unwrap();

        let loaded = store.load_events();
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].dedup_key, "a");
        assert_eq!(loaded[2].dedup_key, "c");
        assert_eq!(loaded[0].input_tokens, 10);
        assert_eq!(loaded[0].cache_read_tokens, 40);
    }

    #[test]
    fn corrupt_lines_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::load(tmp.path().to_path_buf());
        store.append_events(&[sample("ok")]).unwrap();
        let mut f = OpenOptions::new()
            .append(true)
            .open(tmp.path().join(EVENTS_FILE))
            .unwrap();
        writeln!(f, "{{lixo").unwrap();
        drop(f);

        assert_eq!(store.load_events().len(), 1);
    }

    #[test]
    fn rewrite_replaces_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::load(tmp.path().to_path_buf());
        store.append_events(&[sample("a"), sample("b")]).unwrap();
        store.rewrite_events(&[sample("b")]).unwrap();

        let loaded = store.load_events();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].dedup_key, "b");
    }

    #[test]
    fn reset_clears_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::load(tmp.path().to_path_buf());
        store.set_offset(Path::new("a.jsonl"), 10);
        store.append_events(&[sample("a")]).unwrap();
        store.save_offsets().unwrap();

        store.reset().unwrap();
        assert_eq!(store.tracked_files(), 0);
        assert!(store.load_events().is_empty());
        assert_eq!(Store::load(tmp.path().to_path_buf()).tracked_files(), 0);
    }

    #[test]
    fn forget_missing_drops_stale_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = Store::load(tmp.path().to_path_buf());
        store.set_offset(Path::new("D:\\a.jsonl"), 1);
        store.set_offset(Path::new("D:\\b.jsonl"), 2);

        store.forget_missing(&[PathBuf::from("D:\\a.jsonl")]);
        assert_eq!(store.tracked_files(), 1);
        assert_eq!(store.offset(Path::new("D:\\a.jsonl")), 1);
        assert_eq!(store.offset(Path::new("D:\\b.jsonl")), 0);
    }
}
