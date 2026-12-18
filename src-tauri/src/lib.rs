mod recording;

use std::path::PathBuf;
use std::sync::Mutex;

use meeting_capture::{MonitorInfo, default_devices, list_monitors};
use meeting_core::session::Status;
use meeting_core::{ClaudeCode, Mode, Session, SessionMeta, all_modes};
use meeting_transcribe::Model;
use recording::{Recording, StartOptions, sessions_dir};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, State};

struct AppState {
    data_dir: PathBuf,
    recording: Mutex<Option<Recording>>,
}

#[derive(Serialize)]
struct Monitor {
    index: usize,
    name: String,
    width: u32,
    height: u32,
    primary: bool,
}

impl From<MonitorInfo> for Monitor {
    fn from(m: MonitorInfo) -> Self {
        Self { index: m.index, name: m.name, width: m.width, height: m.height, primary: m.primary }
    }
}

#[derive(Serialize)]
struct AppInfo {
    claude_path: Option<String>,
    claude_version: Option<String>,
    microphone: Option<String>,
    output_device: Option<String>,
    monitors: Vec<Monitor>,
    modes: Vec<Mode>,
    model_ready: bool,
    data_dir: String,
    recording: bool,
}

#[tauri::command]
async fn app_info(state: State<'_, AppState>) -> Result<AppInfo, String> {
    let data_dir = state.data_dir.clone();
    let recording = state.recording.lock().unwrap().as_ref().is_some_and(|r| !r.is_finished());
    tauri::async_runtime::spawn_blocking(move || {
        let claude = ClaudeCode::status();
        let (microphone, output_device) = default_devices();
        AppInfo {
            claude_path: claude.path.map(|p| p.display().to_string()),
            claude_version: claude.version,
            microphone,
            output_device,
            monitors: list_monitors().into_iter().map(Monitor::from).collect(),
            modes: all_modes(),
            model_ready: Model::Small.path_in(&recording::models_dir(&data_dir)).is_file(),
            data_dir: data_dir.display().to_string(),
            recording,
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn start_recording(
    app: AppHandle,
    state: State<'_, AppState>,
    title: String,
    mode: String,
    monitor: Option<usize>,
    capture_screen: bool,
    save_audio: bool,
) -> Result<(), String> {
    let mut slot = state.recording.lock().unwrap();
    if slot.as_ref().is_some_and(|r| !r.is_finished()) {
        return Err("Já existe uma gravação em andamento.".into());
    }
    let opts = StartOptions { title, mode, monitor, capture_screen, save_audio };
    *slot = Some(Recording::start(app, state.data_dir.clone(), opts));
    Ok(())
}

#[tauri::command]
fn stop_recording(state: State<'_, AppState>) {
    if let Some(r) = state.recording.lock().unwrap().as_mut() {
        r.stop();
    }
}

#[tauri::command]
fn list_sessions(state: State<'_, AppState>) -> Vec<SessionMeta> {
    Session::list(&sessions_dir(&state.data_dir)).into_iter().map(|s| s.meta).collect()
}

#[derive(Serialize)]
struct SessionDetail {
    meta: SessionMeta,
    dir: String,
    report: Option<Value>,
    report_markdown: Option<String>,
    transcript: Option<String>,
}

fn open_session(state: &AppState, id: &str) -> Result<Session, String> {
    if id.contains(['/', '\\']) || id.contains("..") {
        return Err("sessão inválida".into());
    }
    Session::open(&sessions_dir(&state.data_dir).join(id)).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_session(state: State<'_, AppState>, id: String) -> Result<SessionDetail, String> {
    let s = open_session(&state, &id)?;
    Ok(SessionDetail {
        report: s.report(),
        report_markdown: std::fs::read_to_string(s.dir.join("report.md")).ok(),
        transcript: std::fs::read_to_string(s.dir.join("transcript.md")).ok(),
        dir: s.dir.display().to_string(),
        meta: s.meta,
    })
}

/// Refaz o relatório, no mesmo modo ou em outro.
#[tauri::command]
async fn regenerate_report(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    mode: Option<String>,
) -> Result<(), String> {
    let mut session = open_session(&state, &id)?;
    if matches!(session.meta.status, Status::Recording | Status::Transcribing | Status::Reporting)
        && state.recording.lock().unwrap().as_ref().is_some_and(|r| !r.is_finished())
    {
        return Err("Espere a gravação atual terminar.".into());
    }
    if let Some(mode) = mode {
        session.meta.mode = mode;
    }
    tauri::async_runtime::spawn_blocking(move || {
        session.write_transcript().map_err(|e| e.to_string())?;
        recording::generate_report(&app, &mut session)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Pergunta livre sobre uma reunião ("o que o Carlos disse sobre o prazo?").
#[tauri::command]
async fn ask_meeting(state: State<'_, AppState>, id: String, question: String) -> Result<String, String> {
    let session = open_session(&state, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let claude = ClaudeCode::detect().map_err(|e| e.to_string())?;
        let run = claude
            .ask(&session.dir, &question, session.meta.claude_session_id.as_deref())
            .map_err(|e| e.to_string())?;
        Ok(run.text)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(sessions_dir(&data_dir))?;
            app.manage(AppState { data_dir, recording: Mutex::new(None) });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            start_recording,
            stop_recording,
            list_sessions,
            get_session,
            regenerate_report,
            ask_meeting
        ])
        .run(tauri::generate_context!())
        .expect("erro ao iniciar o Meeting Now");
}
