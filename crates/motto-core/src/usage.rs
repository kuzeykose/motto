//! What is left of each agent's plan.
//!
//! Asking is free: neither question below reaches a model.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone};
use serde_json::Value;

use crate::agents::{AgentKind, RUNNING, SHELL_PATH, explain, kill_group};

const PATIENCE: Duration = Duration::from_secs(20);

/// One limit of a plan, such as this week's.
#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub name: String,
    /// Percent of the limit that is left, 0 to 100.
    pub left: u8,
    /// When it starts over, such as `Dec 23 at 7:10pm`.
    pub resets: Option<String>,
}

/// How worried to be about a limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Low,
    Medium,
    Ok,
}

impl Limit {
    pub fn level(&self) -> Level {
        match self.left {
            0..=10 => Level::Low,
            11..=25 => Level::Medium,
            _ => Level::Ok,
        }
    }
}

/// Asks an agent what is left. Blocks, so call it from a background thread.
/// An error is a sentence to show in place of the limits.
pub fn read(agent: AgentKind) -> Result<Vec<Limit>, String> {
    let limits = match agent {
        AgentKind::Claude => {
            let args = [
                "-p",
                "/usage",
                "--output-format",
                "json",
                "--no-session-persistence",
            ];
            let answer = ask(agent, &args, "", |line| line["type"] == "result")?;
            let text = answer["result"].as_str().unwrap_or_default();
            if answer["is_error"] == true {
                return Err(explain(agent, text));
            }
            claude_limits(text)
        }
        AgentKind::ChatGpt => {
            let answer = ask(agent, &["app-server"], CODEX_QUESTION, |line| {
                line["id"] == 2
            })?;
            if let Some(error) = answer["error"]["message"].as_str() {
                return Err(explain(agent, error));
            }
            codex_limits(&answer["result"]["rateLimits"])
        }
        AgentKind::Grok => return Err("Grok does not report what is left.".into()),
    };
    if limits.is_empty() {
        return Err(format!("{} did not report any plan limits.", agent.label()));
    }
    Ok(limits)
}

const CODEX_QUESTION: &str = r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"motto","version":"0.1.0"}}}
{"method":"initialized"}
{"id":2,"method":"account/rateLimits/read"}
"#;

/// Starts an agent's CLI and returns the first line of JSON that is `wanted`.
pub(crate) fn ask(
    agent: AgentKind,
    args: &[&str],
    input: &str,
    wanted: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let mut answer = None;
    talk(agent, args, input, |line| {
        answer = serde_json::from_str(line).ok().filter(&wanted);
        answer.is_some()
    })?;
    answer.ok_or_else(|| no_answer(agent))
}

fn no_answer(agent: AgentKind) -> String {
    format!("{} did not answer.", agent.label())
}

/// Starts an agent's CLI and reads what it prints, until `enough` or its end.
pub(crate) fn talk(
    agent: AgentKind,
    args: &[&str],
    input: &str,
    mut enough: impl FnMut(&str) -> bool,
) -> Result<(), String> {
    let program = agent
        .find()
        .ok_or_else(|| format!("The {} command line agent is not installed.", agent.label()))?;
    let mut command = Command::new(&program);
    if let Some(path) = &*SHELL_PATH {
        command.env("PATH", path);
    }
    let mut child = command
        .args(args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", program.display()))?;
    let group = child.id() as i32;
    RUNNING.lock().unwrap().insert(group);

    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(input.as_bytes());
    // The app server quits when its input closes, so keep that open until it has answered.
    let stdin = (!input.is_empty()).then_some(stdin);

    let stdout = BufReader::new(child.stdout.take().unwrap());
    let (tx, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in stdout.lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + PATIENCE;
    let result = loop {
        match lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) if enough(&line) => break Ok(()),
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => break Err(no_answer(agent)),
        }
    };
    drop(stdin);
    kill_group(group);
    let _ = child.wait();
    RUNNING.lock().unwrap().remove(&group);
    result
}

/// Reads lines such as
/// `Current week (all models): 4% used · day 1 of 7 · resets Dec 30 at 5am (Europe/Paris)`.
fn claude_limits(text: &str) -> Vec<Limit> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.trim().strip_prefix("Current ")?.split_once(": ")?;
            let (used, rest) = rest.split_once("% used")?;
            let mut name = name.to_owned();
            name.get_mut(..1)?.make_ascii_uppercase();
            Some(Limit {
                name,
                left: left(used.trim().parse().ok()?),
                resets: rest
                    .split_once("resets ")
                    // The time is already local, so its zone adds nothing.
                    .map(|(_, time)| time.split(" (").next().unwrap_or(time).trim().to_owned()),
            })
        })
        .collect()
}

fn codex_limits(limits: &Value) -> Vec<Limit> {
    ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let limit = &limits[key];
            Some(Limit {
                name: window(limit["windowDurationMins"].as_u64()),
                left: left(limit["usedPercent"].as_f64()?),
                resets: limit["resetsAt"]
                    .as_i64()
                    .and_then(|at| Local.timestamp_opt(at, 0).single())
                    .map(|at| at.format("%b %-d at %-I:%M%P").to_string()),
            })
        })
        .collect()
}

fn window(minutes: Option<u64>) -> String {
    match minutes {
        Some(10_080) => "Week".into(),
        Some(m) if m >= 1_440 => format!("{} days", m / 1_440),
        Some(m) if m >= 60 => format!("{} hours", m / 60),
        Some(m) => format!("{m} minutes"),
        None => "Plan".into(),
    }
}

fn left(used: f64) -> u8 {
    (100. - used).clamp(0., 100.).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_change_at_10_and_25() {
        let level = |left| {
            Limit {
                name: String::new(),
                left,
                resets: None,
            }
            .level()
        };
        assert_eq!(level(0), Level::Low);
        assert_eq!(level(10), Level::Low);
        assert_eq!(level(11), Level::Medium);
        assert_eq!(level(25), Level::Medium);
        assert_eq!(level(26), Level::Ok);
        assert_eq!(level(100), Level::Ok);
    }

    #[test]
    fn reads_claude_limits() {
        let text = "You are currently using your subscription\n\n\
            Current session: 2% used · 6m of 5h · resets Dec 23 at 7:10pm (America/New_York)\n\
            Current week (all models): 100% used\n\n\
            Last 24h · 154 requests\n  80%  Check: 5% used";
        let limit = |name: &str, left, resets: Option<&str>| Limit {
            name: name.into(),
            left,
            resets: resets.map(Into::into),
        };
        assert_eq!(
            claude_limits(text),
            [
                limit("Session", 98, Some("Dec 23 at 7:10pm")),
                limit("Week (all models)", 0, None),
            ]
        );
        assert!(claude_limits("You are using an API key").is_empty());
    }

    #[test]
    fn reads_codex_limits() {
        let value = serde_json::json!({
            "primary": {"usedPercent": 2, "windowDurationMins": 300, "resetsAt": 1798070301},
            "secondary": {"usedPercent": 129.4, "windowDurationMins": 10080, "resetsAt": null},
        });
        let limits = codex_limits(&value);
        assert_eq!((limits[0].name.as_str(), limits[0].left), ("5 hours", 98));
        assert!(limits[0].resets.as_ref().unwrap().starts_with("Dec 2"));
        assert_eq!((limits[1].name.as_str(), limits[1].left), ("Week", 0));
        assert_eq!(limits[1].resets, None);
        // Some plans have one limit, or none.
        assert!(codex_limits(&serde_json::json!({"primary": null})).is_empty());
    }
}
