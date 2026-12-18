//! Captura da reunião, com a mesma interface no macOS e no Windows:
//!
//! - **Microfone**: o dispositivo de entrada padrão (cpal).
//! - **Áudio do sistema** (a voz dos outros na call): o dispositivo de *saída* padrão aberto como
//!   entrada. O cpal faz isso por loopback: WASAPI no Windows e um "process tap" do Core Audio no
//!   macOS 14.6 ou mais novo.
//! - **Tela**: um print do monitor escolhido a cada poucos segundos (xcap). Quem decide o que
//!   guardar é o `FrameRecorder` do núcleo.
//!
//! Tudo chega num único canal de [`CaptureEvent`]. Os streams de áudio vivem numa thread própria,
//! porque nem todo backend do cpal deixa o stream trocar de thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use meeting_core::audio::AudioChunk;
use meeting_core::frames::Frame;

pub use meeting_core::transcript::Speaker;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("nenhum microfone encontrado")]
    NoMicrophone,
    #[error("nenhuma saída de áudio encontrada para capturar o som da reunião")]
    NoOutputDevice,
    #[error("erro de áudio: {0}")]
    Audio(String),
    #[error("erro ao capturar a tela: {0}")]
    Screen(String),
}

/// O que a captura entrega, na ordem em que acontece.
#[derive(Debug)]
pub enum CaptureEvent {
    /// Áudio de uma faixa. `at_ms` é quando o pedaço chegou, desde o início da gravação.
    Audio { speaker: Speaker, chunk: AudioChunk, at_ms: u64 },
    /// Um print da tela.
    Frame { frame: Frame, at_ms: u64 },
    /// Um problema que não para a gravação (o dispositivo mudou, um print falhou).
    Warning(String),
}

#[derive(Debug, Clone)]
pub struct CaptureConfig {
    pub microphone: bool,
    pub system_audio: bool,
    /// `None` desliga os prints.
    pub frame_interval: Option<Duration>,
    /// Índice em [`list_monitors`]; `None` = monitor principal.
    pub monitor: Option<usize>,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            microphone: true,
            system_audio: true,
            frame_interval: Some(Duration::from_secs(3)),
            monitor: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    xcap::Monitor::all()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(index, m)| MonitorInfo {
            index,
            name: m.name().unwrap_or_else(|_| format!("Monitor {}", index + 1)),
            width: m.width().unwrap_or(0),
            height: m.height().unwrap_or(0),
            primary: m.is_primary().unwrap_or(false),
        })
        .collect()
}

/// Nomes dos dispositivos padrão, para a tela mostrar o que vai ser gravado.
pub fn default_devices() -> (Option<String>, Option<String>) {
    let host = cpal::default_host();
    let name = |d: Option<cpal::Device>| {
        d.and_then(|d| d.description().ok()).map(|desc| desc.to_string())
    };
    (name(host.default_input_device()), name(host.default_output_device()))
}

/// Uma gravação em andamento. [`Capture::stop`] (ou soltar o valor) encerra tudo.
pub struct Capture {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    started: Instant,
}

impl Capture {
    pub fn start(config: CaptureConfig) -> Result<(Self, Receiver<CaptureEvent>), CaptureError> {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        let mut threads = Vec::new();

        if config.microphone || config.system_audio {
            // Os streams são criados dentro da thread; a resposta de "abriu ou não" volta por aqui.
            let (ready_tx, ready_rx) = mpsc::channel::<Result<(), CaptureError>>();
            let (tx, stop, cfg) = (tx.clone(), stop.clone(), config.clone());
            threads.push(std::thread::spawn(move || audio_thread(cfg, tx, stop, started, ready_tx)));
            ready_rx
                .recv()
                .unwrap_or_else(|_| Err(CaptureError::Audio("a thread de áudio parou".into())))?;
        }

        if let Some(interval) = config.frame_interval {
            let (tx, stop) = (tx.clone(), stop.clone());
            let monitor = config.monitor;
            threads.push(std::thread::spawn(move || screen_thread(monitor, interval, tx, stop, started)));
        }

        Ok((Self { stop, threads, started }, rx))
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn ms_since(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

fn audio_thread(
    cfg: CaptureConfig,
    tx: Sender<CaptureEvent>,
    stop: Arc<AtomicBool>,
    started: Instant,
    ready: Sender<Result<(), CaptureError>>,
) {
    let host = cpal::default_host();
    let mut streams = Vec::new();

    let mut open = |device: Option<cpal::Device>, speaker: Speaker, missing: CaptureError| {
        let device = device.ok_or(missing)?;
        let stream = open_stream(&device, speaker, tx.clone(), started)?;
        stream.play().map_err(|e| CaptureError::Audio(e.to_string()))?;
        streams.push(stream);
        Ok::<(), CaptureError>(())
    };

    let result = (|| {
        if cfg.microphone {
            open(host.default_input_device(), Speaker::Voce, CaptureError::NoMicrophone)?;
        }
        if cfg.system_audio {
            open(host.default_output_device(), Speaker::Outros, CaptureError::NoOutputDevice)?;
        }
        Ok(())
    })();
    let ok = result.is_ok();
    let _ = ready.send(result);
    if !ok {
        return;
    }
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(streams);
}

/// Abre o dispositivo como entrada. Num dispositivo de saída, o cpal liga o loopback sozinho.
fn open_stream(
    device: &cpal::Device,
    speaker: Speaker,
    tx: Sender<CaptureEvent>,
    started: Instant,
) -> Result<cpal::Stream, CaptureError> {
    let supported = if device.supports_input() {
        device.default_input_config()
    } else {
        device.default_output_config()
    }
    .map_err(|e| CaptureError::Audio(e.to_string()))?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    match format {
        SampleFormat::F32 => build::<f32>(device, config, speaker, tx, started),
        SampleFormat::I16 => build::<i16>(device, config, speaker, tx, started),
        SampleFormat::I32 => build::<i32>(device, config, speaker, tx, started),
        SampleFormat::U16 => build::<u16>(device, config, speaker, tx, started),
        other => Err(CaptureError::Audio(format!("formato de áudio não suportado: {other}"))),
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    speaker: Speaker,
    tx: Sender<CaptureEvent>,
    started: Instant,
) -> Result<cpal::Stream, CaptureError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let (rate, channels) = (config.sample_rate, config.channels);
    let warn = tx.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &_| {
                let samples = data.iter().map(|s| f32::from_sample(*s)).collect();
                let chunk = AudioChunk { samples, sample_rate: rate, channels };
                let _ = tx.send(CaptureEvent::Audio { speaker, chunk, at_ms: ms_since(started) });
            },
            move |err| {
                let _ = warn.send(CaptureEvent::Warning(format!("{}: {err}", speaker.label())));
            },
            None,
        )
        .map_err(|e| CaptureError::Audio(e.to_string()))
}

fn screen_thread(
    monitor: Option<usize>,
    interval: Duration,
    tx: Sender<CaptureEvent>,
    stop: Arc<AtomicBool>,
    started: Instant,
) {
    let monitors = match xcap::Monitor::all() {
        Ok(m) => m,
        Err(e) => {
            let _ = tx.send(CaptureEvent::Warning(format!("tela: {e}")));
            return;
        }
    };
    let chosen = match monitor {
        Some(i) => monitors.into_iter().nth(i),
        None => {
            let primary = monitors.iter().position(|m| m.is_primary().unwrap_or(false)).unwrap_or(0);
            monitors.into_iter().nth(primary)
        }
    };
    let Some(monitor) = chosen else {
        let _ = tx.send(CaptureEvent::Warning("tela: nenhum monitor encontrado".into()));
        return;
    };

    let mut next = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        if Instant::now() >= next {
            next += interval;
            match monitor.capture_image() {
                Ok(img) => {
                    let frame = Frame { width: img.width(), height: img.height(), rgba: img.into_raw() };
                    if tx.send(CaptureEvent::Frame { frame, at_ms: ms_since(started) }).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = tx.send(CaptureEvent::Warning(format!("tela: {e}")));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
