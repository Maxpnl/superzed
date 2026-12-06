//! Storico di una chat claude letto dal transcript (JSONL), per le chat addormentate.
use serde_json::Value;
use std::{
    io::{BufRead as _, Read as _, Seek as _, SeekFrom},
    path::Path,
    time::SystemTime,
};

/// Quanti byte in coda al transcript si leggono.
pub const TAIL_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_MESSAGES: usize = 300;
pub const MAX_CHARS: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    /// Uno strumento usato da claude: il testo e' il suo nome.
    Tool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptMessage {
    pub role: Role,
    pub text: String,
}

fn truncated(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// Messaggi visibili del transcript, gli ultimi `max_messages`. Righe malformate, meta,
/// sidechain (subagent), risultati degli strumenti e thinking si saltano.
pub fn transcript_messages(jsonl: &str, max_messages: usize, max_chars: usize) -> Vec<TranscriptMessage> {
    let mut messages = Vec::new();
    for line in jsonl.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let flag = |name: &str| entry.get(name).and_then(Value::as_bool).unwrap_or(false);
        if flag("isMeta") || flag("isSidechain") {
            continue;
        }
        let role = match entry.get("type").and_then(Value::as_str) {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => continue,
        };
        let mut push = |role: Role, text: &str| {
            let text = text.trim();
            if !text.is_empty() {
                messages.push(TranscriptMessage { role, text: truncated(text, max_chars) });
            }
        };
        match entry.pointer("/message/content") {
            Some(Value::String(text)) => push(role, text),
            Some(Value::Array(blocks)) => {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => push(role, block.get("text").and_then(Value::as_str).unwrap_or("")),
                        Some("tool_use") if role == Role::Assistant => {
                            push(Role::Tool, block.get("name").and_then(Value::as_str).unwrap_or(""))
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let skip = messages.len().saturating_sub(max_messages);
    messages.drain(..skip);
    messages
}

/// Ultimi `max` byte del file, a partire da una riga intera (UTF-8 con sostituzioni).
pub fn read_tail(path: &Path, max: u64) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    // tagliato a meta' riga: si riparte dalla riga dopo
    if start > 0
        && let Some(newline) = bytes.iter().position(|b| *b == b'\n')
    {
        bytes.drain(..=newline);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Titolo di una chat: `custom` (rinomina a mano) vince su `ai` (generato da claude); in
/// entrambi vale l'ultima riga, perche' claude riscrive il titolo man mano.
#[derive(Default)]
struct TitleScan {
    custom: Option<String>,
    ai: Option<String>,
}

impl TitleScan {
    fn feed(&mut self, line: &str) {
        // serde_json solo sulle righe candidate: i transcript sono di diversi MB
        if !line.contains("\"ai-title\"") && !line.contains("\"custom-title\"") {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let (slot, key) = match entry.get("type").and_then(Value::as_str) {
            Some("ai-title") => (&mut self.ai, "aiTitle"),
            Some("custom-title") => (&mut self.custom, "customTitle"),
            _ => return,
        };
        let title = entry.get(key).and_then(Value::as_str).map(str::trim).filter(|title| !title.is_empty());
        if let Some(title) = title {
            *slot = Some(title.to_string());
        }
    }

    fn finish(self) -> Option<String> {
        self.custom.or(self.ai)
    }
}

/// Titolo della chat dalle righe `custom-title` / `ai-title`; `None` se non ce ne sono.
pub fn transcript_title(jsonl: &str) -> Option<String> {
    let mut scan = TitleScan::default();
    for line in jsonl.lines() {
        scan.feed(line);
    }
    scan.finish()
}

fn read_title(path: &Path) -> std::io::Result<Option<String>> {
    let mut reader = std::io::BufReader::new(std::fs::File::open(path)?);
    let mut scan = TitleScan::default();
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        // byte e non `lines()`: una riga non UTF-8 non deve fermare la ricerca
        if reader.read_until(b'\n', &mut buffer)? == 0 {
            break;
        }
        scan.feed(&String::from_utf8_lossy(&buffer));
    }
    Ok(scan.finish())
}

/// Cio' che serve a una chat ferma: titolo, storico e data dell'ultima attivita'.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptInfo {
    pub title: Option<String>,
    pub messages: Vec<TranscriptMessage>,
    pub modified: Option<SystemTime>,
}

/// Il titolo si cerca in tutto il file (claude lo scrive presto), lo storico solo in coda.
/// Se il file non si legge il risultato e' vuoto.
pub fn load_transcript_info(path: &Path) -> TranscriptInfo {
    let messages = match read_tail(path, TAIL_BYTES) {
        Ok(text) => transcript_messages(&text, MAX_MESSAGES, MAX_CHARS),
        Err(error) => {
            log::warn!("superzed: transcript {}: {error}", path.display());
            return TranscriptInfo::default();
        }
    };
    let title = read_title(path).unwrap_or_else(|error| {
        log::warn!("superzed: titolo del transcript {}: {error}", path.display());
        None
    });
    let modified = std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok();
    TranscriptInfo { title, messages, modified }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(value: Value) -> String {
        format!("{value}\n")
    }

    fn msg(role: Role, text: &str) -> TranscriptMessage {
        TranscriptMessage { role, text: text.into() }
    }

    #[test]
    fn keeps_user_text_assistant_text_and_tool_names() {
        let jsonl = [
            line(json!({"type": "user", "message": {"content": "hello"}})),
            line(json!({"type": "assistant", "message": {"content": [
                {"type": "thinking", "thinking": "hm"},
                {"type": "text", "text": "hi alice"},
                {"type": "tool_use", "name": "Read", "input": {}},
            ]}})),
            line(json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "x"}]}})),
            line(json!({"type": "user", "message": {"content": [{"type": "text", "text": "thanks"}]}})),
            line(json!({"type": "summary", "summary": "s"})),
        ]
        .concat();
        assert_eq!(
            transcript_messages(&jsonl, 10, 100),
            vec![msg(Role::User, "hello"), msg(Role::Assistant, "hi alice"), msg(Role::Tool, "Read"), msg(Role::User, "thanks")]
        );
    }

    #[test]
    fn skips_meta_sidechain_empty_and_malformed() {
        let jsonl = [
            line(json!({"type": "user", "isMeta": true, "message": {"content": "meta"}})),
            line(json!({"type": "assistant", "isSidechain": true, "message": {"content": "sub"}})),
            "not json\n".to_string(),
            line(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "  "}]}})),
            line(json!({"type": "user"})),
            line(json!({"type": "user", "message": {"content": "ok"}})),
        ]
        .concat();
        assert_eq!(transcript_messages(&jsonl, 10, 100), vec![msg(Role::User, "ok")]);
    }

    #[test]
    fn keeps_the_last_messages_and_truncates_long_ones() {
        let jsonl: String = (0..5).map(|i| line(json!({"type": "user", "message": {"content": format!("m{i}")}}))).collect();
        assert_eq!(transcript_messages(&jsonl, 2, 100), vec![msg(Role::User, "m3"), msg(Role::User, "m4")]);
        let long = line(json!({"type": "user", "message": {"content": "àèìòùabc"}}));
        assert_eq!(transcript_messages(&long, 10, 5), vec![msg(Role::User, "àèìòù…")]);
    }

    #[test]
    fn tail_starts_on_a_whole_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let lines: String = (0..100).map(|i| format!("{{\"n\":{i}}}\n")).collect();
        std::fs::write(&path, &lines).unwrap();
        assert_eq!(read_tail(&path, 10_000).unwrap(), lines);
        let tail = read_tail(&path, 30).unwrap();
        assert!(tail.starts_with("{\"n\":") && tail.ends_with("{\"n\":99}\n") && tail.len() <= 30, "{tail:?}");
    }

    #[test]
    fn title_is_the_last_one_and_custom_beats_ai() {
        let ai = |title: &str| line(json!({"type": "ai-title", "aiTitle": title}));
        let first = [ai("Import utenti"), ai("Import utenti acme")].concat();
        assert_eq!(transcript_title(&first).as_deref(), Some("Import utenti acme"));
        let custom = line(json!({"type": "custom-title", "customTitle": "alice crm"}));
        let mixed = [ai("Import utenti"), custom, ai("Import utenti acme")].concat();
        assert_eq!(transcript_title(&mixed).as_deref(), Some("alice crm"));
    }

    #[test]
    fn no_title_or_blank_title_is_none() {
        assert_eq!(transcript_title(&line(json!({"type": "user", "message": {"content": "x"}}))), None);
        assert_eq!(transcript_title(&line(json!({"type": "ai-title", "aiTitle": "   "}))), None);
        assert_eq!(transcript_title(""), None);
    }

    #[test]
    fn info_finds_a_title_beyond_the_tail_and_the_modification_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let mut text = line(json!({"type": "ai-title", "aiTitle": "acme import"}));
        text.push_str(&line(json!({"type": "user", "message": {"content": "first"}})));
        let filler = line(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "x".repeat(1000)}]}}));
        text.push_str(&filler.repeat(2500));
        text.push_str(&line(json!({"type": "user", "message": {"content": "last"}})));
        assert!(text.len() as u64 > TAIL_BYTES);
        std::fs::write(&path, &text).unwrap();
        let info = load_transcript_info(&path);
        assert_eq!(info.title.as_deref(), Some("acme import"));
        assert_eq!(info.messages.last(), Some(&msg(Role::User, "last")));
        assert!(info.messages.iter().all(|m| m.text != "first"), "lo storico viene dalla coda");
        assert!(info.modified.is_some());

        let missing = load_transcript_info(&dir.path().join("missing.jsonl"));
        assert_eq!(missing, TranscriptInfo::default());
    }
}
