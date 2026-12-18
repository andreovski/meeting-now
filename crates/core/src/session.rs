//! A pasta de uma reunião. Tudo fica no disco do usuário:
//!
//! ```text
//! <raiz>/2026-12-18_1430-daily-do-time/
//!   meta.json          título, modo, status, horários
//!   segments.jsonl     trechos transcritos, um por linha (gravado durante a reunião)
//!   transcript.md      a transcrição que o Claude lê
//!   audio/voce.wav     microfone      (opcional)
//!   audio/outros.wav   áudio do sistema (opcional)
//!   frames/            prints que mudaram + index.md
//!   report.json        o relatório no formato do schema
//!   report.md          o mesmo relatório em Markdown
//! ```

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write as _};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::transcript::{Segment, render_markdown};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Recording,
    Transcribing,
    Reporting,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub mode: String,
    pub status: Status,
    pub started_at: DateTime<Local>,
    pub ended_at: Option<DateTime<Local>>,
    /// Sessão do Claude Code que gerou o relatório; permite `--resume` no chat depois.
    pub claude_session_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub dir: PathBuf,
    pub meta: SessionMeta,
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'ã' | 'â' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'õ' | 'ô' => 'o',
            'ú' | 'ü' => 'u',
            'ç' => 'c',
            c if c.is_ascii_alphanumeric() => c,
            _ => '-',
        };
        if c == '-' && (out.is_empty() || out.ends_with('-')) {
            continue;
        }
        out.push(c);
    }
    let out = out.trim_end_matches('-');
    out.chars().take(40).collect::<String>().trim_end_matches('-').to_string()
}

impl Session {
    pub fn create(root: &Path, title: &str, mode: &str) -> std::io::Result<Self> {
        let now = Local::now();
        let title = if title.trim().is_empty() { "Reunião".to_string() } else { title.trim().to_string() };
        let base = format!("{}-{}", now.format("%Y-%m-%d_%H%M"), slug(&title));
        let mut id = base.clone();
        let mut n = 2;
        while root.join(&id).exists() {
            id = format!("{base}-{n}");
            n += 1;
        }
        let dir = root.join(&id);
        fs::create_dir_all(dir.join("audio"))?;
        fs::create_dir_all(dir.join("frames"))?;
        let session = Self {
            dir,
            meta: SessionMeta {
                id,
                title,
                mode: mode.to_string(),
                status: Status::Recording,
                started_at: now,
                ended_at: None,
                claude_session_id: None,
                error: None,
            },
        };
        session.save_meta()?;
        Ok(session)
    }

    pub fn open(dir: &Path) -> std::io::Result<Self> {
        let raw = fs::read_to_string(dir.join("meta.json"))?;
        let meta = serde_json::from_str(&raw).map_err(std::io::Error::other)?;
        Ok(Self { dir: dir.to_path_buf(), meta })
    }

    /// Todas as sessões da raiz, da mais recente para a mais antiga.
    pub fn list(root: &Path) -> Vec<Session> {
        let Ok(entries) = fs::read_dir(root) else { return vec![] };
        let mut out: Vec<Session> =
            entries.flatten().filter_map(|e| Session::open(&e.path()).ok()).collect();
        out.sort_by(|a, b| b.meta.started_at.cmp(&a.meta.started_at));
        out
    }

    pub fn save_meta(&self) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(&self.meta).map_err(std::io::Error::other)?;
        let tmp = self.dir.join("meta.json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(tmp, self.dir.join("meta.json"))
    }

    pub fn set_status(&mut self, status: Status) -> std::io::Result<()> {
        self.meta.status = status;
        self.save_meta()
    }

    pub fn fail(&mut self, error: impl Into<String>) -> std::io::Result<()> {
        self.meta.error = Some(error.into());
        self.set_status(Status::Failed)
    }

    /// Acrescenta trechos ao `segments.jsonl`. Gravar durante a reunião evita perder tudo se o app cair.
    pub fn append_segments(&self, segments: &[Segment]) -> std::io::Result<()> {
        let mut f =
            OpenOptions::new().create(true).append(true).open(self.dir.join("segments.jsonl"))?;
        for s in segments {
            writeln!(f, "{}", serde_json::to_string(s).map_err(std::io::Error::other)?)?;
        }
        Ok(())
    }

    pub fn segments(&self) -> Vec<Segment> {
        let Ok(f) = fs::File::open(self.dir.join("segments.jsonl")) else { return vec![] };
        BufReader::new(f)
            .lines()
            .map_while(Result::ok)
            .filter_map(|l| serde_json::from_str(&l).ok())
            .collect()
    }

    /// Reescreve o `transcript.md` a partir dos trechos gravados.
    pub fn write_transcript(&self) -> std::io::Result<PathBuf> {
        let path = self.dir.join("transcript.md");
        fs::write(&path, render_markdown(&self.meta.title, &self.segments()))?;
        Ok(path)
    }

    pub fn write_report(&self, report: &Value, markdown: &str) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(report).map_err(std::io::Error::other)?;
        fs::write(self.dir.join("report.json"), json)?;
        fs::write(self.dir.join("report.md"), markdown)
    }

    pub fn report(&self) -> Option<Value> {
        let raw = fs::read_to_string(self.dir.join("report.json")).ok()?;
        serde_json::from_str(&raw).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Speaker;

    #[test]
    fn slug_strips_accents_and_symbols() {
        assert_eq!(slug("Reunião de Decisões: Q1/2027!"), "reuniao-de-decisoes-q1-2027");
        assert_eq!(slug("  "), "");
    }

    #[test]
    fn create_persist_and_list() {
        let root = tempfile::tempdir().unwrap();
        let mut a = Session::create(root.path(), "Daily", "daily").unwrap();
        let b = Session::create(root.path(), "Daily", "daily").unwrap();
        assert_ne!(a.meta.id, b.meta.id, "mesmo minuto e título não podem colidir");
        assert!(a.dir.join("frames").is_dir());

        a.append_segments(&[Segment { start_ms: 0, end_ms: 900, speaker: Speaker::Voce, text: "Bom dia".into() }])
            .unwrap();
        a.append_segments(&[Segment { start_ms: 1000, end_ms: 2000, speaker: Speaker::Outros, text: "Oi".into() }])
            .unwrap();
        assert_eq!(a.segments().len(), 2);
        let t = fs::read_to_string(a.write_transcript().unwrap()).unwrap();
        assert!(t.contains("[00:00:01] Outros: Oi"));

        a.set_status(Status::Done).unwrap();
        let reopened = Session::open(&a.dir).unwrap();
        assert_eq!(reopened.meta.status, Status::Done);
        assert_eq!(Session::list(root.path()).len(), 2);
    }
}

/// A hora local, para quem marca o fim da gravação.
pub fn now() -> DateTime<Local> {
    Local::now()
}
