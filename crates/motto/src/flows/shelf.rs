//! How the chats are listed: pinned, unread, under another name, put away or gone.

use gpui::{Context, Window};
use motto_core::history::{self, Summary};

use super::{Flows, Need, Why};

impl Flows {
    /// The archived chats, while the person looks at them.
    pub fn archived(&self) -> Option<&[Summary]> {
        self.archived.as_deref()
    }

    pub fn toggle_archived(&mut self, cx: &mut Context<Self>) {
        self.archived = match self.archived {
            Some(_) => None,
            None => Some(vec![]),
        };
        self.reload_runs(cx);
        cx.notify();
    }

    /// Puts a chat away, or brings it back. One that is going stays in the list.
    pub fn archive(
        &mut self,
        id: &str,
        away: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if away && self.live_state(id).is_some() {
            return Err("This chat is still working. Stop it first.".into());
        }
        history::archive(&self.project, id, away).map_err(|e| {
            let what = if away { "archived" } else { "brought back" };
            format!("The chat was not {what}: {e}")
        })?;
        if away {
            self.seen(id, cx);
            if self.shown_id().as_deref() == Some(id) {
                self.home(window, cx);
            }
        }
        self.reload_runs(cx);
        Ok(())
    }

    /// Keeps a chat at the top of the list, or lets it go.
    pub fn pin(&mut self, id: &str, on: bool, cx: &mut Context<Self>) -> Result<(), String> {
        history::pin(&self.project, id, on)
            .map_err(|e| format!("The chat could not be pinned: {e}"))?;
        self.reload_runs(cx);
        Ok(())
    }

    /// An empty name goes back to the first message.
    pub fn rename(&mut self, id: &str, name: &str, cx: &mut Context<Self>) -> Result<(), String> {
        history::rename(&self.project, id, name)
            .map_err(|e| format!("The name was not saved: {e}"))?;
        // Until the list is read again.
        if !name.trim().is_empty() {
            let away = self.archived.iter_mut().flatten();
            for row in self.runs.rows.iter_mut().chain(away) {
                if row.id == id {
                    row.request = name.trim().to_owned();
                }
            }
        }
        self.reload_runs(cx);
        Ok(())
    }

    /// Why a chat that is not going wants to be looked at.
    pub fn unread(&self, id: &str) -> Option<Why> {
        let need = self.unseen.iter().find(|need| need.id == id)?;
        Some(need.why)
    }

    /// Reminds the person of a chat until they open it. The one on screen is left for the main
    /// page, or it would count as read right away.
    pub fn mark_unread(
        &mut self,
        id: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        history::mark_unread(&self.project, id, true)
            .map_err(|e| format!("The chat could not be marked: {e}"))?;
        if self.shown_id().as_deref() == Some(id) {
            self.home(window, cx);
        }
        self.unseen.retain(|need| need.id != id);
        self.unseen.push(Need {
            id: id.to_owned(),
            title: title.to_owned(),
            why: Why::Marked,
        });
        cx.notify();
        Ok(())
    }

    /// The marks from before the app was closed.
    pub(super) fn remember_unread(&mut self) {
        let marked = history::unread(&self.project).into_iter();
        self.unseen.extend(marked.map(|(id, title)| Need {
            id,
            title,
            why: Why::Marked,
        }));
    }

    /// Takes a chat out of sight that is about to go. Returns whether it was on screen.
    pub fn leave(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let shown = self.shown_id().as_deref() == Some(id);
        if shown {
            self.home(window, cx);
        }
        self.unseen.retain(|need| need.id != id);
        let before = self.runs.rows.len();
        self.runs.rows.retain(|row| row.id != id);
        self.runs.total -= before - self.runs.rows.len();
        if let Some(away) = &mut self.archived {
            away.retain(|row| row.id != id);
        }
        cx.notify();
        shown
    }
}
