//! Transcrição local com whisper.cpp, em português.
//!
//! O áudio de cada faixa (você / os outros) é juntado em janelas de ~20 s e transcrito quando a
//! janela fecha. Janelas de silêncio são puladas sem chamar o modelo.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use meeting_core::audio::{AudioChunk, WHISPER_RATE, WavSink, WindowBuffer, rms, to_whisper_format};
use meeting_core::transcript::{Segment, Speaker};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

#[derive(Debug, thiserror::Error)]
pub enum TranscribeError {
    #[error("modelo do Whisper não encontrado em {0}")]
    ModelMissing(PathBuf),
    #[error("erro do Whisper: {0}")]
    Whisper(#[from] whisper_rs::WhisperError),
    #[error("erro ao baixar o modelo: {0}")]
    Download(String),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("erro ao gravar o áudio: {0}")]
    Wav(#[from] hound::Error),
}

/// Modelos sugeridos. O `small` roda bem em CPU durante a reunião; o `large-v3-turbo` é melhor
/// para reprocessar depois.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    Base,
    Small,
    LargeV3TurboQ5,
}

impl Model {
    pub fn file_name(self) -> &'static str {
        match self {
            Model::Base => "ggml-base.bin",
            Model::Small => "ggml-small.bin",
            Model::LargeV3TurboQ5 => "ggml-large-v3-turbo-q5_0.bin",
        }
    }

    pub fn url(self) -> String {
        format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{}",
            self.file_name()
        )
    }

    pub fn path_in(self, models_dir: &Path) -> PathBuf {
        models_dir.join(self.file_name())
    }
}

/// Baixa o modelo para `models_dir`, se ainda não estiver lá. Grava num `.part` e renomeia no fim.
pub fn ensure_model(model: Model, models_dir: &Path) -> Result<PathBuf, TranscribeError> {
    let path = model.path_in(models_dir);
    if path.is_file() {
        return Ok(path);
    }
    std::fs::create_dir_all(models_dir)?;
    let part = path.with_extension("part");
    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build(),
    );
    let mut response = agent
        .get(&model.url())
        .call()
        .map_err(|e| TranscribeError::Download(e.to_string()))?;
    let mut reader = response.body_mut().as_reader();
    let mut file = File::create(&part)?;
    io::copy(&mut reader, &mut file)?;
    file.sync_all()?;
    std::fs::rename(&part, &path)?;
    Ok(path)
}

pub struct Transcriber {
    ctx: WhisperContext,
    /// Palavras que o modelo deve preferir (nomes do time, termos técnicos).
    pub vocabulary: String,
}

impl Transcriber {
    pub fn load(model_path: &Path) -> Result<Self, TranscribeError> {
        if !model_path.is_file() {
            return Err(TranscribeError::ModelMissing(model_path.to_path_buf()));
        }
        whisper_rs::install_logging_hooks();
        let ctx = WhisperContext::new_with_params(model_path, WhisperContextParameters::default())?;
        Ok(Self { ctx, vocabulary: String::new() })
    }

    /// Transcreve 16 kHz mono. `offset_ms` é onde a janela começa na reunião.
    pub fn transcribe(
        &self,
        samples: &[f32],
        offset_ms: u64,
        speaker: Speaker,
    ) -> Result<Vec<Segment>, TranscribeError> {
        let mut state = self.ctx.create_state()?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("pt"));
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
        params.set_n_threads(threads as i32);
        params.set_no_context(true);
        params.set_suppress_blank(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        if !self.vocabulary.is_empty() {
            params.set_initial_prompt(&self.vocabulary);
        }
        state.full(params, samples)?;

        let mut out = Vec::new();
        for seg in state.as_iter() {
            if seg.no_speech_probability() > 0.6 {
                continue;
            }
            let text = seg.to_str_lossy()?.trim().to_string();
            if text.is_empty() || is_hallucination(&text) {
                continue;
            }
            // Os tempos do Whisper vêm em centésimos de segundo.
            out.push(Segment {
                start_ms: offset_ms + seg.start_timestamp().max(0) as u64 * 10,
                end_ms: offset_ms + seg.end_timestamp().max(0) as u64 * 10,
                speaker,
                text,
            });
        }
        Ok(out)
    }
}

/// Frases que o Whisper costuma inventar em trechos de silêncio ou música.
pub fn is_hallucination(text: &str) -> bool {
    let t = text.to_lowercase();
    let t = t.trim_matches(|c: char| !c.is_alphanumeric());
    const KNOWN: [&str; 6] = [
        "legendas pela comunidade amara.org",
        "obrigado por assistir",
        "inscreva-se no canal",
        "legenda adriana zanotto",
        "música",
        "aplausos",
    ];
    t.is_empty() || KNOWN.iter().any(|k| t.contains(k))
}

/// Junta o áudio das duas faixas, grava os WAV e transcreve cada janela fechada.
pub struct Pipeline {
    tracks: [Track; 2],
    /// Tamanho da janela de transcrição.
    pub window_ms: u64,
    /// Abaixo disso a janela é tratada como silêncio.
    pub silence_rms: f32,
}

struct Track {
    speaker: Speaker,
    buffer: WindowBuffer,
    wav: Option<WavSink>,
}

/// Uma janela pronta para o Whisper.
pub struct Window {
    pub speaker: Speaker,
    pub start_ms: u64,
    pub samples: Vec<f32>,
}

impl Pipeline {
    /// `audio_dir`: onde gravar `voce.wav` e `outros.wav`; `None` não grava áudio.
    pub fn new(audio_dir: Option<&Path>) -> Result<Self, TranscribeError> {
        let wav = |name: &str| -> Result<Option<WavSink>, TranscribeError> {
            Ok(match audio_dir {
                Some(dir) => Some(WavSink::create(&dir.join(name))?),
                None => None,
            })
        };
        Ok(Self {
            tracks: [
                Track { speaker: Speaker::Voce, buffer: WindowBuffer::default(), wav: wav("voce.wav")? },
                Track { speaker: Speaker::Outros, buffer: WindowBuffer::default(), wav: wav("outros.wav")? },
            ],
            window_ms: 20_000,
            silence_rms: 0.004,
        })
    }

    pub fn push(&mut self, speaker: Speaker, chunk: &AudioChunk) -> Result<(), TranscribeError> {
        let samples = to_whisper_format(chunk);
        let track = &mut self.tracks[if speaker == Speaker::Voce { 0 } else { 1 }];
        if let Some(wav) = &mut track.wav {
            wav.write(&samples)?;
        }
        track.buffer.push(&samples);
        Ok(())
    }

    /// As janelas que já fecharam (ou todas, com `force`, no fim da gravação). Silêncio fica de fora.
    pub fn ready_windows(&mut self, force: bool) -> Vec<Window> {
        let mut out = Vec::new();
        for t in &mut self.tracks {
            if let Some((start_ms, samples)) = t.buffer.take(self.window_ms, force) {
                // Menos de meio segundo no fim não vale a chamada.
                if samples.len() < WHISPER_RATE as usize / 2 || rms(&samples) < self.silence_rms {
                    continue;
                }
                out.push(Window { speaker: t.speaker, start_ms, samples });
            }
        }
        out
    }

    pub fn finish(self) -> Result<(), TranscribeError> {
        for t in self.tracks {
            if let Some(wav) = t.wav {
                wav.finish()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hallucinations_are_filtered() {
        assert!(is_hallucination("Legendas pela comunidade Amara.org"));
        assert!(is_hallucination("[Música]"));
        assert!(is_hallucination("..."));
        assert!(!is_hallucination("Vamos subir o deploy na sexta."));
    }

    #[test]
    fn pipeline_skips_silence_and_keeps_offsets() {
        let mut p = Pipeline::new(None).unwrap();
        p.window_ms = 1_000;
        let tone: Vec<f32> = (0..96_000).map(|i| ((i as f32) * 0.05).sin() * 0.3).collect();
        let silence = vec![0.0f32; 96_000];
        // 1 s de 48 kHz estéreo = 96 000 amostras.
        p.push(Speaker::Voce, &AudioChunk { samples: tone.clone(), sample_rate: 48_000, channels: 2 }).unwrap();
        p.push(Speaker::Outros, &AudioChunk { samples: silence, sample_rate: 48_000, channels: 2 }).unwrap();
        let w = p.ready_windows(false);
        assert_eq!(w.len(), 1, "a faixa em silêncio não vira janela");
        assert_eq!((w[0].speaker, w[0].start_ms, w[0].samples.len()), (Speaker::Voce, 0, 16_000));

        p.push(Speaker::Voce, &AudioChunk { samples: tone, sample_rate: 48_000, channels: 2 }).unwrap();
        let w = p.ready_windows(true);
        assert_eq!(w[0].start_ms, 1_000);
    }

    #[test]
    fn model_urls() {
        assert_eq!(
            Model::Small.url(),
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin"
        );
    }
}
