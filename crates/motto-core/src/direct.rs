//! A chat with one model and no diagram. It is saved like any other chat, with an id such as
//! `one:claude:opus` where the name of a diagram would be.

use indexmap::IndexMap;

use crate::agents::{Access, AgentKind};
use crate::flow::{AgentStep, Flow, Step};

/// No diagram has it in its name, because file names cannot.
const MARK: &str = "one:";
const STEP: &str = "chat";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Direct {
    pub agent: AgentKind,
    /// `None` for whatever the agent is set to use.
    pub model: Option<String>,
}

impl Direct {
    pub fn id(&self) -> String {
        let agent = self.agent.id();
        match &self.model {
            Some(model) => format!("{MARK}{agent}:{model}"),
            None => format!("{MARK}{agent}"),
        }
    }

    /// `None` when `id` is the name of a diagram.
    pub fn parse(id: &str) -> Option<Self> {
        let rest = id.strip_prefix(MARK)?;
        let (agent, model) = match rest.split_once(':') {
            Some((agent, model)) => (agent, Some(model.to_owned())),
            None => (rest, None),
        };
        let agent = AgentKind::ALL.into_iter().find(|a| a.id() == agent)?;
        Some(Self { agent, model })
    }

    /// The one step that a diagram for this would have.
    pub fn flow(&self, name: &str) -> Flow {
        let step = Step::Agent(AgentStep {
            agent: self.agent,
            prompt: "{{input}}".into(),
            access: Access::Edit,
            model: self.model.clone(),
            next: None,
            on_error: None,
        });
        Flow {
            name: name.into(),
            description: String::new(),
            start: STEP.into(),
            max_steps: 1,
            steps: IndexMap::from([(STEP.to_owned(), step)]),
            layout: IndexMap::new(),
        }
    }
}

/// What a conversation with an agent is kept under. Another model of the same agent goes on
/// with it.
pub(crate) fn family(id: &str) -> String {
    match Direct::parse(id) {
        Some(direct) => format!("{MARK}{}", direct.agent.id()),
        None => id.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_says_the_agent_and_model() {
        for (id, model) in [("one:claude", None), ("one:claude:a/b:c", Some("a/b:c"))] {
            let direct = Direct::parse(id).unwrap();
            assert_eq!(direct.model.as_deref(), model);
            assert_eq!(direct.id(), id);
            assert_eq!(family(id), "one:claude");
        }
        assert_eq!(Direct::parse("router"), None);
        assert_eq!(Direct::parse("one:nobody"), None);
        assert_eq!(family("router"), "router");
    }
}
