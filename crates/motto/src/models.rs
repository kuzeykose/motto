//! The models each agent offers, asked for once and shared by every diagram.

use std::collections::{HashMap, HashSet};

use gpui::{AppContext, Context};
use motto_core::agents::AgentKind;
use motto_core::models::{self, Model};

#[derive(Default)]
pub struct Models {
    /// The last answer. It stays up while a newer one is on its way.
    lists: HashMap<AgentKind, Result<Vec<Model>, String>>,
    asking: HashSet<AgentKind>,
    /// Why the last asking failed, for an agent whose older list was kept.
    slipped: HashMap<AgentKind, String>,
}

impl Models {
    /// `None` until the agent has answered.
    pub fn list(&self, agent: AgentKind) -> Option<&Result<Vec<Model>, String>> {
        // An old error is not shown while a retry runs. A list that worked stays.
        match self.lists.get(&agent) {
            Some(Err(_)) if self.asking.contains(&agent) => None,
            list => list,
        }
    }

    /// Set when the list shown is older than the last asking, which failed.
    pub fn out_of_date(&self, agent: AgentKind) -> Option<&str> {
        self.slipped.get(&agent).map(String::as_str)
    }

    /// What to call a model: its name if the agent told it, else its id.
    pub fn name(&self, agent: AgentKind, id: &str) -> String {
        let list = self.list(agent).and_then(|list| list.as_ref().ok());
        list.and_then(|list| list.iter().find(|m| m.id == id))
            .map_or_else(|| id.to_owned(), |m| m.name.clone())
    }

    /// Asks an agent, unless it has answered or is being asked. An error is asked again.
    pub fn ask(&mut self, agent: AgentKind, cx: &mut Context<Self>) {
        if matches!(self.lists.get(&agent), Some(Ok(_))) {
            return;
        }
        self.again(agent, cx);
    }

    /// Asks an agent again, unless it is being asked. The old list stays until the answer.
    pub fn again(&mut self, agent: AgentKind, cx: &mut Context<Self>) {
        if !self.asking.insert(agent) {
            return;
        }
        let task = cx.background_spawn(async move { models::read(agent) });
        cx.spawn(async move |this, cx| {
            let list = task.await;
            let _ = this.update(cx, |this, cx| {
                this.asking.remove(&agent);
                // A slip of the agent does not take away a list that worked.
                // It is remembered, so a page can say the list may be out of date.
                this.slipped.remove(&agent);
                match list {
                    Err(why) if matches!(this.lists.get(&agent), Some(Ok(_))) => {
                        this.slipped.insert(agent, why);
                    }
                    list => {
                        this.lists.insert(agent, list);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
