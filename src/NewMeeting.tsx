import { useEffect, useRef, useState } from "react";
import { api, type AppInfo } from "./api";

export interface Live {
  phase: "idle" | "preparing" | "recording" | "transcribing" | "reporting" | "done" | "failed";
  sessionId: string | null;
  segments: { at: string; speaker: string; text: string }[];
  frames: number;
  warnings: string[];
  error: string | null;
}

function Checks({ info }: { info: AppInfo | null }) {
  if (!info) return <p className="muted">Verificando o sistema...</p>;
  const rows: [string, string | null, string][] = [
    ["Claude Code", info.claude_version, "Instale em claude.com/claude-code e faça login rodando `claude` no terminal."],
    ["Microfone", info.microphone, "Nenhum microfone encontrado."],
    ["Som da reunião", info.output_device, "Nenhuma saída de áudio encontrada."],
  ];
  return (
    <div className="checks">
      {rows.map(([label, value, help]) => (
        <div key={label} className={"check " + (value ? "ok" : "bad")}>
          <span className="check-label">{label}</span>
          <span>{value ?? help}</span>
        </div>
      ))}
      {!info.model_ready && (
        <div className="check warn">
          <span className="check-label">Whisper</span>
          <span>O modelo de transcrição (cerca de 460 MB) é baixado na primeira gravação.</span>
        </div>
      )}
    </div>
  );
}

function useTimer(running: boolean) {
  const [secs, setSecs] = useState(0);
  useEffect(() => {
    if (!running) return;
    setSecs(0);
    const t = setInterval(() => setSecs((s) => s + 1), 1000);
    return () => clearInterval(t);
  }, [running]);
  const mm = String(Math.floor(secs / 60)).padStart(2, "0");
  const ss = String(secs % 60).padStart(2, "0");
  return `${mm}:${ss}`;
}

export function NewMeeting({ info, live }: { info: AppInfo | null; live: Live }) {
  const [title, setTitle] = useState("");
  const [mode, setMode] = useState("decisoes");
  const [monitor, setMonitor] = useState<number | null>(null);
  const [captureScreen, setCaptureScreen] = useState(true);
  const [saveAudio, setSaveAudio] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const timer = useTimer(live.phase === "recording");
  const endRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    endRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [live.segments.length]);

  const start = async () => {
    setError(null);
    try {
      await api.start({ title, mode, monitor, captureScreen, saveAudio });
    } catch (e) {
      setError(String(e));
    }
  };

  if (live.phase !== "idle" && live.phase !== "done") {
    const label = {
      preparing: "Preparando a transcrição (na primeira vez, baixando o modelo)...",
      recording: "Gravando",
      transcribing: "Transcrevendo o final...",
      reporting: "O Claude está escrevendo o relatório...",
      failed: "A gravação falhou",
    }[live.phase];
    return (
      <div className="live">
        <div className="live-header">
          <div>
            <div className={"phase " + live.phase}>
              {live.phase === "recording" && <span className="dot" />} {label}
            </div>
            {live.phase === "recording" && (
              <div className="muted small">
                {timer} · {live.segments.length} falas · {live.frames} prints
              </div>
            )}
          </div>
          {live.phase === "recording" && (
            <button className="danger" onClick={() => api.stop()}>
              Parar e gerar relatório
            </button>
          )}
        </div>
        {live.error && <div className="error">{live.error}</div>}
        {live.warnings.length > 0 && (
          <div className="warnings">
            {live.warnings.map((w, i) => (
              <div key={i}>{w}</div>
            ))}
          </div>
        )}
        <div className="transcript live-transcript">
          {live.segments.length === 0 && (
            <p className="muted">As falas aparecem aqui a cada 20 segundos de áudio.</p>
          )}
          {live.segments.map((s, i) => (
            <p key={i}>
              <span className="ts">{s.at}</span> <b>{s.speaker}:</b> {s.text}
            </p>
          ))}
          <div ref={endRef} />
        </div>
      </div>
    );
  }

  return (
    <div className="setup">
      <h1>Nova reunião</h1>
      <Checks info={info} />
      <label className="field">
        <span>Título</span>
        <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Ex.: Revisão da API de pagamentos" />
      </label>
      <div className="field">
        <span>Modo do relatório</span>
        <div className="modes">
          {info?.modes.map((m) => (
            <button key={m.id} className={"mode" + (mode === m.id ? " active" : "")} onClick={() => setMode(m.id)}>
              <b>{m.name}</b>
              <span>{m.description}</span>
            </button>
          ))}
        </div>
      </div>
      <div className="row">
        <label className="check-inline">
          <input type="checkbox" checked={captureScreen} onChange={(e) => setCaptureScreen(e.target.checked)} />
          Tirar prints da tela
        </label>
        {captureScreen && info && info.monitors.length > 1 && (
          <select value={monitor ?? ""} onChange={(e) => setMonitor(e.target.value === "" ? null : Number(e.target.value))}>
            <option value="">Monitor principal</option>
            {info.monitors.map((m) => (
              <option key={m.index} value={m.index}>
                {m.name} ({m.width}×{m.height})
              </option>
            ))}
          </select>
        )}
        <label className="check-inline">
          <input type="checkbox" checked={saveAudio} onChange={(e) => setSaveAudio(e.target.checked)} />
          Guardar o áudio
        </label>
      </div>
      <p className="muted small">Lembre de avisar os participantes de que a reunião está sendo gravada.</p>
      {error && <div className="error">{error}</div>}
      <button className="primary big" disabled={!info?.claude_version} onClick={start}>
        Começar a gravar
      </button>
    </div>
  );
}
