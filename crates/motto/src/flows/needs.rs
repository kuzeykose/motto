//! The chats that want the person's attention.

use gpui::{App, Context, EventEmitter, Hsla};
use gpui_component::ActiveTheme;

use motto_core::history;

use super::{Chat, Flows, RunView};
use crate::diagram::State;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    Waiting,
    Failed,
    Finished,
    /// The person marked it themself.
    Marked,
}

impl Why {
    pub fn label(self) -> &'static str {
        match self {
            Why::Waiting => "Needs your answer",
            Why::Failed => "Failed",
            Why::Finished => "Finished",
            Why::Marked => "Marked as unread",
        }
    }

    /// The color of its light.
    pub fn color(self, cx: &App) -> Hsla {
        match self {
            Why::Failed => cx.theme().danger,
            Why::Finished => cx.theme().success,
            Why::Waiting | Why::Marked => cx.theme().info,
        }
    }
}

/// A chat that waits for an answer, or ended and was not looked at since.
#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    /// The chat's id.
    pub id: String,
    pub title: String,
    pub why: Why,
}

/// A chat just started to need the person.
pub struct Told(pub Need);

impl EventEmitter<Told> for Flows {}

impl Need {
    /// `None` when it has no folder yet, since then it cannot be opened later either.
    fn of(chat: &Chat, why: Why) -> Option<Self> {
        Some(Self {
            id: chat.id()?,
            title: title(&chat.view),
            why,
        })
    }
}

/// The first line of the chat's first message.
pub(super) fn title(run: &RunView) -> String {
    let mut lines = run.request.lines().map(str::trim);
    let first = lines.find(|line| !line.is_empty());
    first.unwrap_or(&run.flow_name).to_owned()
}

impl Flows {
    /// The ones that wait come first, then the ones that ended, newest first.
    pub fn needs(&self) -> Vec<Need> {
        let waiting = self
            .chats
            .iter()
            .filter(|chat| chat.state() == Some(State::Waiting))
            .filter_map(|chat| Need::of(chat, Why::Waiting));
        let mut needs: Vec<_> = waiting.chain(self.unseen.iter().rev().cloned()).collect();
        // The chat may have got its name since.
        for need in &mut needs {
            if let Some(name) = self.name_of(&need.id) {
                need.title = name;
            }
        }
        needs
    }

    /// Looks at what a chat just became. One that the person stopped is no news to them.
    pub(super) fn tell(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(chat) = self.chat(key) else { return };
        let why = match &chat.view.finished {
            None if chat.view.approval.is_some() => Why::Waiting,
            None => return,
            Some(_) if chat.control.is_cancelled() => return,
            Some((true, _)) => Why::Finished,
            Some((false, _)) => Why::Failed,
        };
        let Some(mut need) = Need::of(chat, why) else {
            return;
        };
        if let Some(name) = self.name_of(&need.id) {
            need.title = name;
        }
        if why != Why::Waiting {
            self.unseen.retain(|old| old.id != need.id);
            self.unseen.push(need.clone());
        }
        cx.emit(Told(need));
    }

    /// The person looked at a chat that ended.
    pub fn seen(&mut self, id: &str, cx: &mut Context<Self>) {
        let before = self.unseen.len();
        self.unseen.retain(|need| need.id != id);
        if self.unseen.len() != before {
            self.forget_mark(id);
            cx.notify();
        }
    }

    /// At worst it is unread again after a restart.
    fn forget_mark(&self, id: &str) {
        let _ = history::mark_unread(&self.project, id, false);
    }

    pub fn all_seen(&mut self, cx: &mut Context<Self>) {
        if !self.unseen.is_empty() {
            for need in std::mem::take(&mut self.unseen) {
                self.forget_mark(&need.id);
            }
            cx.notify();
        }
    }

    /// The chat that can be read right now. Not the one before it, while another loads.
    pub fn readable_id(&self) -> Option<String> {
        if self.loading == Some(self.asked) {
            return None;
        }
        self.shown_id()
    }
}
