//! The flow file: steps, and the edges between them.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde::Deserialize;

use crate::agents::{Access, AgentKind};
use crate::expr;

/// The reserved target that finishes a run.
pub const END: &str = "end";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flow {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub start: String,
    /// Stops a loop that never meets its exit condition.
    #[serde(default = "default_max_steps")]
    pub max_steps: usize,
    pub steps: IndexMap<String, Step>,
    /// Where the builder put each step, and `end`. Without a place for every step, the
    /// diagram places the steps itself.
    #[serde(default)]
    pub layout: IndexMap<String, Position>,
}

/// The top left corner of a step in the diagram.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub x: f32,
    pub y: f32,
}

fn default_max_steps() -> usize {
    30
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Step {
    Agent(AgentStep),
    Choice(ChoiceStep),
    Parallel(ParallelStep),
    Manager(ManagerStep),
    Approval(ApprovalStep),
}

/// One agent, one task.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentStep {
    pub agent: AgentKind,
    pub prompt: String,
    #[serde(default)]
    pub access: Access,
    pub model: Option<String>,
    pub next: Option<String>,
    pub on_error: Option<String>,
}

/// The first `when` whose condition is true decides what is next.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceStep {
    pub when: Vec<When>,
    pub default: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    #[serde(rename = "if")]
    pub condition: String,
    pub next: String,
}

/// Runs agent steps at the same time, then continues once all are done.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParallelStep {
    pub branches: Vec<String>,
    pub next: Option<String>,
    pub on_error: Option<String>,
}

/// One agent that decides, round by round, what the others should do.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagerStep {
    pub agent: AgentKind,
    pub prompt: String,
    #[serde(default = "all_agents")]
    pub workers: Vec<AgentKind>,
    /// What workers may do. The manager itself is always read-only.
    #[serde(default)]
    pub access: Access,
    #[serde(default = "default_max_rounds")]
    pub max_rounds: usize,
    pub model: Option<String>,
    pub next: Option<String>,
    pub on_error: Option<String>,
}

fn all_agents() -> Vec<AgentKind> {
    AgentKind::ALL.to_vec()
}

fn default_max_rounds() -> usize {
    6
}

/// Waits for the person to say yes.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalStep {
    pub message: String,
    pub next: Option<String>,
    pub on_reject: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EdgeKind {
    Next,
    /// Index into [`ChoiceStep::when`].
    If(usize),
    Else,
    Branch,
    Error,
    Reject,
}

impl EdgeKind {
    /// A short name that is saved in run logs, such as `next` or `if:1`.
    pub fn code(self) -> String {
        match self {
            Self::Next => "next".into(),
            Self::If(i) => format!("if:{i}"),
            Self::Else => "else".into(),
            Self::Branch => "branch".into(),
            Self::Error => "error".into(),
            Self::Reject => "reject".into(),
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "next" => Self::Next,
            "else" => Self::Else,
            "branch" => Self::Branch,
            "error" => Self::Error,
            "reject" => Self::Reject,
            _ => Self::If(code.strip_prefix("if:")?.parse().ok()?),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
}

/// Changes which agent and model a step uses, and nothing else in the file: comments and
/// order stay. No model means the agent's own default.
pub fn set_agent(
    source: &str,
    step: &str,
    agent: AgentKind,
    model: Option<&str>,
) -> Result<String, String> {
    let mut file: toml_edit::DocumentMut = source
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let table = file
        .get_mut("steps")
        .and_then(|steps| steps.get_mut(step))
        .and_then(|step| step.as_table_like_mut())
        .filter(|table| table.contains_key("agent"))
        .ok_or_else(|| format!("`{step}` has no agent"))?;
    let set = |table: &mut dyn toml_edit::TableLike, key: &str, text: &str| {
        let mut value = toml_edit::Value::from(text);
        // A comment after the old value belongs to the line, so it stays.
        if let Some(old) = table.get(key).and_then(|item| item.as_value()) {
            *value.decor_mut() = old.decor().clone();
        }
        table.insert(key, toml_edit::Item::Value(value));
    };
    set(table, "agent", agent.id());
    match model {
        Some(model) => set(table, "model", model),
        None => {
            table.remove("model");
        }
    }
    // A new key goes last. Next to the agent is easier to read.
    if let Some(table) = file["steps"][step].as_table_mut() {
        let keys: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
        let place = |key: &str| {
            let key = if key == "model" { "agent" } else { key };
            keys.iter().position(|k| k == key)
        };
        table.sort_values_by(|a, _, b, _| {
            (place(a.get()), a.get() == "model").cmp(&(place(b.get()), b.get() == "model"))
        });
    }
    let changed = file.to_string();
    Flow::parse(&changed)?;
    Ok(changed)
}

impl Step {
    /// What can leave this step, left to right. A person drags a line from one of these.
    pub fn ports(&self) -> Vec<EdgeKind> {
        match self {
            Step::Agent(_) | Step::Manager(_) => vec![EdgeKind::Next, EdgeKind::Error],
            Step::Choice(s) => (0..s.when.len())
                .map(EdgeKind::If)
                .chain([EdgeKind::Else])
                .collect(),
            Step::Parallel(_) => vec![EdgeKind::Branch, EdgeKind::Next, EdgeKind::Error],
            Step::Approval(_) => vec![EdgeKind::Next, EdgeKind::Reject],
        }
    }
}

impl Flow {
    pub fn parse(source: &str) -> Result<Self, String> {
        let flow: Flow = toml::from_str(source).map_err(|e| e.to_string())?;
        flow.validate()?;
        Ok(flow)
    }

    fn validate(&self) -> Result<(), String> {
        self.check_target("start", &self.start)?;
        if let Some(id) = self
            .layout
            .keys()
            .find(|id| *id != END && !self.steps.contains_key(*id))
        {
            return Err(format!("`layout` places `{id}`, which is not a step"));
        }
        if self.start == END {
            return Err("`start` must name a step".into());
        }
        for (id, step) in &self.steps {
            if !expr::is_ident(id) || id == END || id == "input" {
                return Err(format!(
                    "`{id}` cannot be a step name: use letters, digits, - and _, but not `end` or `input`"
                ));
            }
            match step {
                Step::Agent(s) => self.check_template(id, &s.prompt)?,
                Step::Manager(s) => {
                    self.check_template(id, &s.prompt)?;
                    if s.workers.is_empty() || s.max_rounds == 0 {
                        return Err(format!("`{id}` needs at least one worker and one round"));
                    }
                }
                Step::Approval(s) => self.check_template(id, &s.message)?,
                Step::Choice(s) => {
                    for when in &s.when {
                        let condition = expr::parse(&when.condition)
                            .map_err(|e| format!("`{id}` has a bad condition: {e}"))?;
                        for path in condition.paths() {
                            self.check_path(id, path)?;
                        }
                    }
                }
                Step::Parallel(s) => {
                    let mut seen = HashSet::new();
                    if s.branches.is_empty() {
                        return Err(format!("`{id}` needs at least one branch"));
                    }
                    for branch in &s.branches {
                        match self.steps.get(branch) {
                            Some(Step::Agent(b)) if b.next.is_none() && b.on_error.is_none() => {}
                            Some(Step::Agent(_)) => {
                                return Err(format!(
                                    "`{branch}` is a branch of `{id}`, so put `next` and `on_error` on `{id}`"
                                ));
                            }
                            _ => {
                                return Err(format!(
                                    "`{id}` branch `{branch}` must be an agent step"
                                ));
                            }
                        }
                        if !seen.insert(branch) {
                            return Err(format!("`{id}` lists `{branch}` twice"));
                        }
                    }
                }
            }
        }
        for edge in self.edges() {
            self.check_target(&edge.from, &edge.to)?;
            let is_branch = |id: &str| {
                self.steps
                    .values()
                    .any(|s| matches!(s, Step::Parallel(p) if p.branches.iter().any(|b| b == id)))
            };
            if edge.kind != EdgeKind::Branch && is_branch(&edge.to) {
                return Err(format!(
                    "`{}` points to `{}`, which only runs as a parallel branch",
                    edge.from, edge.to
                ));
            }
        }
        Ok(())
    }

    fn check_target(&self, from: &str, to: &str) -> Result<(), String> {
        if to == END || self.steps.contains_key(to) {
            Ok(())
        } else {
            Err(format!("`{from}` points to `{to}`, which is not a step"))
        }
    }

    fn check_template(&self, id: &str, template: &str) -> Result<(), String> {
        let paths = expr::template_paths(template).map_err(|e| format!("`{id}`: {e}"))?;
        paths.iter().try_for_each(|path| self.check_path(id, path))
    }

    fn check_path(&self, id: &str, path: &[String]) -> Result<(), String> {
        const FIELDS: [&str; 5] = ["output", "ok", "json", "runs", "files"];
        let full = path.join(".");
        if path[0] == "input" {
            return if path.len() == 1 {
                Ok(())
            } else {
                Err(format!("`{id}` uses `{full}`, but `input` is plain text"))
            };
        }
        if !self.steps.contains_key(&path[0]) {
            return Err(format!(
                "`{id}` uses `{full}`, but there is no step `{}`",
                path[0]
            ));
        }
        match path.get(1) {
            Some(field) if FIELDS.contains(&field.as_str()) => Ok(()),
            _ => Err(format!(
                "`{id}` uses `{full}`: pick one of {}",
                FIELDS.map(|f| format!("{}.{f}", path[0])).join(", ")
            )),
        }
    }

    /// Whether every step has a place of its own.
    pub fn is_placed(&self) -> bool {
        !self.steps.is_empty() && self.steps.keys().all(|id| self.layout.contains_key(id))
    }

    /// The parallel step that runs this one as a branch.
    pub fn parallel_of(&self, id: &str) -> Option<&str> {
        self.steps.iter().find_map(|(name, step)| match step {
            Step::Parallel(p) if p.branches.iter().any(|b| b == id) => Some(name.as_str()),
            _ => None,
        })
    }

    /// Whether any step may change files.
    pub fn writes(&self) -> bool {
        self.steps.values().any(|step| match step {
            Step::Agent(step) => step.access != Access::Read,
            Step::Manager(step) => step.access != Access::Read,
            _ => false,
        })
    }

    /// Every way the run can move. Branches lead to the step after the parallel.
    pub fn edges(&self) -> Vec<Edge> {
        let mut edges = Vec::new();
        let mut add = |from: &str, to: &str, kind| {
            edges.push(Edge {
                from: from.into(),
                to: to.into(),
                kind,
            })
        };
        let or_end = |target: &Option<String>| target.clone().unwrap_or(END.into());
        let branches: HashSet<&String> = self
            .steps
            .values()
            .filter_map(|s| match s {
                Step::Parallel(p) => Some(&p.branches),
                _ => None,
            })
            .flatten()
            .collect();
        for (id, step) in &self.steps {
            let on_error = match step {
                Step::Agent(s) => {
                    if !branches.contains(id) {
                        add(id, &or_end(&s.next), EdgeKind::Next);
                    }
                    &s.on_error
                }
                Step::Manager(s) => {
                    add(id, &or_end(&s.next), EdgeKind::Next);
                    &s.on_error
                }
                Step::Choice(s) => {
                    for (i, when) in s.when.iter().enumerate() {
                        add(id, &when.next, EdgeKind::If(i));
                    }
                    add(id, &s.default, EdgeKind::Else);
                    &None
                }
                Step::Parallel(s) => {
                    for branch in &s.branches {
                        add(id, branch, EdgeKind::Branch);
                        add(branch, &or_end(&s.next), EdgeKind::Next);
                    }
                    &s.on_error
                }
                Step::Approval(s) => {
                    add(id, &or_end(&s.next), EdgeKind::Next);
                    add(id, &or_end(&s.on_reject), EdgeKind::Reject);
                    &None
                }
            };
            if let Some(target) = on_error {
                add(id, target, EdgeKind::Error);
            }
        }
        // An agent that is a branch of two parallel steps leaves for the same place twice. It
        // is one line, so it is drawn and picked as one.
        let mut seen = HashSet::new();
        edges.retain(|edge| seen.insert(edge.clone()));
        edges
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_are_explained() {
        let agent = |extra: &str| {
            format!(
                "name='x'\nstart='a'\n[steps.a]\ntype='agent'\nagent='claude'\nprompt='hi'\n{extra}"
            )
        };
        assert!(Flow::parse(&agent("")).is_ok());
        for (extra, expected) in [
            ("next='nope'", "not a step"),
            ("nxt='end'", "nxt"),
            (
                "[steps.c]\ntype='choice'\ndefault='end'\nwhen=[{if='b.ok',next='a'}]",
                "no step `b`",
            ),
            (
                "[steps.c]\ntype='choice'\ndefault='end'\nwhen=[{if='a.kind == 1',next='a'}]",
                "a.json",
            ),
            (
                "[steps.p]\ntype='parallel'\nbranches=['p']",
                "must be an agent step",
            ),
            (
                "[steps.end]\ntype='approval'\nmessage='x'",
                "cannot be a step name",
            ),
        ] {
            let error = Flow::parse(&agent(extra)).unwrap_err();
            assert!(error.contains(expected), "{extra}: {error}");
        }
    }

    #[test]
    fn a_shared_branch_has_one_line_to_what_follows() {
        let flow = Flow::parse(
            "name='x'\nstart='p'\n[steps.p]\ntype='parallel'\nbranches=['s']\nnext='x1'\n\
             [steps.q]\ntype='parallel'\nbranches=['s']\nnext='x1'\n\
             [steps.s]\ntype='agent'\nagent='grok'\nprompt='hi'\n\
             [steps.x1]\ntype='approval'\nmessage='a'\n",
        )
        .unwrap();
        let from_s = flow
            .edges()
            .into_iter()
            .filter(|e| e.from == "s" && e.to == "x1");
        assert_eq!(from_s.count(), 1);
    }

    #[test]
    fn a_new_model_leaves_the_rest_of_the_file_alone() {
        let source = "# my flow\nname = 'x'\nstart = 'a'\n\n[steps.a]\ntype = 'agent'\n\
            agent = \"claude\"       # claude, chatgpt or grok\nprompt = \"\"\"\nhi\n\"\"\"\n\n\
            # the check\n[steps.b]\ntype = 'approval'\nmessage = 'ok?'\n";
        let set = |source: &str, agent, model| set_agent(source, "a", agent, model).unwrap();
        let opus = set(source, AgentKind::Claude, Some("opus"));
        let expected = source.replace("or grok\n", "or grok\nmodel = \"opus\"\n");
        assert_eq!(opus, expected);
        let other = set(&opus, AgentKind::ChatGpt, Some("gpt-6.2-sol"));
        let expected = expected
            .replace("\"claude\"", "\"chatgpt\"")
            .replace("opus", "gpt-6.2-sol");
        assert_eq!(other, expected);
        assert_eq!(set(&other, AgentKind::Claude, None), source);
        assert!(set_agent(source, "b", AgentKind::Grok, None).is_err());

        let inline = "name='x'\nstart='a'\nsteps = {a = {type='agent', agent='grok', prompt=''}}\n";
        let flow = Flow::parse(&set(inline, AgentKind::Claude, Some("haiku"))).unwrap();
        assert!(matches!(&flow.steps["a"], Step::Agent(s) if s.model.as_deref() == Some("haiku")));
    }
}
