//! Gives each new chat a short name.

use gpui::{AppContext, Context};
use motto_core::history;

use super::Flows;
use super::needs::title;

impl Flows {
    /// Has a small model name the chat in `key`, which just got its folder. Until then, and when
    /// that fails, lists show its first message.
    pub(super) fn name_chat(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(chat) = self.chat(key) else { return };
        let Some(id) = chat.id() else { return };
        let (project, request) = (self.project.clone(), chat.view.request.clone());
        let task = cx.background_spawn(async move {
            let name = history::suggest_name(&project, &request)?;
            history::rename(&project, &id, &name).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            if task.await.is_ok() {
                let _ = this.update(cx, |this, cx| this.reload_runs(cx));
            }
        })
        .detach();
    }

    /// What lists call a chat.
    pub fn name_of(&self, id: &str) -> Option<String> {
        let mut rows = self.runs.rows.iter().chain(self.archived.iter().flatten());
        let row = rows.find(|row| row.id == id)?;
        Some(match row.request.as_str() {
            "" => row.flow_name.clone(),
            request => request.to_owned(),
        })
    }

    /// What the chat on screen started with, if it is this one.
    pub fn first_line(&self, id: &str) -> Option<String> {
        let shown = self.shown_id().is_some_and(|shown| shown == id);
        self.shown().filter(|_| shown).map(title)
    }
}
