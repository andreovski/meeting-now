//! Áudio: o Whisper quer mono, 16 kHz, `f32`. A captura entrega o que o sistema dá (48 kHz estéreo,
//! em geral), então tudo passa por [`to_whisper_format`] antes.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

pub const WHISPER_RATE: u32 = 16_000;

/// Um pedaço de áudio como chega da captura: amostras intercaladas por canal.
#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
}

/// Média dos canais de cada quadro.
pub fn downmix(samples: &[f32], channels: u16) -> Vec<f32> {
    let ch = channels.max(1) as usize;
    if ch == 1 {
        return samples.to_vec();
    }
    samples
        .chunks_exact(ch)
        .map(|frame| frame.iter().sum::<f32>() / ch as f32)
        .collect()
}

/// Reamostragem linear. Para fala é suficiente, e não traz dependência nativa.
pub fn resample_linear(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    let last = input.len() - 1;
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let idx = pos.floor() as usize;
            let frac = (pos - idx as f64) as f32;
            let a = input[idx.min(last)];
            let b = input[(idx + 1).min(last)];
            a + (b - a) * frac
        })
        .collect()
}

pub fn to_whisper_format(chunk: &AudioChunk) -> Vec<f32> {
    let mono = downmix(&chunk.samples, chunk.channels);
    resample_linear(&mono, chunk.sample_rate, WHISPER_RATE)
}

/// Grava a faixa em WAV mono 16 kHz, 16 bits (cerca de 115 MB por hora).
pub struct WavSink {
    writer: hound::WavWriter<BufWriter<File>>,
}

impl WavSink {
    pub fn create(path: &Path) -> Result<Self, hound::Error> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: WHISPER_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        Ok(Self { writer: hound::WavWriter::create(path, spec)? })
    }

    pub fn write(&mut self, samples_16k_mono: &[f32]) -> Result<(), hound::Error> {
        for s in samples_16k_mono {
            let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            self.writer.write_sample(v)?;
        }
        Ok(())
    }

    pub fn finish(self) -> Result<(), hound::Error> {
        self.writer.finalize()
    }
}

/// Junta o áudio de uma faixa até ter uma janela para transcrever. Guarda em que ponto da gravação
/// a janela começa, para os tempos do Whisper virarem tempos da reunião.
#[derive(Debug, Default)]
pub struct WindowBuffer {
    samples: Vec<f32>,
    consumed: u64,
}

impl WindowBuffer {
    pub fn push(&mut self, samples_16k_mono: &[f32]) {
        self.samples.extend_from_slice(samples_16k_mono);
    }

    pub fn len_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / WHISPER_RATE as u64
    }

    /// Tira a janela atual se ela já tem `min_ms`, ou tudo se `force`. Devolve (início em ms, amostras).
    pub fn take(&mut self, min_ms: u64, force: bool) -> Option<(u64, Vec<f32>)> {
        if self.samples.is_empty() || (!force && self.len_ms() < min_ms) {
            return None;
        }
        let start_ms = self.consumed * 1000 / WHISPER_RATE as u64;
        let samples = std::mem::take(&mut self.samples);
        self.consumed += samples.len() as u64;
        Some((start_ms, samples))
    }
}

/// Média quadrática. Serve para pular janelas de silêncio sem chamar o Whisper.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
        assert_eq!(downmix(&[0.3, 0.6], 1), vec![0.3, 0.6]);
    }

    #[test]
    fn resample_48k_to_16k_keeps_duration() {
        let input = vec![0.0f32; 48_000];
        let out = resample_linear(&input, 48_000, 16_000);
        assert_eq!(out.len(), 16_000);
    }

    #[test]
    fn resample_interpolates() {
        let out = resample_linear(&[0.0, 1.0, 2.0, 3.0], 2, 1);
        assert_eq!(out, vec![0.0, 2.0]);
        let up = resample_linear(&[0.0, 1.0], 1, 2);
        assert_eq!(up, vec![0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn window_buffer_tracks_offsets() {
        let mut w = WindowBuffer::default();
        w.push(&vec![0.1; 16_000]);
        assert!(w.take(2_000, false).is_none());
        w.push(&vec![0.1; 16_000]);
        let (start, s) = w.take(2_000, false).unwrap();
        assert_eq!((start, s.len()), (0, 32_000));
        w.push(&vec![0.1; 8_000]);
        let (start, s) = w.take(2_000, true).unwrap();
        assert_eq!((start, s.len()), (2_000, 8_000));
        assert!(w.take(0, true).is_none());
    }

    #[test]
    fn wav_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        let mut sink = WavSink::create(&path).unwrap();
        sink.write(&[0.0, 0.5, -0.5, 2.0]).unwrap();
        sink.finish().unwrap();
        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().sample_rate, 16_000);
        let v: Vec<i16> = reader.into_samples::<i16>().map(|s| s.unwrap()).collect();
        assert_eq!(v, vec![0, 16383, -16383, 32767]);
    }
}
