import { useEffect, useState } from "react";
import { api, type Mode, type Report, type SessionDetail } from "./api";

function List({ title, items }: { title: string; items: string[] }) {
  if (!items.length) return null;
  return (
    <section>
      <h3>{title}</h3>
      <ul>
        {items.map((t, i) => (
          <li key={i}>{t}</li>
        ))}
      </ul>
    </section>
  );
}

function ReportBody({ r }: { r: Report }) {
  return (
    <div className="report">
      <h2>{r.titulo}</h2>
      <p className="lead">{r.resumo}</p>
      {r.secoes.map((s, i) => (
        <List key={i} title={s.titulo} items={s.itens} />
      ))}
      <List title="Decisões" items={r.decisoes} />
      {r.action_items.length > 0 && (
        <section>
          <h3>Action items</h3>
          <table>
            <thead>
              <tr>
                <th>Tarefa</th>
                <th>Responsável</th>
                <th>Prazo</th>
              </tr>
            </thead>
            <tbody>
              {r.action_items.map((a, i) => (
                <tr key={i}>
                  <td>{a.tarefa}</td>
                  <td>{a.responsavel}</td>
                  <td>{a.prazo}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      )}
      <List title="Pendências" items={r.pendencias} />
      <List title="Riscos" items={r.riscos} />
      {r.linha_do_tempo.length > 0 && (
        <section>
          <h3>Linha do tempo</h3>
          <ul className="timeline">
            {r.linha_do_tempo.map((t, i) => (
              <li key={i}>
                <span className="ts">{t.horario}</span> {t.assunto}
              </li>
            ))}
          </ul>
        </section>
      )}
      <List title="Prints relevantes" items={r.prints_relevantes.map((p) => `${p.arquivo}: ${p.motivo}`)} />
    </div>
  );
}

export function SessionView({ id, modes, refreshKey }: { id: string; modes: Mode[]; refreshKey: number }) {
  const [detail, setDetail] = useState<SessionDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<string>("");
  const [showTranscript, setShowTranscript] = useState(false);
  const [question, setQuestion] = useState("");
  const [answers, setAnswers] = useState<{ q: string; a: string }[]>([]);
  const [asking, setAsking] = useState(false);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    setError(null);
    api
      .session(id)
      .then((d) => {
        setDetail(d);
        setMode(d.meta.mode);
      })
      .catch((e) => setError(String(e)));
  }, [id, refreshKey]);

  useEffect(() => {
    setAnswers([]);
    setShowTranscript(false);
  }, [id]);

  if (error) return <div className="error">{error}</div>;
  if (!detail) return <p className="muted">Carregando...</p>;
  const { meta, report } = detail;

  const regenerate = async () => {
    setError(null);
    try {
      await api.regenerate(id, mode);
    } catch (e) {
      setError(String(e));
    }
  };

  const ask = async () => {
    const q = question.trim();
    if (!q) return;
    setAsking(true);
    try {
      const a = await api.ask(id, q);
      setAnswers((xs) => [...xs, { q, a }]);
      setQuestion("");
    } catch (e) {
      setAnswers((xs) => [...xs, { q, a: "Erro: " + String(e) }]);
    } finally {
      setAsking(false);
    }
  };

  return (
    <div className="session">
      <div className="session-head">
        <div>
          <h1>{meta.title}</h1>
          <div className="muted small">
            {new Date(meta.started_at).toLocaleString("pt-BR")} · {modes.find((m) => m.id === meta.mode)?.name ?? meta.mode}
          </div>
        </div>
        <div className="actions">
          <select value={mode} onChange={(e) => setMode(e.target.value)}>
            {modes.map((m) => (
              <option key={m.id} value={m.id}>
                {m.name}
              </option>
            ))}
          </select>
          <button onClick={regenerate} disabled={meta.status === "reporting" || meta.status === "recording"}>
            {report ? "Refazer relatório" : "Gerar relatório"}
          </button>
          {detail.report_markdown && (
            <button
              onClick={() => {
                navigator.clipboard.writeText(detail.report_markdown ?? "");
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
              }}
            >
              {copied ? "Copiado" : "Copiar Markdown"}
            </button>
          )}
        </div>
      </div>

      {meta.status === "reporting" && <div className="phase reporting">O Claude está escrevendo o relatório...</div>}
      {meta.status === "failed" && meta.error && <div className="error">{meta.error}</div>}
      {report && <ReportBody r={report} />}

      <section className="ask">
        <h3>Perguntar sobre a reunião</h3>
        {answers.map((x, i) => (
          <div key={i} className="qa">
            <p className="q">{x.q}</p>
            <p className="a">{x.a}</p>
          </div>
        ))}
        <div className="row">
          <input
            value={question}
            onChange={(e) => setQuestion(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && ask()}
            placeholder="Ex.: O que ficou combinado sobre o prazo?"
            disabled={asking}
          />
          <button onClick={ask} disabled={asking || !detail.transcript}>
            {asking ? "Pensando..." : "Perguntar"}
          </button>
        </div>
      </section>

      {detail.transcript && (
        <section>
          <button className="link" onClick={() => setShowTranscript((v) => !v)}>
            {showTranscript ? "Esconder a transcrição" : "Ver a transcrição"}
          </button>
          {showTranscript && <pre className="transcript">{detail.transcript}</pre>}
        </section>
      )}
      <p className="muted small">Arquivos em {detail.dir}</p>
    </div>
  );
}
