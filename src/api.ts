import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface Mode {
  id: string;
  name: string;
  description: string;
}

export interface Monitor {
  index: number;
  name: string;
  width: number;
  height: number;
  primary: boolean;
}

export interface AppInfo {
  claude_path: string | null;
  claude_version: string | null;
  microphone: string | null;
  output_device: string | null;
  monitors: Monitor[];
  modes: Mode[];
  model_ready: boolean;
  data_dir: string;
  recording: boolean;
}

export type Status = "recording" | "transcribing" | "reporting" | "done" | "failed";

export interface SessionMeta {
  id: string;
  title: string;
  mode: string;
  status: Status;
  started_at: string;
  ended_at: string | null;
  claude_session_id: string | null;
  error: string | null;
}

export interface Report {
  titulo: string;
  resumo: string;
  secoes: { titulo: string; itens: string[] }[];
  decisoes: string[];
  action_items: { tarefa: string; responsavel: string; prazo: string }[];
  pendencias: string[];
  riscos: string[];
  linha_do_tempo: { horario: string; assunto: string }[];
  prints_relevantes: { arquivo: string; motivo: string }[];
}

export interface SessionDetail {
  meta: SessionMeta;
  dir: string;
  report: Report | null;
  report_markdown: string | null;
  transcript: string | null;
}

export type Progress =
  | { kind: "preparing_model" }
  | { kind: "recording"; session_id: string }
  | { kind: "segment"; session_id: string; at: string; speaker: string; text: string }
  | { kind: "frame"; session_id: string; path: string }
  | { kind: "warning"; message: string }
  | { kind: "transcribing"; session_id: string }
  | { kind: "reporting"; session_id: string }
  | { kind: "done"; session_id: string }
  | { kind: "failed"; session_id: string | null; message: string };

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  start: (args: {
    title: string;
    mode: string;
    monitor: number | null;
    captureScreen: boolean;
    saveAudio: boolean;
  }) => invoke<void>("start_recording", args),
  stop: () => invoke<void>("stop_recording"),
  sessions: () => invoke<SessionMeta[]>("list_sessions"),
  session: (id: string) => invoke<SessionDetail>("get_session", { id }),
  regenerate: (id: string, mode?: string) => invoke<void>("regenerate_report", { id, mode }),
  ask: (id: string, question: string) => invoke<string>("ask_meeting", { id, question }),
};

export function onProgress(cb: (p: Progress) => void): Promise<UnlistenFn> {
  return listen<Progress>("meeting://progress", (e) => cb(e.payload));
}
