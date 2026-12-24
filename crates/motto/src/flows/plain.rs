//! Says in plain words what agents did, what they answered, and where a diagram went next.

use std::collections::HashSet;

use motto_core::agents::{Did, Progress};
use motto_core::engine;
use motto_core::flow::{END, EdgeKind};
use serde_json::Value;

/// `good_enough` becomes `Good enough`.
pub(super) fn human(name: &str) -> String {
    let words = name.replace(['_', '-'], " ");
    let mut letters = words.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => words,
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One thing an agent did: an icon, what it did, and to what.
pub(super) fn action(did: Did, detail: &str) -> (&'static str, &'static str, &str) {
    let some = !detail.is_empty();
    let (icon, verb) = match did {
        Did::Read => ("file-text", "Read"),
        Did::Edit if some => ("pencil", "Edited"),
        Did::Edit => ("pencil", "Edited files"),
        Did::Run => ("terminal", "Ran"),
        Did::Search if some => ("search", "Searched for"),
        Did::Search => ("search", "Searched the files"),
        Did::Web if detail.starts_with("http") => ("globe", "Opened"),
        Did::Web if some => ("globe", "Searched the web for"),
        Did::Web => ("globe", "Searched the web"),
        Did::Image => ("image", "Made an image"),
        Did::Other => ("wrench", "Used"),
    };
    (icon, verb, detail)
}

/// What an agent is doing now, in one line.
pub(super) fn doing(work: &[Progress]) -> String {
    match work.last() {
        None => "Thinking".into(),
        Some(Progress::Text(text)) => first_line(text),
        Some(Progress::Action { did, detail }) => {
            let (_, verb, detail) = action(*did, detail);
            format!("{verb} {detail}").trim_end().to_owned()
        }
    }
}

/// All of an agent's work in one line, such as `Read 4 files, ran 1 command`.
pub(super) fn summary(work: &[Progress]) -> String {
    let of = |kind: Did| {
        work.iter().filter_map(move |progress| match progress {
            Progress::Action { did, detail } if *did == kind => Some(detail.as_str()),
            _ => None,
        })
    };
    // The same file read twice is one file.
    let files = |kind| of(kind).collect::<HashSet<_>>().len();
    let parts = [
        ("read", files(Did::Read), "file", "files"),
        ("edited", files(Did::Edit), "file", "files"),
        ("ran", of(Did::Run).count(), "command", "commands"),
        ("did", of(Did::Search).count(), "search", "searches"),
        ("did", of(Did::Web).count(), "web lookup", "web lookups"),
        ("made", of(Did::Image).count(), "image", "images"),
        ("used", of(Did::Other).count(), "other tool", "other tools"),
    ];
    let parts: Vec<_> = parts
        .into_iter()
        .filter(|(_, n, ..)| *n > 0)
        .map(|(verb, n, one, many)| format!("{verb} {}", count(n, one, many)))
        .collect();
    human(&parts.join(", "))
}

/// The answer as JSON, when that is all it is. Agents also wrap it in a code block.
fn fields(text: &str) -> Option<serde_json::Map<String, Value>> {
    let text = text.trim();
    let inner = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .unwrap_or(text);
    serde_json::from_str(inner.trim()).ok()
}

/// A value in one line.
fn line(value: &Value) -> String {
    match value {
        Value::Null => "none".into(),
        Value::Bool(yes) => if *yes { "yes" } else { "no" }.into(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(line).collect::<Vec<_>>().join(", "),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| format!("{}: {}", human(key), line(value)))
            .collect::<Vec<_>>()
            .join(" · "),
        number => number.to_string(),
    }
}

/// An answer as Markdown. Conditions need JSON, but people should not have to read it.
pub(super) fn readable(text: &str) -> String {
    let Some(map) = fields(text) else {
        return text.to_owned();
    };
    let parts: Vec<_> = map
        .iter()
        .map(|(key, value)| {
            let key = human(key);
            match value {
                Value::Array(items) if items.is_empty() => format!("**{key}:** none"),
                Value::Array(items) => {
                    let items: Vec<_> = items
                        .iter()
                        .map(|item| format!("- {}", line(item).replace('\n', "\n  ")))
                        .collect();
                    format!("**{key}:**\n\n{}", items.join("\n"))
                }
                value => format!("**{key}:** {}", line(value)),
            }
        })
        .collect();
    parts.join("\n\n")
}

/// The first line of Markdown, without its marks.
fn first_line(text: &str) -> String {
    let line = engine::title(text).replace(['`', '*'], "");
    line.trim_start_matches(['#', ' ']).to_owned()
}

/// An answer in one line.
pub(super) fn preview(text: &str) -> String {
    let Some(map) = fields(text) else {
        return first_line(text);
    };
    let parts: Vec<_> = map
        .iter()
        .map(|(key, value)| match value {
            Value::Array(items) => format!("{}: {}", human(key), items.len()),
            value => format!("{}: {}", human(key), first_line(&line(value))),
        })
        .collect();
    parts.join("  ·  ")
}

/// Where a diagram went, or `None` when it only went on to the next step. `again` says that
/// `to` ran before.
pub(super) fn decision(
    from: &str,
    to: &str,
    kind: Option<EdgeKind>,
    why: &str,
    again: bool,
) -> Option<String> {
    let goal = match to {
        END => "finished".to_owned(),
        to if again => format!("back to {}", human(to)),
        to => format!("on to {}", human(to)),
    };
    Some(match kind {
        Some(EdgeKind::Branch) => return None,
        _ if why == "Done" => return None,
        Some(EdgeKind::Error) => format!("{} had a problem, {goal}", human(from)),
        Some(EdgeKind::Next | EdgeKind::Reject) => format!("{why}, {goal}"),
        _ => format!("{}: {goal}", human(from)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_answers_read_like_text() {
        let answer = r#"{"pass": false, "problems": ["a.rs:1 is wrong", "b"], "left": []}"#;
        let text = readable(&format!("```json\n{answer}\n```"));
        assert!(text.contains("**Pass:** no"), "{text}");
        assert!(text.contains("- a.rs:1 is wrong\n- b"), "{text}");
        assert!(text.contains("**Left:** none"), "{text}");
        assert!(preview(answer).contains("Pass: no"));
        assert!(preview(answer).contains("Problems: 2"));
        // Anything else stays as it is.
        assert_eq!(readable("Use `{}` here"), "Use `{}` here");
        assert_eq!(readable("[1, 2]"), "[1, 2]");
        assert_eq!(preview("## Plan: **do** it\nmore"), "Plan: do it");
    }

    #[test]
    fn sums_up_work() {
        let did = |did, detail: &str| Progress::Action {
            did,
            detail: detail.into(),
        };
        let work = [
            did(Did::Read, "a.rs"),
            did(Did::Read, "a.rs"),
            Progress::Text("Hm".into()),
            did(Did::Run, "cargo test"),
            did(Did::Run, "cargo test"),
        ];
        assert_eq!(summary(&work), "Read 1 file, ran 2 commands");
        assert_eq!(doing(&work), "Ran cargo test");
        assert_eq!(summary(&[]), "");
    }

    #[test]
    fn decisions_are_plain() {
        let said = |to, kind, why, again| decision("good_enough", to, Some(kind), why, again);
        assert_eq!(said("review", EdgeKind::Next, "Done", false), None);
        assert_eq!(
            said("build", EdgeKind::If(1), "build.runs < 3  (…)", true).as_deref(),
            Some("Good enough: back to Build")
        );
        assert_eq!(
            said("ask_me", EdgeKind::Else, "No condition was true", false).as_deref(),
            Some("Good enough: on to Ask me")
        );
        assert_eq!(
            said("build", EdgeKind::Next, "You approved", true).as_deref(),
            Some("You approved, back to Build")
        );
        assert_eq!(
            said(END, EdgeKind::If(0), "x", false).as_deref(),
            Some("Good enough: finished")
        );
    }
}
