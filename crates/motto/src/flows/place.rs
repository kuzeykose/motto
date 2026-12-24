//! Where a chat works: in the project's folder, or in its own worktree, whose work comes into
//! the project when the person says so.

use std::path::PathBuf;

use gpui::{
    AnyElement, AppContext, Context, IntoElement, ParentElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Disableable, Icon, Sizable, h_flex};
use motto_core::project::Project;
use motto_core::worktrees::{self, Refused, Worktree};

use super::{Flows, State};
use crate::ui;

#[derive(Default)]
pub(super) struct Place {
    /// The next new chat gets a worktree.
    on: bool,
    /// Why it cannot have one. `Some(None)` when it can, `None` before that is known.
    problem: Option<Option<&'static str>>,
    /// The worktree of the chat on screen.
    pub shown: Option<Worktree>,
    /// Its files with work that is not in the project, once they are counted.
    waiting: Option<Result<Vec<String>, String>>,
    /// Files are on their way right now.
    busy: bool,
    said: Option<Result<String, Refused>>,
    /// Counts reads, so an older one never replaces a newer one.
    read: u64,
}

impl Place {
    pub fn wanted(&self) -> bool {
        self.on && self.problem == Some(None)
    }

    /// Another chat comes on screen.
    pub fn forget(&mut self) {
        self.said = None;
        self.waiting = None;
    }

    /// A message went out. The choice is for one new chat.
    pub fn sent(&mut self, new: bool) {
        self.said = None;
        if new {
            self.on = false;
        }
    }
}

fn files(count: usize) -> String {
    match count {
        1 => "1 file".into(),
        n => format!("{n} files"),
    }
}

/// The folder that the chat on screen works in, and what may be done there.
#[derive(Clone, PartialEq)]
pub struct Here {
    pub folder: PathBuf,
    /// It is the chat's own worktree.
    pub apart: bool,
    /// The project's main page is on screen.
    pub home: bool,
    /// Why its files cannot be touched right now.
    pub blocked: Option<&'static str>,
    /// Goes up when the person committed or undid something in a chat.
    touched: u64,
}

impl Flows {
    pub fn here(&self) -> Here {
        let place = self
            .place
            .shown
            .as_ref()
            .filter(|place| !place.is_removed());
        let working = match place {
            Some(_) => self.shown_state() == Some(State::Running),
            None => self.folder_in_use(),
        };
        Here {
            folder: place
                .map_or(&self.project.files, |place| &place.files)
                .clone(),
            apart: place.is_some(),
            home: self.is_home(),
            blocked: match working {
                true => Some("Wait until no chat is working in this folder"),
                false => self.review.is_busy().then_some("One moment"),
            },
            touched: self.review.touched,
        }
    }

    /// The project, with the files that the chat on screen works on.
    pub(super) fn project_here(&self) -> Project {
        match &self.place.shown {
            Some(place) => self.project.working_in(place.files.clone()),
            None => self.project.clone(),
        }
    }

    /// Whether a chat is changing files in the project's own folder.
    pub fn folder_in_use(&self) -> bool {
        let mut chats = self.chats.iter();
        chats.any(|chat| !chat.apart && chat.state() == Some(State::Running))
    }

    /// Whether this project can have worktrees.
    pub(super) fn check_worktrees(&mut self, cx: &mut Context<Self>) {
        let project = self.project.clone();
        let task = cx.background_spawn(async move { worktrees::problem(&project) });
        cx.spawn(async move |this, cx| {
            let problem = task.await;
            let _ = this.update(cx, |this, cx| {
                this.place.problem = Some(problem);
                cx.notify();
            });
        })
        .detach();
    }

    /// Finds the worktree of the chat on screen right away, since undoing in the wrong folder
    /// would be bad, and counts its work in the background.
    pub(super) fn read_place(&mut self, cx: &mut Context<Self>) {
        let run = self.shown_id().map(|id| self.project.runs_dir().join(id));
        self.place.shown = run.as_deref().and_then(worktrees::of);
        self.place.read += 1;
        let (Some(run), Some(_)) = (run, &self.place.shown) else {
            self.place.waiting = None;
            return;
        };
        // An agent at work changes it all the time.
        if self.shown_state() == Some(State::Running) {
            return;
        }
        let (read, project) = (self.place.read, self.project.clone());
        let task = cx.background_spawn(async move { worktrees::waiting(&project, &run) });
        cx.spawn(async move |this, cx| {
            let waiting = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.place.read == read {
                    this.place.waiting = Some(waiting);
                    // The bar takes some room, so the end of the chat stays in view.
                    let left = this.scroll.max_offset().y + this.scroll.offset().y;
                    if left < px(80.) {
                        this.scroll.scroll_to_bottom();
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn bring(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.shown_id().filter(|_| !self.place.busy) else {
            return;
        };
        self.place.busy = true;
        self.place.said = None;
        let (project, run) = (self.project.clone(), self.project.runs_dir().join(&id));
        let task = cx.background_spawn(async move { worktrees::bring(&project, &run) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.place.busy = false;
                if this.shown_id() == Some(id) {
                    this.place.said =
                        Some(result.map(|n| format!("{} came into the project.", files(n))));
                    this.read_place(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Puts both versions in the worktree and asks the chat to sort them out.
    fn mix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.shown_id().filter(|_| !self.place.busy) else {
            return;
        };
        self.place.busy = true;
        let (project, run) = (self.project.clone(), self.project.runs_dir().join(&id));
        let task = cx.background_spawn(async move { worktrees::mix(&project, &run) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.place.busy = false;
                if this.shown_id() != Some(id) {
                    return;
                }
                match result {
                    Ok(mixed) if mixed.is_empty() => {
                        this.place.said = Some(Ok("The two fit together now.".into()));
                        this.read_place(cx);
                    }
                    Ok(mixed) => {
                        this.send(sort_out(&mixed), window, cx);
                    }
                    Err(problem) => this.place.said = Some(Err(Refused::Problem(problem))),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Under the message box: where a new chat will work, or where this one does.
    pub(super) fn place_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let button = |icon: &str, label: String| {
            Button::new("place")
                .icon(Icon::empty().path(format!("icons/{icon}.svg")))
                .label(label)
                .xsmall()
                .ghost()
        };
        if let Some(place) = &self.place.shown {
            let top = place.top.clone();
            return Some(
                button("folder-git-2", place.branch.clone())
                    .tooltip("This chat works in its own worktree. Press to show it in Finder.")
                    .disabled(place.is_removed())
                    .on_click(move |_, _, cx| cx.reveal_path(&top))
                    .into_any_element(),
            );
        }
        if self.shown_id().is_some() || self.shown_state().is_some() {
            return None;
        }
        let problem = self.place.problem?;
        let on = self.place.wanted();
        let crowded = !on && problem.is_none() && self.folder_in_use();
        let button = match on {
            true => button("folder-git-2", "New worktree".into()),
            false => button("folder", "Project folder".into()),
        };
        let button = button
            .toggled(on)
            .disabled(problem.is_some())
            .tooltip(problem.unwrap_or(if on {
                "The chat gets its own copy of the project, on its own branch. Press to work in \
                 the project folder instead."
            } else {
                "The chat changes the project's own files. Press to give it a worktree instead."
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.place.on = !this.place.on;
                cx.notify();
            }));
        Some(
            h_flex()
                .gap_1()
                .child(button)
                .when(crowded, |d| {
                    d.child(ui::note(
                        "Another chat is working in this folder. A worktree keeps them apart.",
                        cx,
                    ))
                })
                .into_any_element(),
        )
    }

    /// Above the message box: work that is not in the project yet.
    pub(super) fn place_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let place = self.place.shown.as_ref()?;
        if self.shown_state() == Some(State::Running) {
            return None;
        }
        let danger = cx.theme().danger;
        let waiting = match &self.place.waiting {
            Some(Ok(waiting)) => waiting.len(),
            _ => 0,
        };
        let (text, bad) = match (&self.place.said, &self.place.waiting) {
            (Some(Err(Refused::Problem(problem))), _) | (None, Some(Err(problem))) => {
                (problem.clone(), true)
            }
            (Some(Err(Refused::Clash(clash))), _) => (
                format!(
                    "Nothing was changed, because the project changed on the same lines of {}.",
                    clash.join(", ")
                ),
                true,
            ),
            _ if waiting > 0 => {
                let are = if waiting == 1 { "is" } else { "are" };
                (
                    format!("{} {are} not in the project yet", files(waiting)),
                    false,
                )
            }
            (Some(Ok(text)), _) => (text.clone(), false),
            _ if place.is_removed() => (
                "The worktree was removed. It comes back when you reply.".into(),
                false,
            ),
            _ => return None,
        };
        let clash = matches!(self.place.said, Some(Err(Refused::Clash(_))));
        let answer_first = self.shown_state().is_some();
        let in_use = self.folder_in_use();
        Some(
            h_flex()
                .px_3()
                .pb_1()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .when(bad, |d| d.text_color(danger))
                        .child(text),
                )
                .when(clash, |d| {
                    d.child(
                        Button::new("mix")
                            .label("Let the agent fix it")
                            .tooltip(if answer_first {
                                "Answer the question in the chat first"
                            } else {
                                "Puts both versions in the worktree and asks this chat to \
                                 combine them"
                            })
                            .small()
                            .disabled(answer_first || self.place.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.mix(window, cx))),
                    )
                })
                .when(waiting > 0, |d| {
                    d.child(
                        Button::new("bring")
                            .label(if clash { "Try again" } else { "Bring into project" })
                            .tooltip(if in_use {
                                "Wait until no chat is working in the project folder"
                            } else {
                                "Puts this chat's work into the project folder. Nothing is committed."
                            })
                            .small()
                            .when(!clash, |b| b.primary())
                            .loading(self.place.busy)
                            .disabled(in_use || self.place.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.bring(cx))),
                    )
                })
                .min_h(px(28.))
                .into_any_element(),
        )
    }
}

/// What the chat is asked when the project and the worktree clash.
fn sort_out(mixed: &[String]) -> String {
    format!(
        "The project changed on the same lines as this chat. These files now have both versions:\
         \n\n{}\n\nEach place starts with \"<<<<<<< this worktree\" and ends with \
         \">>>>>>> the project\". Combine them so that both changes still do what they were for, \
         and remove the marks.",
        mixed.join("\n")
    )
}
