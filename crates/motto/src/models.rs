//! The models each agent offers, asked for once and shared by every diagram.

use std::collections::HashMap;

use gpui::{AppContext, Context};
use motto_core::agents::AgentKind;
use motto_core::models::{self, Model};

#[derive(Default)]
pub struct Models {
    /// `None` while the agent is being asked.
    lists: HashMap<AgentKind, Option<Result<Vec<Model>, String>>>,
}

impl Models {
    /// `None` until the agent has answered.
    pub fn list(&self, agent: AgentKind) -> Option<&Result<Vec<Model>, String>> {
        self.lists.get(&agent)?.as_ref()
    }

    /// What to call a model: its name if the agent told it, else its id.
    pub fn name(&self, agent: AgentKind, id: &str) -> String {
        let list = self.list(agent).and_then(|list| list.as_ref().ok());
        list.and_then(|list| list.iter().find(|m| m.id == id))
            .map_or_else(|| id.to_owned(), |m| m.name.clone())
    }

    /// Asks an agent, unless it has answered or is being asked. An error is asked again.
    pub fn ask(&mut self, agent: AgentKind, cx: &mut Context<Self>) {
        if !matches!(self.lists.get(&agent), None | Some(Some(Err(_)))) {
            return;
        }
        self.lists.insert(agent, None);
        let task = cx.background_spawn(async move { models::read(agent) });
        cx.spawn(async move |this, cx| {
            let list = task.await;
            let _ = this.update(cx, |this, cx| {
                this.lists.insert(agent, Some(list));
                cx.notify();
            });
        })
        .detach();
    }
}
