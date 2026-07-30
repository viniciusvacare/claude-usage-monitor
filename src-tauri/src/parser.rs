//! Parser incremental dos arquivos JSONL de sessão do Claude Code.
//!
//! Cada arquivo em `~/.claude/projects/<projeto-codificado>/<session-id>.jsonl`
//! contém uma mensagem JSON por linha. Só as mensagens do assistente carregam o
//! campo `message.usage`, que é o que nos interessa.
//!
//! A leitura é feita por streaming (linha a linha, a partir de um offset em
//! bytes) para nunca carregar um arquivo inteiro em memória.

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Um registro de consumo já normalizado, pronto para agregação.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageEvent {
    /// Momento em que a mensagem foi registrada (UTC).
    #[serde(rename = "t")]
    pub timestamp: DateTime<Utc>,
    /// Nome da pasta codificada dentro de `~/.claude/projects`.
    #[serde(rename = "p")]
    pub project_key: String,
    /// `cwd` real do projeto, quando presente na linha.
    #[serde(rename = "pp", default, skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    #[serde(rename = "s")]
    pub session_id: String,
    #[serde(rename = "m", default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(rename = "i")]
    pub input_tokens: u64,
    #[serde(rename = "o")]
    pub output_tokens: u64,
    #[serde(rename = "cc")]
    pub cache_creation_tokens: u64,
    #[serde(rename = "cr")]
    pub cache_read_tokens: u64,
    /// Chave estável para deduplicar a mesma resposta lida duas vezes
    /// (rescans, arquivos reescritos, retomada de sessão).
    #[serde(rename = "k")]
    pub dedup_key: String,
}

impl UsageEvent {
    /// Total "faturável" bruto — a soma de todos os quatro contadores.
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens + self.cache_creation_tokens + self.cache_read_tokens
    }
}

// ---------------------------------------------------------------------------
// Representação crua da linha JSONL. Todos os campos são opcionais: o formato
// do Claude Code muda entre versões e linhas desconhecidas devem ser ignoradas
// em silêncio, nunca derrubar o parse do arquivo inteiro.
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct RawLine {
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default, rename = "sessionId")]
    session_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default, rename = "requestId")]
    request_id: Option<String>,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(default)]
    message: Option<RawMessage>,
}

#[derive(Deserialize)]
struct RawMessage {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct RawUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
}

/// Converte uma linha JSONL em `UsageEvent`.
///
/// Retorna `None` para tudo que não seja uma resposta do assistente com
/// consumo real: mensagens do usuário, resumos, erros de API sintéticos e
/// linhas malformadas.
pub fn parse_line(line: &str, project_key: &str, fallback_session: &str) -> Option<UsageEvent> {
    let line = line.trim();
    if line.is_empty() || !line.starts_with('{') {
        return None;
    }

    let raw: RawLine = serde_json::from_str(line).ok()?;
    let message = raw.message?;
    let usage = message.usage?;

    let input_tokens = usage.input_tokens;
    let output_tokens = usage.output_tokens;
    let cache_creation_tokens = usage.cache_creation_input_tokens;
    let cache_read_tokens = usage.cache_read_input_tokens;

    // Respostas sintéticas (erros de autenticação, "No response requested")
    // trazem o bloco `usage` zerado. Não são consumo.
    if input_tokens == 0 && output_tokens == 0 && cache_creation_tokens == 0 && cache_read_tokens == 0
    {
        return None;
    }

    let timestamp = raw
        .timestamp
        .as_deref()
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))?;

    let session_id = raw
        .session_id
        .unwrap_or_else(|| fallback_session.to_string());

    // `message.id` identifica a resposta da API; `requestId` distingue
    // retentativas. Juntos são a chave de dedup mais confiável disponível.
    let dedup_key = match (message.id.as_deref(), raw.request_id.as_deref()) {
        (Some(id), Some(req)) => format!("{id}:{req}"),
        (Some(id), None) => id.to_string(),
        (None, Some(req)) => req.to_string(),
        (None, None) => raw
            .uuid
            .unwrap_or_else(|| format!("{session_id}:{}", timestamp.timestamp_millis())),
    };

    Some(UsageEvent {
        timestamp,
        project_key: project_key.to_string(),
        project_path: raw.cwd.filter(|c| !c.is_empty()),
        session_id,
        model: message.model.filter(|m| !m.is_empty() && m != "<synthetic>"),
        input_tokens,
        output_tokens,
        cache_creation_tokens,
        cache_read_tokens,
        dedup_key,
    })
}

/// Resultado de uma leitura incremental.
#[derive(Debug, Default)]
pub struct ScanResult {
    pub events: Vec<UsageEvent>,
    /// Offset em bytes até onde o arquivo foi consumido com segurança.
    pub new_offset: u64,
    /// `true` quando o arquivo encolheu (foi truncado/recriado) e a leitura
    /// recomeçou do zero.
    pub restarted: bool,
}

/// Lê o conteúdo novo de um JSONL a partir de `offset`.
///
/// O offset só avança em fronteiras de linha completas (`\n`). Se o Claude Code
/// estiver no meio de um append, a linha parcial fica de fora e será relida
/// inteira no próximo evento do watcher.
pub fn scan_file(path: &Path, offset: u64) -> std::io::Result<ScanResult> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();

    // Arquivo truncado ou substituído: reprocessa do início.
    let (mut start, restarted) = if len < offset { (0, true) } else { (offset, false) };
    if start > len {
        start = len;
    }

    let project_key = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let fallback_session = path
        .file_stem()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    let mut reader = BufReader::with_capacity(64 * 1024, file);
    reader.seek(SeekFrom::Start(start))?;

    let mut events = Vec::new();
    let mut consumed = start;
    let mut buf = Vec::with_capacity(8 * 1024);

    loop {
        buf.clear();
        let read = reader.read_until(b'\n', &mut buf)?;
        if read == 0 {
            break;
        }
        // Sem `\n` no fim: append em andamento. Para aqui e reprocessa depois.
        if !buf.ends_with(b"\n") {
            break;
        }
        consumed += read as u64;

        if let Ok(line) = std::str::from_utf8(&buf) {
            if let Some(event) = parse_line(line, &project_key, &fallback_session) {
                events.push(event);
            }
        }
    }

    Ok(ScanResult {
        events,
        new_offset: consumed,
        restarted,
    })
}

/// Varre `~/.claude/projects` recursivamente atrás de arquivos `*.jsonl`.
pub fn discover_jsonl_files(root: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    collect_jsonl(root, 0, &mut out);
    out.sort();
    out
}

fn collect_jsonl(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
    // As sessões vivem em `projects/<projeto>/<id>.jsonl`; um teto de
    // profundidade evita percorrer árvores inesperadas.
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => collect_jsonl(&path, depth + 1, out),
            Ok(ft) if ft.is_file() => {
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("jsonl")) {
                    out.push(path);
                }
            }
            _ => {}
        }
    }
}

/// Diretório raiz das sessões do Claude Code.
pub fn claude_projects_dir() -> Option<std::path::PathBuf> {
    // `CLAUDE_CONFIG_DIR` sobrepõe o padrão, igual ao próprio Claude Code.
    if let Ok(custom) = std::env::var("CLAUDE_CONFIG_DIR") {
        if !custom.trim().is_empty() {
            return Some(Path::new(custom.trim()).join("projects"));
        }
    }
    dirs::home_dir().map(|h| h.join(".claude").join("projects"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const ASSISTANT: &str = r#"{"parentUuid":"a","isSidechain":false,"type":"assistant","uuid":"u-1","timestamp":"2026-06-12T14:11:25.070Z","message":{"id":"msg_1","model":"claude-fable-5","role":"assistant","type":"message","usage":{"input_tokens":8861,"cache_creation_input_tokens":13907,"cache_read_input_tokens":17018,"output_tokens":2172,"service_tier":"standard"},"content":[{"type":"text","text":"oi"}]},"requestId":"req_1","userType":"external","cwd":"D:\\projetos\\example-app","sessionId":"sess-abc","version":"2.1.178"}"#;

    const SYNTHETIC: &str = r#"{"type":"assistant","uuid":"u-2","timestamp":"2026-06-16T01:41:59.172Z","message":{"id":"msg_2","model":"<synthetic>","role":"assistant","usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}},"requestId":"req_2","isApiErrorMessage":true,"cwd":"d:\\projetos\\widget-app","sessionId":"sess-abc"}"#;

    const USER: &str = r#"{"type":"user","uuid":"u-3","timestamp":"2026-06-12T14:10:00.000Z","message":{"role":"user","content":"oi"},"sessionId":"sess-abc","cwd":"D:\\projetos\\example-app"}"#;

    #[test]
    fn parses_assistant_usage() {
        let ev = parse_line(ASSISTANT, "D--projetos-example-app", "fallback").unwrap();
        assert_eq!(ev.input_tokens, 8861);
        assert_eq!(ev.output_tokens, 2172);
        assert_eq!(ev.cache_creation_tokens, 13907);
        assert_eq!(ev.cache_read_tokens, 17018);
        assert_eq!(ev.total_tokens(), 8861 + 2172 + 13907 + 17018);
        assert_eq!(ev.session_id, "sess-abc");
        assert_eq!(ev.project_key, "D--projetos-example-app");
        assert_eq!(ev.project_path.as_deref(), Some("D:\\projetos\\example-app"));
        assert_eq!(ev.model.as_deref(), Some("claude-fable-5"));
        assert_eq!(ev.dedup_key, "msg_1:req_1");
    }

    #[test]
    fn skips_non_usage_lines() {
        assert!(parse_line(USER, "proj", "f").is_none());
        assert!(parse_line(SYNTHETIC, "proj", "f").is_none());
        assert!(parse_line("", "proj", "f").is_none());
        assert!(parse_line("not json", "proj", "f").is_none());
        assert!(parse_line("{\"broken\": ", "proj", "f").is_none());
    }

    #[test]
    fn falls_back_to_file_stem_when_session_id_missing() {
        let line = r#"{"type":"assistant","timestamp":"2026-06-12T14:11:25.070Z","message":{"id":"m","usage":{"output_tokens":10}}}"#;
        let ev = parse_line(line, "proj", "session-from-filename").unwrap();
        assert_eq!(ev.session_id, "session-from-filename");
        assert_eq!(ev.output_tokens, 10);
        assert_eq!(ev.input_tokens, 0);
    }

    fn write_jsonl(dir: &Path, name: &str, lines: &[&str]) -> std::path::PathBuf {
        let path = dir.join(name);
        let mut f = File::create(&path).unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
        path
    }

    #[test]
    fn scan_reads_incrementally() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("D--projetos-example-app");
        std::fs::create_dir_all(&proj).unwrap();
        let path = write_jsonl(&proj, "sess-abc.jsonl", &[USER, ASSISTANT]);

        let first = scan_file(&path, 0).unwrap();
        assert_eq!(first.events.len(), 1);
        assert!(!first.restarted);
        assert!(first.new_offset > 0);

        // Nada novo: nenhum evento, offset estável.
        let second = scan_file(&path, first.new_offset).unwrap();
        assert!(second.events.is_empty());
        assert_eq!(second.new_offset, first.new_offset);

        // Append de uma nova resposta: só ela é lida.
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "{}", ASSISTANT.replace("msg_1", "msg_9").replace("req_1", "req_9")).unwrap();
        drop(f);

        let third = scan_file(&path, second.new_offset).unwrap();
        assert_eq!(third.events.len(), 1);
        assert_eq!(third.events[0].dedup_key, "msg_9:req_9");
    }

    #[test]
    fn scan_ignores_trailing_partial_line() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sess.jsonl");
        {
            let mut f = File::create(&path).unwrap();
            writeln!(f, "{ASSISTANT}").unwrap();
            // Linha parcial, sem `\n` — append em andamento.
            write!(f, "{}", &ASSISTANT[..40]).unwrap();
        }

        let res = scan_file(&path, 0).unwrap();
        assert_eq!(res.events.len(), 1);
        assert_eq!(res.new_offset, (ASSISTANT.len() + 1) as u64);

        // Completando a linha, ela é lida inteira a partir do offset anterior.
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            write!(f, "{}", &ASSISTANT[40..]).unwrap();
            writeln!(f).unwrap();
        }
        let res2 = scan_file(&path, res.new_offset).unwrap();
        assert_eq!(res2.events.len(), 1);
    }

    #[test]
    fn scan_detects_truncation() {
        let tmp = tempfile::tempdir().unwrap();
        let path = write_jsonl(tmp.path(), "sess.jsonl", &[ASSISTANT, ASSISTANT]);
        let full = scan_file(&path, 0).unwrap();
        assert_eq!(full.events.len(), 2);

        write_jsonl(tmp.path(), "sess.jsonl", &[ASSISTANT]);
        let after = scan_file(&path, full.new_offset).unwrap();
        assert!(after.restarted);
        assert_eq!(after.events.len(), 1);
    }

    #[test]
    fn discovers_jsonl_recursively() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("proj-a");
        let b = tmp.path().join("proj-b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        write_jsonl(&a, "s1.jsonl", &[ASSISTANT]);
        write_jsonl(&b, "s2.jsonl", &[ASSISTANT]);
        std::fs::write(a.join("ignore.txt"), "x").unwrap();

        let found = discover_jsonl_files(tmp.path());
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|p| p.extension().unwrap() == "jsonl"));
    }
}
