//! O Claude Code instalado na máquina, chamado em modo headless (`claude -p`).
//!
//! O uso sai da assinatura em que o `claude` está logado, sem chave de API. Por isso **nunca** usar
//! `--bare`: esse modo ignora o login da assinatura e exige `ANTHROPIC_API_KEY`.
//!
//! Cada chamada roda dentro da pasta da sessão, só com a ferramenta `Read` e sem servidores MCP:
//! o Claude lê a transcrição e os prints e não executa nada.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::modes::{Mode, REPORT_SCHEMA};

#[derive(Debug, thiserror::Error)]
pub enum ClaudeError {
    #[error("Claude Code não encontrado. Instale em https://claude.com/claude-code e faça login com `claude`.")]
    NotFound,
    #[error("Não foi possível executar o Claude Code: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("O Claude Code terminou com erro ({code:?}): {stderr}")]
    Exit { code: Option<i32>, stderr: String },
    #[error("Resposta do Claude Code fora do formato esperado: {0}")]
    Parse(String),
    #[error("O Claude Code respondeu com erro: {0}")]
    Api(String),
    #[error("O Claude Code não devolveu o relatório estruturado")]
    NoStructuredOutput,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaudeStatus {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
}

/// O resultado de uma chamada.
#[derive(Debug, Clone, Serialize)]
pub struct ReportRun {
    pub structured: Option<Value>,
    pub text: String,
    pub session_id: Option<String>,
    /// Estimativa do próprio Claude Code. Na assinatura não é cobrada, mas mostra o tamanho do uso.
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct CliResult {
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    result: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    total_cost_usd: Option<f64>,
    #[serde(default)]
    structured_output: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct ClaudeCode {
    pub program: PathBuf,
    /// `--model`; `None` usa o padrão da conta.
    pub model: Option<String>,
}

/// Onde procurar o `claude`. Apps abertos pelo Finder não herdam o PATH do terminal, então os
/// lugares comuns de instalação entram na lista além do PATH.
fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("MEETING_NOW_CLAUDE") {
        out.push(PathBuf::from(p));
    }
    if let Ok(p) = which::which("claude") {
        out.push(p);
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if let Some(home) = &home {
        let exe = if cfg!(windows) { "claude.exe" } else { "claude" };
        out.push(home.join(".local").join("bin").join(exe));
        out.push(home.join(".claude").join("local").join(exe));
    }
    if cfg!(target_os = "macos") {
        out.push("/opt/homebrew/bin/claude".into());
        out.push("/usr/local/bin/claude".into());
    }
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            out.push(PathBuf::from(appdata).join("npm").join("claude.cmd"));
        }
    }
    out
}

fn base_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

impl ClaudeCode {
    pub fn detect() -> Result<Self, ClaudeError> {
        candidates()
            .into_iter()
            .find(|p| p.is_file())
            .map(|program| Self { program, model: None })
            .ok_or(ClaudeError::NotFound)
    }

    pub fn status() -> ClaudeStatus {
        let Ok(claude) = Self::detect() else { return ClaudeStatus { path: None, version: None } };
        let version = base_command(&claude.program)
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
        ClaudeStatus { path: Some(claude.program), version }
    }

    /// Os argumentos comuns a toda chamada headless.
    fn common_args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "--output-format".into(),
            "json".into(),
            "--tools".into(),
            "Read".into(),
            "--allowedTools".into(),
            "Read".into(),
            "--permission-prompts".into(),
            "none".into(),
            "--strict-mcp-config".into(),
        ];
        if let Some(model) = &self.model {
            args.push("--model".into());
            args.push(model.into());
        }
        args
    }

    /// Argumentos do relatório final. Separado para ser testado sem rodar nada.
    pub fn report_args(&self, mode: &Mode, title: &str) -> Vec<OsString> {
        let prompt = format!(
            "Gere o relatório da reunião \"{title}\" no modo \"{}\".\n\
             A transcrição está em transcript.md, uma fala por linha no formato \"[hh:mm:ss] Quem: fala\".\n\
             Os prints da tela estão listados em frames/index.md, com o horário de cada um.\n\
             Leia a transcrição inteira antes de escrever.",
            mode.name
        );
        let mut args: Vec<OsString> = vec!["-p".into(), prompt.into()];
        args.extend(self.common_args());
        args.extend([
            "--json-schema".into(),
            REPORT_SCHEMA.split_whitespace().collect::<Vec<_>>().join(" ").into(),
            "--append-system-prompt".into(),
            mode.system_prompt().into(),
        ]);
        args
    }

    /// Gera o relatório de uma sessão que já tem `transcript.md`.
    pub fn report(&self, session_dir: &Path, mode: &Mode, title: &str) -> Result<ReportRun, ClaudeError> {
        let run = self.run(session_dir, self.report_args(mode, title))?;
        if run.structured.is_none() {
            return Err(ClaudeError::NoStructuredOutput);
        }
        Ok(run)
    }

    /// Pergunta livre sobre a reunião, continuando a sessão do relatório quando houver.
    pub fn ask(
        &self,
        session_dir: &Path,
        question: &str,
        resume: Option<&str>,
    ) -> Result<ReportRun, ClaudeError> {
        let mut args: Vec<OsString> = vec!["-p".into(), question.into()];
        args.extend(self.common_args());
        if let Some(id) = resume {
            args.push("--resume".into());
            args.push(id.into());
        } else {
            args.push("--append-system-prompt".into());
            args.push(
                "Responda em português do Brasil sobre a reunião desta pasta: a transcrição está em \
                 transcript.md e os prints em frames/index.md. Use só o que está na reunião."
                    .into(),
            );
        }
        self.run(session_dir, args)
    }

    fn run(&self, cwd: &Path, args: Vec<OsString>) -> Result<ReportRun, ClaudeError> {
        let output = base_command(&self.program).current_dir(cwd).args(args).output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Falhas como login ausente saem no stdout em JSON, com is_error; erros de flag, no stderr.
        let parsed = parse_result(&stdout);
        if !output.status.success() && matches!(parsed, Err(ClaudeError::Parse(_))) {
            return Err(ClaudeError::Exit {
                code: output.status.code(),
                stderr: String::from_utf8_lossy(&output.stderr).chars().take(2000).collect(),
            });
        }
        parsed
    }
}

/// Lê a saída de `--output-format json`.
pub fn parse_result(stdout: &str) -> Result<ReportRun, ClaudeError> {
    let res: CliResult = serde_json::from_str(stdout.trim())
        .map_err(|e| ClaudeError::Parse(format!("{e}: {}", stdout.chars().take(300).collect::<String>())))?;
    if res.is_error {
        return Err(ClaudeError::Api(res.result.unwrap_or_default()));
    }
    Ok(ReportRun {
        structured: res.structured_output,
        text: res.result.unwrap_or_default(),
        session_id: res.session_id,
        cost_usd: res.total_cost_usd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::find_mode;

    #[test]
    fn report_args_never_use_bare_and_lock_tools() {
        let c = ClaudeCode { program: "claude".into(), model: Some("sonnet".into()) };
        let args: Vec<String> = c
            .report_args(&find_mode("tecnico").unwrap(), "Revisão da API")
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect();
        assert!(!args.iter().any(|a| a == "--bare"));
        assert_eq!(args[0], "-p");
        assert!(args[1].contains("\"Revisão da API\" no modo \"Técnico\""));
        let pos = |flag: &str| args.iter().position(|a| a == flag).unwrap();
        assert_eq!(args[pos("--tools") + 1], "Read");
        assert_eq!(args[pos("--output-format") + 1], "json");
        assert_eq!(args[pos("--model") + 1], "sonnet");
        let schema: Value = serde_json::from_str(&args[pos("--json-schema") + 1]).unwrap();
        assert_eq!(schema["required"][0], "titulo");
        assert!(!args[pos("--json-schema") + 1].contains('\n'));
    }

    #[test]
    fn parse_success_with_structured_output() {
        let out = r#"{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"abc","total_cost_usd":0.12,"structured_output":{"titulo":"X"}}"#;
        let run = parse_result(out).unwrap();
        assert_eq!(run.session_id.as_deref(), Some("abc"));
        assert_eq!(run.structured.unwrap()["titulo"], "X");
    }

    #[test]
    fn parse_api_error() {
        let out = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}"#;
        assert!(matches!(parse_result(out), Err(ClaudeError::Api(m)) if m.contains("login")));
    }

    #[cfg(unix)]
    #[test]
    fn runs_fake_cli_in_session_dir() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("claude");
        // Ecoa o diretório e o 2º argumento, como o CLI real faria com o relatório.
        std::fs::write(
            &fake,
            "#!/bin/sh\nprintf '{\"is_error\":false,\"result\":\"%s\",\"session_id\":\"s1\",\"structured_output\":{\"titulo\":\"%s\"}}' \"$(basename \"$PWD\")\" \"$1\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let session = dir.path().join("sessao-1");
        std::fs::create_dir(&session).unwrap();
        let c = ClaudeCode { program: fake, model: None };
        let run = c.report(&session, &find_mode("daily").unwrap(), "Daily").unwrap();
        assert_eq!(run.text, "sessao-1");
        assert_eq!(run.structured.unwrap()["titulo"], "-p");

        // Sem login, o CLI sai com código 1 e explica no JSON: a mensagem precisa chegar à tela.
        std::fs::write(
            &c.program,
            "#!/bin/sh\nprintf '{\"is_error\":true,\"result\":\"Not logged in\"}'\nexit 1\n",
        )
        .unwrap();
        let err = c.report(&session, &find_mode("daily").unwrap(), "Daily").unwrap_err();
        assert!(matches!(err, ClaudeError::Api(m) if m == "Not logged in"));
    }
}
