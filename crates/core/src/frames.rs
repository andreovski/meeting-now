//! Prints da tela. A captura tira um frame a cada poucos segundos; aqui decidimos se ele mudou o
//! bastante para ser guardado (slide novo, outra tela, código rolado), e gravamos em PNG.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use image::{ImageBuffer, Rgba, imageops};

use crate::transcript::timestamp;

/// Um frame como a captura entrega: pixels RGBA, linha a linha, sem sobra no fim da linha.
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const FP_W: u32 = 32;
const FP_H: u32 = 18;

/// Impressão digital do frame: 32 × 18 tons de cinza, cada um a média do seu bloco.
pub fn fingerprint(frame: &Frame) -> Vec<u8> {
    let (w, h) = (frame.width.max(1), frame.height.max(1));
    let mut out = Vec::with_capacity((FP_W * FP_H) as usize);
    for by in 0..FP_H {
        for bx in 0..FP_W {
            let (x0, x1) = (bx * w / FP_W, ((bx + 1) * w / FP_W).max(bx * w / FP_W + 1).min(w));
            let (y0, y1) = (by * h / FP_H, ((by + 1) * h / FP_H).max(by * h / FP_H + 1).min(h));
            let (mut sum, mut n) = (0u64, 0u64);
            // Pula pixels para não percorrer 8 milhões deles a cada frame.
            let step = ((x1 - x0) / 8).max(1);
            for y in (y0..y1).step_by(step as usize) {
                for x in (x0..x1).step_by(step as usize) {
                    let i = ((y * w + x) * 4) as usize;
                    if let Some(px) = frame.rgba.get(i..i + 3) {
                        // Luminância aproximada (R, G, B).
                        sum += (px[0] as u64 * 77 + px[1] as u64 * 150 + px[2] as u64 * 29) >> 8;
                        n += 1;
                    }
                }
            }
            out.push(if n == 0 { 0 } else { (sum / n) as u8 });
        }
    }
    out
}

/// Diferença média entre duas impressões digitais, de 0 (igual) a 1 (oposto).
pub fn difference(a: &[u8], b: &[u8]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 1.0;
    }
    let total: u32 = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum();
    total as f32 / (a.len() as f32 * 255.0)
}

/// Guarda os frames que mudaram em `frames/` e anota cada um em `frames/index.md`.
pub struct FrameRecorder {
    dir: PathBuf,
    last: Option<Vec<u8>>,
    /// Acima disso o frame conta como tela nova. 0,04 pega troca de slide e ignora o cursor.
    pub threshold: f32,
    /// Frames maiores são reduzidos para esta largura antes de gravar (economiza disco e cota).
    pub max_width: u32,
    saved: usize,
}

impl FrameRecorder {
    pub fn new(session_dir: &Path) -> std::io::Result<Self> {
        let dir = session_dir.join("frames");
        fs::create_dir_all(&dir)?;
        Ok(Self { dir, last: None, threshold: 0.04, max_width: 1600, saved: 0 })
    }

    pub fn saved(&self) -> usize {
        self.saved
    }

    /// Grava o frame se ele mudou. Devolve o caminho relativo à sessão (`frames/…png`) quando grava.
    pub fn offer(&mut self, frame: &Frame, at_ms: u64) -> Result<Option<String>, image::ImageError> {
        let fp = fingerprint(frame);
        if let Some(last) = &self.last {
            if difference(last, &fp) < self.threshold {
                return Ok(None);
            }
        }
        self.last = Some(fp);

        let Some(mut img) =
            ImageBuffer::<Rgba<u8>, _>::from_raw(frame.width, frame.height, frame.rgba.clone())
        else {
            return Ok(None);
        };
        if frame.width > self.max_width {
            let h = frame.height * self.max_width / frame.width;
            img = imageops::resize(&img, self.max_width, h, imageops::FilterType::Triangle);
        }
        let s = at_ms / 1000;
        let name = format!("{:02}h{:02}m{:02}s.png", s / 3600, (s / 60) % 60, s % 60);
        img.save(self.dir.join(&name))?;
        self.saved += 1;

        let mut index = OpenOptions::new().create(true).append(true).open(self.dir.join("index.md"))?;
        writeln!(index, "[{}] frames/{}", timestamp(at_ms), name)?;
        Ok(Some(format!("frames/{name}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, v: u8) -> Frame {
        Frame { width: w, height: h, rgba: [v, v, v, 255].repeat((w * h) as usize) }
    }

    #[test]
    fn identical_frames_have_zero_difference() {
        let a = fingerprint(&solid(320, 180, 100));
        assert_eq!(difference(&a, &a), 0.0);
        assert_eq!(a.len(), 576);
    }

    #[test]
    fn black_vs_white_is_max() {
        let a = fingerprint(&solid(64, 36, 0));
        let b = fingerprint(&solid(64, 36, 255));
        assert!(difference(&a, &b) > 0.95);
    }

    #[test]
    fn recorder_keeps_only_changed_frames() {
        let dir = tempfile::tempdir().unwrap();
        let mut rec = FrameRecorder::new(dir.path()).unwrap();
        rec.max_width = 100;
        assert_eq!(rec.offer(&solid(200, 100, 0), 0).unwrap().as_deref(), Some("frames/00h00m00s.png"));
        assert!(rec.offer(&solid(200, 100, 2), 3_000).unwrap().is_none());
        assert!(rec.offer(&solid(200, 100, 200), 65_000).unwrap().is_some());
        assert_eq!(rec.saved(), 2);
        let index = fs::read_to_string(dir.path().join("frames/index.md")).unwrap();
        assert_eq!(index, "[00:00:00] frames/00h00m00s.png\n[00:01:05] frames/00h01m05s.png\n");
        let img = image::open(dir.path().join("frames/00h01m05s.png")).unwrap();
        assert_eq!((img.width(), img.height()), (100, 50));
    }
}
