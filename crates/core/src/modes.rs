//! Modos de relatório. Cada modo é um texto de instrução (em `modes/*.md`) somado às regras comuns
//! (`modes/_base.md`). Todos respondem no mesmo formato ([`REPORT_SCHEMA`]), para a tela ser uma só.
//! Um modo novo = um arquivo `.md` novo + uma linha em [`all_modes`].

use std::fmt::Write as _;

use serde::Serialize;
use serde_json::Value;

const BASE: &str = include_str!("../modes/_base.md");

#[derive(Debug, Clone, Serialize)]
pub struct Mode {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    #[serde(skip)]
    instructions: &'static str,
}

impl Mode {
    /// O texto que vai em `--append-system-prompt`.
    pub fn system_prompt(&self) -> String {
        format!("{BASE}\n{}", self.instructions)
    }
}

pub fn all_modes() -> Vec<Mode> {
    vec![
        Mode {
            id: "tecnico",
            name: "Técnico",
            description: "O que foi mostrado e decidido tecnicamente: telas, código, arquitetura.",
            instructions: include_str!("../modes/tecnico.md"),
        },
        Mode {
            id: "decisoes",
            name: "Decisões e pendências",
            description: "Decisões, tarefas com responsável e prazo, pontos em aberto e riscos.",
            instructions: include_str!("../modes/decisoes.md"),
        },
        Mode {
            id: "executivo",
            name: "Executivo",
            description: "Resumo de um minuto para quem não esteve na reunião.",
            instructions: include_str!("../modes/executivo.md"),
        },
        Mode {
            id: "ata",
            name: "Ata formal",
            description: "Registro fiel, por tópico, com as deliberações.",
            instructions: include_str!("../modes/ata.md"),
        },
        Mode {
            id: "daily",
            name: "Daily / 1:1",
            description: "Feito, próximos passos, bloqueios e combinados.",
            instructions: include_str!("../modes/daily.md"),
        },
        Mode {
            id: "cliente",
            name: "Cliente / discovery",
            description: "Dores, requisitos, objeções e escopo combinado com o cliente.",
            instructions: include_str!("../modes/cliente.md"),
        },
    ]
}

pub fn find_mode(id: &str) -> Option<Mode> {
    all_modes().into_iter().find(|m| m.id == id)
}

/// O formato do relatório, passado ao Claude em `--json-schema`.
pub const REPORT_SCHEMA: &str = r#"{
  "type": "object",
  "additionalProperties": false,
  "required": ["titulo", "resumo", "secoes", "decisoes", "action_items", "pendencias", "riscos", "linha_do_tempo", "prints_relevantes"],
  "properties": {
    "titulo": { "type": "string", "description": "Título curto da reunião, pelo assunto principal" },
    "resumo": { "type": "string" },
    "secoes": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["titulo", "itens"],
        "properties": {
          "titulo": { "type": "string" },
          "itens": { "type": "array", "items": { "type": "string" } }
        }
      }
    },
    "decisoes": { "type": "array", "items": { "type": "string" } },
    "action_items": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["tarefa", "responsavel", "prazo"],
        "properties": {
          "tarefa": { "type": "string" },
          "responsavel": { "type": "string" },
          "prazo": { "type": "string" }
        }
      }
    },
    "pendencias": { "type": "array", "items": { "type": "string" } },
    "riscos": { "type": "array", "items": { "type": "string" } },
    "linha_do_tempo": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["horario", "assunto"],
        "properties": {
          "horario": { "type": "string", "description": "hh:mm:ss da transcrição" },
          "assunto": { "type": "string" }
        }
      }
    },
    "prints_relevantes": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["arquivo", "motivo"],
        "properties": {
          "arquivo": { "type": "string", "description": "Caminho como em frames/index.md" },
          "motivo": { "type": "string" }
        }
      }
    }
  }
}"#;

/// O relatório em Markdown, para exportar (Obsidian, e-mail).
pub fn render_report_markdown(mode: &Mode, report: &Value) -> String {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let list = |key: &str| report[key].as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", s(&report["titulo"]));
    let _ = writeln!(out, "_Modo: {}_\n", mode.name);
    let _ = writeln!(out, "{}\n", s(&report["resumo"]));

    for sec in list("secoes") {
        let _ = writeln!(out, "## {}\n", s(&sec["titulo"]));
        for item in sec["itens"].as_array().cloned().unwrap_or_default() {
            let _ = writeln!(out, "- {}", s(&item));
        }
        out.push('\n');
    }
    let simple = |out: &mut String, title: &str, key: &str| {
        let items = list(key);
        if items.is_empty() {
            return;
        }
        let _ = writeln!(out, "## {title}\n");
        for item in items {
            let _ = writeln!(out, "- {}", s(&item));
        }
        out.push('\n');
    };
    simple(&mut out, "Decisões", "decisoes");

    let actions = list("action_items");
    if !actions.is_empty() {
        let _ = writeln!(out, "## Action items\n\n| Tarefa | Responsável | Prazo |\n| --- | --- | --- |");
        for a in actions {
            let _ = writeln!(out, "| {} | {} | {} |", s(&a["tarefa"]), s(&a["responsavel"]), s(&a["prazo"]));
        }
        out.push('\n');
    }
    simple(&mut out, "Pendências", "pendencias");
    simple(&mut out, "Riscos", "riscos");

    let timeline = list("linha_do_tempo");
    if !timeline.is_empty() {
        let _ = writeln!(out, "## Linha do tempo\n");
        for t in timeline {
            let _ = writeln!(out, "- `{}` {}", s(&t["horario"]), s(&t["assunto"]));
        }
        out.push('\n');
    }
    let prints = list("prints_relevantes");
    if !prints.is_empty() {
        let _ = writeln!(out, "## Prints\n");
        for p in prints {
            let _ = writeln!(out, "- ![{}]({}) {}", s(&p["motivo"]), s(&p["arquivo"]), s(&p["motivo"]));
        }
    }
    out.trim_end().to_string() + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_is_valid_json() {
        let v: Value = serde_json::from_str(REPORT_SCHEMA).unwrap();
        assert_eq!(v["type"], "object");
    }

    #[test]
    fn every_mode_has_prompt_and_unique_id() {
        let modes = all_modes();
        let mut ids: Vec<_> = modes.iter().map(|m| m.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), modes.len());
        for m in &modes {
            let p = m.system_prompt();
            assert!(p.starts_with("Você é o redator"));
            assert!(p.contains("Modo: "), "{}", m.id);
        }
        assert!(find_mode("tecnico").is_some());
        assert!(find_mode("nao-existe").is_none());
    }

    #[test]
    fn markdown_skips_empty_lists() {
        let report = serde_json::json!({
            "titulo": "Sprint 12", "resumo": "Fechamos o escopo.",
            "secoes": [{"titulo": "Contexto", "itens": ["Atraso no deploy"]}],
            "decisoes": ["Adiar o deploy"], "action_items": [{"tarefa": "Ajustar CI", "responsavel": "Ana", "prazo": "sexta"}],
            "pendencias": [], "riscos": [], "linha_do_tempo": [{"horario": "00:01:00", "assunto": "Deploy"}],
            "prints_relevantes": []
        });
        let md = render_report_markdown(&find_mode("decisoes").unwrap(), &report);
        assert!(md.starts_with("# Sprint 12\n\n_Modo: Decisões e pendências_"));
        assert!(md.contains("| Ajustar CI | Ana | sexta |"));
        assert!(!md.contains("## Pendências"));
        assert!(md.ends_with("- `00:01:00` Deploy\n"));
    }
}
