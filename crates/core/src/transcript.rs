use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

/// Quem falou. Microfone e áudio do sistema chegam em faixas separadas, então dá para separar
/// "você" de "os outros" sem identificação de falantes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    Voce,
    Outros,
}

impl Speaker {
    pub fn label(self) -> &'static str {
        match self {
            Speaker::Voce => "Você",
            Speaker::Outros => "Outros",
        }
    }
}

/// Um trecho transcrito, com o tempo desde o início da gravação.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: Speaker,
    pub text: String,
}

/// `[hh:mm:ss]` a partir de milissegundos.
pub fn timestamp(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// O `transcript.md` que o Claude lê: os trechos em ordem de tempo, um por linha.
pub fn render_markdown(title: &str, segments: &[Segment]) -> String {
    let mut sorted: Vec<&Segment> = segments.iter().filter(|s| !s.text.trim().is_empty()).collect();
    sorted.sort_by_key(|s| (s.start_ms, s.speaker == Speaker::Outros));
    let mut out = format!("# Transcrição: {title}\n\n");
    for seg in sorted {
        let _ = writeln!(
            out,
            "[{}] {}: {}",
            timestamp(seg.start_ms),
            seg.speaker.label(),
            seg.text.trim()
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_formats_hours() {
        assert_eq!(timestamp(0), "00:00:00");
        assert_eq!(timestamp(61_500), "00:01:01");
        assert_eq!(timestamp(3_723_000), "01:02:03");
    }

    #[test]
    fn markdown_sorts_by_time_and_skips_blank() {
        let segs = vec![
            Segment { start_ms: 5000, end_ms: 6000, speaker: Speaker::Outros, text: " Depois ".into() },
            Segment { start_ms: 1000, end_ms: 2000, speaker: Speaker::Voce, text: "Antes".into() },
            Segment { start_ms: 3000, end_ms: 4000, speaker: Speaker::Voce, text: "   ".into() },
        ];
        let md = render_markdown("Daily", &segs);
        assert_eq!(
            md,
            "# Transcrição: Daily\n\n[00:00:01] Você: Antes\n[00:00:05] Outros: Depois\n"
        );
    }
}
