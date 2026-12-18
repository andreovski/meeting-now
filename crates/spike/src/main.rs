//! Fase 0 do Meeting Now pelo terminal. Serve para provar, em cada sistema, as três partes de risco:
//! capturar o áudio do sistema, transcrever em português e gerar o relatório com o Claude Code.
//!
//! ```text
//! meeting-spike devices
//! meeting-spike record <segundos> [modo] [título]   grava, transcreve e gera o relatório
//! meeting-spike transcribe <arquivo.wav>             só transcreve um WAV
//! meeting-spike report <pasta-da-sessão> [modo]      só gera o relatório de uma sessão
//! ```
//!
//! Sessões ficam em `./sessions`, modelos do Whisper em `./models` (baixados no primeiro uso).
//! Variáveis: `WHISPER_MODEL=base|small|turbo` (padrão small), `CLAUDE_MODEL` (opcional).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use meeting_capture::{Capture, CaptureConfig, CaptureEvent, default_devices, list_monitors};
use meeting_core::audio::AudioChunk;
use meeting_core::frames::FrameRecorder;
use meeting_core::modes::render_report_markdown;
use meeting_core::session::Status;
use meeting_core::{ClaudeCode, Session, Speaker, find_mode};
use meeting_transcribe::{Model, Pipeline, Transcriber, ensure_model};

type Res<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("devices") => devices(),
        Some("record") => record(&args[1..]),
        Some("transcribe") => transcribe_wav(&args[1..]),
        Some("report") => report_cmd(&args[1..]),
        _ => {
            eprintln!(
                "uso:\n  meeting-spike devices\n  meeting-spike record <segundos> [modo] [título]\n  \
                 meeting-spike transcribe <arquivo.wav>\n  meeting-spike report <pasta> [modo]\n\n\
                 modos: tecnico, decisoes, executivo, ata, daily, cliente"
            );
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("erro: {e}");
        std::process::exit(1);
    }
}

fn model() -> Model {
    match std::env::var("WHISPER_MODEL").as_deref() {
        Ok("base") => Model::Base,
        Ok("turbo") => Model::LargeV3TurboQ5,
        _ => Model::Small,
    }
}

fn load_transcriber() -> Res<Transcriber> {
    let m = model();
    let path = m.path_in(Path::new("models"));
    if !path.is_file() {
        println!("Baixando o modelo {} (só na primeira vez)...", m.file_name());
    }
    let path = ensure_model(m, Path::new("models"))?;
    Ok(Transcriber::load(&path)?)
}

fn claude() -> Res<ClaudeCode> {
    let mut c = ClaudeCode::detect()?;
    c.model = std::env::var("CLAUDE_MODEL").ok();
    Ok(c)
}

fn devices() -> Res {
    let status = ClaudeCode::status();
    println!("Claude Code: {:?} {:?}", status.path, status.version);
    let (input, output) = default_devices();
    println!("Microfone padrão: {}", input.unwrap_or_else(|| "nenhum".into()));
    println!("Saída padrão (áudio do sistema): {}", output.unwrap_or_else(|| "nenhuma".into()));
    for m in list_monitors() {
        println!(
            "Monitor {}: {} {}x{}{}",
            m.index,
            m.name,
            m.width,
            m.height,
            if m.primary { " (principal)" } else { "" }
        );
    }
    Ok(())
}

fn record(args: &[String]) -> Res {
    let secs: u64 = args.first().ok_or("informe os segundos")?.parse()?;
    let mode = find_mode(args.get(1).map(String::as_str).unwrap_or("decisoes")).ok_or("modo desconhecido")?;
    let title = args.get(2).cloned().unwrap_or_else(|| "Teste da fase 0".into());

    let transcriber = load_transcriber()?;
    let mut session = Session::create(Path::new("sessions"), &title, mode.id)?;
    println!("Sessão: {}", session.dir.display());

    let mut pipeline = Pipeline::new(Some(&session.dir.join("audio")))?;
    let mut frames = FrameRecorder::new(&session.dir)?;
    let (capture, rx) = Capture::start(CaptureConfig::default())?;
    println!("Gravando {secs} s. Fale no microfone e toque algum áudio (um vídeo, uma call)...");

    let end = Instant::now() + Duration::from_secs(secs);
    let (mut mic_ms, mut sys_ms, mut peak) = (0u64, 0u64, [0f32; 2]);
    while Instant::now() < end {
        let Ok(event) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
        match event {
            CaptureEvent::Audio { speaker, chunk, .. } => {
                let ms = chunk.samples.len() as u64 * 1000 / (chunk.sample_rate as u64 * chunk.channels.max(1) as u64);
                let p = chunk.samples.iter().fold(0f32, |a, s| a.max(s.abs()));
                if speaker == Speaker::Voce { mic_ms += ms; peak[0] = peak[0].max(p) } else { sys_ms += ms; peak[1] = peak[1].max(p) }
                pipeline.push(speaker, &chunk)?;
                for w in pipeline.ready_windows(false) {
                    let segs = transcriber.transcribe(&w.samples, w.start_ms, w.speaker)?;
                    for s in &segs {
                        println!("  [{}] {}: {}", meeting_core::transcript::timestamp(s.start_ms), s.speaker.label(), s.text);
                    }
                    session.append_segments(&segs)?;
                }
            }
            CaptureEvent::Frame { frame, at_ms } => {
                if let Some(path) = frames.offer(&frame, at_ms)? {
                    println!("  print: {path}");
                }
            }
            CaptureEvent::Warning(w) => eprintln!("  aviso: {w}"),
        }
    }
    capture.stop();
    for ev in rx.try_iter() {
        if let CaptureEvent::Audio { speaker, chunk, .. } = ev {
            pipeline.push(speaker, &chunk)?;
        }
    }
    println!(
        "Áudio recebido: microfone {:.1} s (pico {:.2}), sistema {:.1} s (pico {:.2}). Prints guardados: {}",
        mic_ms as f64 / 1000.0, peak[0], sys_ms as f64 / 1000.0, peak[1], frames.saved()
    );
    if sys_ms > 0 && peak[1] < 0.001 {
        eprintln!("  atenção: o áudio do sistema chegou em silêncio. No macOS, confira a permissão de gravação de áudio do sistema.");
    }

    session.set_status(Status::Transcribing)?;
    for w in pipeline.ready_windows(true) {
        session.append_segments(&transcriber.transcribe(&w.samples, w.start_ms, w.speaker)?)?;
    }
    pipeline.finish()?;
    session.meta.ended_at = Some(meeting_core::session::now());
    session.write_transcript()?;
    generate_report(&mut session)
}

fn generate_report(session: &mut Session) -> Res {
    let mode = find_mode(&session.meta.mode).ok_or("modo desconhecido")?;
    if session.segments().is_empty() {
        session.fail("nada foi transcrito")?;
        return Err("nada foi transcrito; o relatório não foi gerado".into());
    }
    session.set_status(Status::Reporting)?;
    println!("Gerando o relatório no modo {} com o Claude Code...", mode.name);
    let started = Instant::now();
    let run = match claude()?.report(&session.dir, &mode, &session.meta.title) {
        Ok(run) => run,
        Err(e) => {
            session.fail(e.to_string())?;
            return Err(e.into());
        }
    };
    let report = run.structured.clone().unwrap_or_default();
    let md = render_report_markdown(&mode, &report);
    session.write_report(&report, &md)?;
    session.meta.claude_session_id = run.session_id.clone();
    session.set_status(Status::Done)?;
    println!("\n{md}");
    println!(
        "Relatório em {} ({:.0} s{})",
        session.dir.join("report.md").display(),
        started.elapsed().as_secs_f64(),
        run.cost_usd.map(|c| format!(", uso equivalente a US$ {c:.3} na API")).unwrap_or_default()
    );
    Ok(())
}

fn transcribe_wav(args: &[String]) -> Res {
    let path = PathBuf::from(args.first().ok_or("informe o arquivo .wav")?);
    let mut reader = hound::WavReader::open(&path)?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let max = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 / max)).collect::<Result<_, _>>()?
        }
    };
    let chunk = AudioChunk { samples, sample_rate: spec.sample_rate, channels: spec.channels };
    let transcriber = load_transcriber()?;
    let started = Instant::now();
    let audio = meeting_core::audio::to_whisper_format(&chunk);
    let secs = audio.len() as f64 / 16_000.0;
    for s in transcriber.transcribe(&audio, 0, Speaker::Outros)? {
        println!("[{}] {}", meeting_core::transcript::timestamp(s.start_ms), s.text);
    }
    println!("{secs:.1} s de áudio em {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}

fn report_cmd(args: &[String]) -> Res {
    let dir = PathBuf::from(args.first().ok_or("informe a pasta da sessão")?);
    let mut session = Session::open(&dir)?;
    if let Some(mode) = args.get(1) {
        session.meta.mode = mode.clone();
    }
    session.write_transcript()?;
    generate_report(&mut session)
}
