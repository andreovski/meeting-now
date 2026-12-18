import { useCallback, useEffect, useRef, useState } from "react";
import { api, onProgress, type AppInfo, type Progress, type SessionMeta } from "./api";
import { NewMeeting, type Live } from "./NewMeeting";
import { SessionView } from "./SessionView";
import "./App.css";

const STATUS_LABEL: Record<SessionMeta["status"], string> = {
  recording: "Gravando",
  transcribing: "Transcrevendo",
  reporting: "Gerando relatório",
  done: "Pronto",
  failed: "Falhou",
};

const emptyLive: Live = { phase: "idle", sessionId: null, segments: [], frames: 0, warnings: [], error: null };

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [sessions, setSessions] = useState<SessionMeta[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [live, setLive] = useState<Live>(emptyLive);
  const [refreshKey, setRefreshKey] = useState(0);
  const liveRef = useRef(live);
  liveRef.current = live;

  const reloadSessions = useCallback(() => {
    api.sessions().then(setSessions).catch(() => {});
  }, []);

  useEffect(() => {
    api.appInfo().then(setInfo).catch((e) => console.error(e));
    reloadSessions();
  }, [reloadSessions]);

  useEffect(() => {
    const un = onProgress((p: Progress) => {
      setLive((l) => {
        switch (p.kind) {
          case "preparing_model":
            return { ...emptyLive, phase: "preparing" };
          case "recording":
            return { ...l, phase: "recording", sessionId: p.session_id };
          case "segment":
            return { ...l, segments: [...l.segments, { at: p.at, speaker: p.speaker, text: p.text }] };
          case "frame":
            return { ...l, frames: l.frames + 1 };
          case "warning":
            return { ...l, warnings: [...l.warnings.slice(-4), p.message] };
          case "transcribing":
            return { ...l, phase: "transcribing" };
          case "reporting":
            return { ...l, phase: "reporting", sessionId: p.session_id };
          case "done":
            return { ...l, phase: "done", sessionId: p.session_id };
          case "failed":
            return { ...l, phase: "failed", error: p.message, sessionId: p.session_id ?? l.sessionId };
        }
      });
      if (p.kind === "recording" || p.kind === "done" || p.kind === "failed" || p.kind === "reporting") {
        reloadSessions();
        setRefreshKey((k) => k + 1);
      }
      // Ao terminar a gravação que está na tela, abre o relatório.
      if (p.kind === "done" && liveRef.current.phase !== "idle" && !selected) {
        setSelected(p.session_id);
      }
    });
    return () => {
      un.then((f) => f());
    };
  }, [reloadSessions, selected]);

  const busy = ["preparing", "recording", "transcribing", "reporting"].includes(live.phase);

  return (
    <div className="app">
      <aside className="sidebar">
        <div className="brand">Meeting Now</div>
        <button
          className="primary wide"
          onClick={() => {
            setSelected(null);
            if (!busy) setLive(emptyLive);
          }}
        >
          {busy ? "Gravação atual" : "Nova reunião"}
        </button>
        <div className="session-list">
          {sessions.length === 0 && <p className="muted small">As reuniões gravadas aparecem aqui.</p>}
          {sessions.map((s) => (
            <button
              key={s.id}
              className={"session-item" + (selected === s.id ? " active" : "")}
              onClick={() => setSelected(s.id)}
            >
              <span className="session-title">{s.title}</span>
              <span className="session-sub">
                {new Date(s.started_at).toLocaleString("pt-BR", { dateStyle: "short", timeStyle: "short" })}
                {" · "}
                <span className={"status " + s.status}>{STATUS_LABEL[s.status]}</span>
              </span>
            </button>
          ))}
        </div>
      </aside>
      <main className="content">
        {selected ? (
          <SessionView id={selected} modes={info?.modes ?? []} refreshKey={refreshKey} />
        ) : (
          <NewMeeting info={info} live={live} />
        )}
      </main>
    </div>
  );
}
