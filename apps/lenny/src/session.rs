use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::types::{Message, Role};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum SessionRecord {
    Meta {
        id: String,
        created_at: DateTime<Utc>,
        model: String,
    },
    Message {
        timestamp: DateTime<Utc>,
        message: Message,
    },
}

#[derive(Debug, Clone)]
pub struct SessionSummary {
    pub id: String,
    pub updated_at: DateTime<Utc>,
    pub message_count: usize,
    pub preview: String,
}

#[derive(Debug)]
pub struct Session {
    pub id: String,
    pub path: PathBuf,
    pub messages: Vec<Message>,
}

impl Session {
    pub fn create(sessions_dir: &Path, model: &str) -> Result<Self> {
        fs::create_dir_all(sessions_dir)
            .with_context(|| format!("failed to create {}", sessions_dir.display()))?;

        let now = Utc::now();
        let short_id = &Uuid::new_v4().simple().to_string()[..8];
        let id = format!("{}-{}", now.format("%Y%m%d-%H%M%S"), short_id);
        let path = sessions_dir.join(format!("{id}.jsonl"));

        let session = Self {
            id: id.clone(),
            path,
            messages: Vec::new(),
        };

        let meta = SessionRecord::Meta {
            id,
            created_at: now,
            model: model.to_string(),
        };
        session.append_record(&meta)?;
        Ok(session)
    }

    pub fn load(sessions_dir: &Path, id_or_latest: &str) -> Result<Self> {
        let path = if id_or_latest == "latest" {
            let summaries = Self::list(sessions_dir)?;
            let latest = summaries
                .first()
                .context("no saved sessions found to resume")?;
            sessions_dir.join(format!("{}.jsonl", latest.id))
        } else {
            resolve_session_path(sessions_dir, id_or_latest)?
        };

        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        let file =
            File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
        let reader = BufReader::new(file);

        let fallback_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();

        let mut id = fallback_id;
        let mut messages = Vec::new();

        for (idx, line) in reader.lines().enumerate() {
            let line = line.with_context(|| format!("failed reading line {}", idx + 1))?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let record: SessionRecord = serde_json::from_str(trimmed).with_context(|| {
                format!(
                    "failed parsing JSONL record at {}:{}",
                    path.display(),
                    idx + 1
                )
            })?;
            match record {
                SessionRecord::Meta { id: meta_id, .. } => id = meta_id,
                SessionRecord::Message { message, .. } => messages.push(message),
            }
        }

        Ok(Self {
            id,
            path: path.to_path_buf(),
            messages,
        })
    }

    pub fn append_message(&mut self, message: Message) -> Result<()> {
        let record = SessionRecord::Message {
            timestamp: Utc::now(),
            message: message.clone(),
        };
        self.append_record(&record)?;
        self.messages.push(message);
        Ok(())
    }

    pub fn list(sessions_dir: &Path) -> Result<Vec<SessionSummary>> {
        if !sessions_dir.exists() {
            return Ok(Vec::new());
        }

        let mut summaries = Vec::new();
        for entry in fs::read_dir(sessions_dir)
            .with_context(|| format!("failed to read {}", sessions_dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            if let Ok(summary) = summarize_session(&path) {
                summaries.push(summary);
            }
        }

        summaries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(summaries)
    }

    fn append_record(&self, record: &SessionRecord) -> Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(|| format!("failed to open {}", self.path.display()))?;
        let line = serde_json::to_string(record)?;
        writeln!(file, "{line}")?;
        file.flush()?;
        Ok(())
    }
}

fn resolve_session_path(sessions_dir: &Path, query: &str) -> Result<PathBuf> {
    let exact = sessions_dir.join(format!("{query}.jsonl"));
    if exact.exists() {
        return Ok(exact);
    }

    if !sessions_dir.exists() {
        bail!("session '{query}' not found");
    }

    let mut matches = Vec::new();
    for entry in fs::read_dir(sessions_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && stem.starts_with(query)
        {
            matches.push(path);
        }
    }

    match matches.len() {
        0 => bail!("session '{query}' not found"),
        1 => Ok(matches.remove(0)),
        _ => bail!(
            "session prefix '{query}' is ambiguous ({} matches)",
            matches.len()
        ),
    }
}

fn summarize_session(path: &Path) -> Result<SessionSummary> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    let modified: DateTime<Utc> = metadata
        .modified()
        .map(DateTime::<Utc>::from)
        .unwrap_or_else(|_| Utc::now());

    let reader = BufReader::new(file);
    let mut id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string();
    let mut message_count = 0usize;
    let mut preview = String::new();
    let mut last_ts = modified;

    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(record) = serde_json::from_str::<SessionRecord>(trimmed) {
            match record {
                SessionRecord::Meta {
                    id: meta_id,
                    created_at,
                    ..
                } => {
                    id = meta_id;
                    last_ts = created_at;
                }
                SessionRecord::Message { timestamp, message } => {
                    message_count += 1;
                    last_ts = timestamp;
                    if preview.is_empty()
                        && message.role == Role::User
                        && let Some(content) = message.content
                    {
                        preview = truncate_preview(&content, 60);
                    }
                }
            }
        }
    }

    if preview.is_empty() {
        preview = "(empty)".to_string();
    }

    Ok(SessionSummary {
        id,
        updated_at: last_ts,
        message_count,
        preview,
    })
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let single_line: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let mut chars = single_line.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}...")
    } else {
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn creates_appends_and_reloads_session_jsonl() {
        let dir = TempDir::new().unwrap();
        let mut session = Session::create(dir.path(), "gpt-4o-mini").unwrap();
        let id = session.id.clone();

        session.append_message(Message::user("hello lenny")).unwrap();
        session
            .append_message(Message::assistant(Some("hi there".to_string()), vec![]))
            .unwrap();

        let loaded = Session::load(dir.path(), &id).unwrap();
        assert_eq!(loaded.id, id);
        assert_eq!(loaded.messages.len(), 2);
        assert_eq!(loaded.messages[0].content.as_deref(), Some("hello lenny"));
        assert_eq!(loaded.messages[1].content.as_deref(), Some("hi there"));

        let latest = Session::load(dir.path(), "latest").unwrap();
        assert_eq!(latest.id, id);

        let list = Session::list(dir.path()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].message_count, 2);
        assert_eq!(list[0].preview, "hello lenny");
    }
}
