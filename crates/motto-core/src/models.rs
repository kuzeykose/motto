//! The models each agent offers. Asking is free: it never reaches a model.

use serde_json::Value;

use crate::agents::{AgentKind, explain};
use crate::usage::{ask, talk};

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// What a flow file and the command line call it.
    pub id: String,
    pub name: String,
    pub about: String,
}

/// Asks an agent for its models. Blocks, so call it from a background thread.
pub fn read(agent: AgentKind) -> Result<Vec<Model>, String> {
    let models = match agent {
        AgentKind::Claude => {
            let args = [
                "-p",
                "--input-format=stream-json",
                "--output-format=stream-json",
                "--verbose",
                "--no-session-persistence",
                // The person's own hooks are for real sessions.
                "--settings={\"disableAllHooks\":true}",
            ];
            let answer = ask(agent, &args, CLAUDE_QUESTION, |line| {
                line["type"] == "control_response"
            })?;
            claude_models(&answer["response"]["response"]["models"])
        }
        AgentKind::ChatGpt => {
            let answer = ask(agent, &["app-server"], CODEX_QUESTION, |line| {
                line["id"] == 2
            })?;
            if let Some(error) = answer["error"]["message"].as_str() {
                return Err(explain(agent, error));
            }
            codex_models(&answer["result"]["data"])
        }
        AgentKind::Grok => {
            let mut models = vec![];
            talk(agent, &["models"], "", |line| {
                models.extend(grok_model(line));
                false
            })?;
            models
        }
    };
    if models.is_empty() {
        return Err(format!("{} did not list its models.", agent.label()));
    }
    Ok(models)
}

const CLAUDE_QUESTION: &str = r#"{"type":"control_request","request_id":"models","request":{"subtype":"initialize"}}
"#;

const CODEX_QUESTION: &str = r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"motto","version":"0.1.0"}}}
{"method":"initialized"}
{"id":2,"method":"model/list","params":{}}
"#;

fn claude_models(list: &Value) -> Vec<Model> {
    let models = list.as_array().into_iter().flatten();
    models
        // Leaving the model out of a flow file means the same.
        .filter(|m| m["value"] != "default")
        .filter_map(|m| model(&m["value"], &m["displayName"], &m["description"]))
        .collect()
}

fn codex_models(list: &Value) -> Vec<Model> {
    let models = list.as_array().into_iter().flatten();
    models
        .filter(|m| m["hidden"] != true)
        .filter_map(|m| model(&m["model"], &m["displayName"], &m["description"]))
        .collect()
}

fn model(id: &Value, name: &Value, about: &Value) -> Option<Model> {
    let id = id.as_str().filter(|id| !id.is_empty())?;
    Some(Model {
        id: id.into(),
        name: name.as_str().unwrap_or(id).into(),
        about: about.as_str().unwrap_or_default().into(),
    })
}

/// Reads lines such as `  * grok-4.6 (default)` and `  - grok-4.5`.
fn grok_model(line: &str) -> Option<Model> {
    let line = line.trim();
    let line = line.strip_prefix("* ").or(line.strip_prefix("- "))?;
    let id = line.split_whitespace().next()?;
    Some(Model {
        id: id.into(),
        name: id.into(),
        about: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Recorded from the real command line tools and shortened.
    #[test]
    fn reads_each_list() {
        let claude = claude_models(&json!([
            {"value": "default", "displayName": "Default (recommended)", "description": "x"},
            {"value": "opus", "displayName": "Opus 5.5", "description": "Best for everyday"},
        ]));
        assert_eq!(claude.len(), 1);
        assert_eq!((&*claude[0].id, &*claude[0].name), ("opus", "Opus 5.5"));

        let codex = codex_models(&json!([
            {"id": "a", "model": "gpt-6.2-sol", "displayName": "GPT-6.2-Sol", "hidden": false},
            {"id": "b", "model": "secret", "displayName": "Secret", "hidden": true},
        ]));
        assert_eq!(codex.len(), 1);
        assert_eq!(codex[0].id, "gpt-6.2-sol");

        let text = "You are not authenticated.\n\nDefault model: grok-4.6\n\nAvailable models:\n  * grok-4.6 (default)\n  - grok-4.5\n";
        let ids: Vec<_> = text.lines().filter_map(grok_model).map(|m| m.id).collect();
        assert_eq!(ids, ["grok-4.6", "grok-4.5"]);
    }
}
