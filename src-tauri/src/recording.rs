//! A gravação em andamento: captura → Whisper → `segments.jsonl`, e no fim o relatório.
//! Roda numa thread própria e avisa a tela por eventos.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::thread::JoinHandle;
use std::time::Duration;

use meeting_capture::{Capture, CaptureConfig, CaptureEvent};
use meeting_core::frames::FrameRecorder;
use meeting_core::modes::render_report_markdown;
use meeting_core::session::{Status, now};
use meeting_core::{ClaudeCode, Session, find_mode};
use meeting_transcribe::{Model, Pipeline, Transcriber, ensure_model};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Progress {
    PreparingModel,
    Recording { session_id: String },
    Segment { session_id: String, at: String, speaker: String, text: String },
    Frame { session_id: String, path: String },
    Warning { message: String },
    Transcribing { session_id: String },
    Reporting { session_id: String },
    Done { session_id: String },
    Failed { session_id: Option<String>, message: String },
}

pub fn emit(app: &AppHandle, p: Progress) {
    let _ = app.emit("meeting://progress", p);
}

pub struct StartOptions {
    pub title: String,
    pub mode: String,
    pub monitor: Option<usize>,
    pub capture_screen: bool,
    pub save_audio: bool,
}

pub struct Recording {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Recording {
    pub fn start(app: AppHandle, data_dir: PathBuf, opts: StartOptions) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            if let Err(message) = run(&app, &data_dir, opts, &flag) {
                emit(&app, Progress::Failed { session_id: None, message });
            }
        });
        Self { stop, thread: Some(thread) }
    }

    /// Para a captura. A transcrição final e o relatório continuam na thread.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
}

pub fn models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

pub fn sessions_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("sessions")
}

fn run(app: &AppHandle, data_dir: &Path, opts: StartOptions, stop: &AtomicBool) -> Result<(), String> {
    let mode = find_mode(&opts.mode).ok_or("modo desconhecido")?;
    emit(app, Progress::PreparingModel);
    let model = ensure_model(Model::Small, &models_dir(data_dir)).map_err(|e| e.to_string())?;
    let transcriber = Transcriber::load(&model).map_err(|e| e.to_string())?;

    let mut session =
        Session::create(&sessions_dir(data_dir), &opts.title, mode.id).map_err(|e| e.to_string())?;
    let id = session.meta.id.clone();
    let fail = |session: &mut Session, message: String| {
        let _ = session.fail(&message);
        emit(app, Progress::Failed { session_id: Some(session.meta.id.clone()), message: message.clone() });
        message
    };

    let audio_dir = session.dir.join("audio");
    let mut pipeline = Pipeline::new(opts.save_audio.then_some(audio_dir.as_path()))
        .map_err(|e| fail(&mut session, e.to_string()))?;
    let mut frames = FrameRecorder::new(&session.dir).map_err(|e| fail(&mut session, e.to_string()))?;
    let config = CaptureConfig {
        frame_interval: opts.capture_screen.then_some(Duration::from_secs(3)),
        monitor: opts.monitor,
        ..CaptureConfig::default()
    };
    let (capture, rx) = Capture::start(config).map_err(|e| fail(&mut session, e.to_string()))?;
    emit(app, Progress::Recording { session_id: id.clone() });

    let transcribe_ready = |pipeline: &mut Pipeline, session: &Session, force: bool| {
        for w in pipeline.ready_windows(force) {
            match transcriber.transcribe(&w.samples, w.start_ms, w.speaker) {
                Ok(segs) => {
                    let _ = session.append_segments(&segs);
                    for s in segs {
                        emit(app, Progress::Segment {
                            session_id: session.meta.id.clone(),
                            at: meeting_core::transcript::timestamp(s.start_ms),
                            speaker: s.speaker.label().into(),
                            text: s.text,
                        });
                    }
                }
                Err(e) => emit(app, Progress::Warning { message: e.to_string() }),
            }
        }
    };

    // Enquanto grava: áudio vai para o Whisper em janelas; prints que mudaram vão para frames/.
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(CaptureEvent::Audio { speaker, chunk, .. }) => {
                if let Err(e) = pipeline.push(speaker, &chunk) {
                    emit(app, Progress::Warning { message: e.to_string() });
                }
                transcribe_ready(&mut pipeline, &session, false);
            }
            Ok(CaptureEvent::Frame { frame, at_ms }) => match frames.offer(&frame, at_ms) {
                Ok(Some(path)) => emit(app, Progress::Frame { session_id: id.clone(), path }),
                Ok(None) => {}
                Err(e) => emit(app, Progress::Warning { message: e.to_string() }),
            },
            Ok(CaptureEvent::Warning(message)) => emit(app, Progress::Warning { message }),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    capture.stop();
    for ev in rx.try_iter() {
        if let CaptureEvent::Audio { speaker, chunk, .. } = ev {
            let _ = pipeline.push(speaker, &chunk);
        }
    }

    let _ = session.set_status(Status::Transcribing);
    emit(app, Progress::Transcribing { session_id: id.clone() });
    transcribe_ready(&mut pipeline, &session, true);
    pipeline.finish().map_err(|e| fail(&mut session, e.to_string()))?;
    session.meta.ended_at = Some(now());
    session.write_transcript().map_err(|e| fail(&mut session, e.to_string()))?;

    generate_report(app, &mut session)
}

/// Gera (ou refaz) o relatório de uma sessão já transcrita.
pub fn generate_report(app: &AppHandle, session: &mut Session) -> Result<(), String> {
    let id = session.meta.id.clone();
    let fail = |session: &mut Session, message: String| {
        let _ = session.fail(&message);
        emit(app, Progress::Failed { session_id: Some(id.clone()), message: message.clone() });
        message
    };
    let mode = find_mode(&session.meta.mode).ok_or_else(|| fail(session, "modo desconhecido".into()))?;
    if session.segments().is_empty() {
        return Err(fail(session, "Nada foi transcrito nesta reunião.".into()));
    }
    session.meta.error = None;
    let _ = session.set_status(Status::Reporting);
    emit(app, Progress::Reporting { session_id: id.clone() });

    let claude = ClaudeCode::detect().map_err(|e| fail(session, e.to_string()))?;
    let run = claude
        .report(&session.dir, &mode, &session.meta.title)
        .map_err(|e| fail(session, e.to_string()))?;
    let report = run.structured.unwrap_or_default();
    let md = render_report_markdown(&mode, &report);
    session.write_report(&report, &md).map_err(|e| fail(session, e.to_string()))?;
    session.meta.claude_session_id = run.session_id;
    let _ = session.set_status(Status::Done);
    emit(app, Progress::Done { session_id: id });
    Ok(())
}
