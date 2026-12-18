//! Núcleo do Meeting Now, sem nada de interface nem de captura nativa.
//!
//! - [`session`]: a pasta de uma reunião (`meta.json`, `transcript.md`, `frames/`, `report.json`).
//! - [`modes`]: os modos de relatório (prompt + o schema comum).
//! - [`claude`]: chama o Claude Code instalado na máquina com `claude -p`, usando a assinatura.
//! - [`audio`]: mistura para mono, reamostra para 16 kHz e grava WAV.
//! - [`frames`]: decide se um print da tela mudou o bastante para ser guardado.
//! - [`transcript`]: os trechos transcritos e o `transcript.md`.

pub mod audio;
pub mod claude;
pub mod frames;
pub mod modes;
pub mod session;
pub mod transcript;

pub use claude::{ClaudeCode, ClaudeError, ClaudeStatus, ReportRun};
pub use modes::{Mode, all_modes, find_mode};
pub use session::{Session, SessionMeta};
pub use transcript::{Segment, Speaker};
