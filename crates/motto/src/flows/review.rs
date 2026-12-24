//! What the person does with a turn's changes: undo them, commit them, or comment on lines.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use motto_core::changes::{Change, Line};
use motto_core::{repository, undo};

use super::{Entry, Flows, State};
use crate::ui;

/// A line of a changed file: the file, the kind of line, and its number.
#[derive(Clone, PartialEq)]
pub(super) struct Place {
    pub patch: PathBuf,
    pub path: String,
    pub kind: Line,
    pub number: usize,
}

struct Comment {
    place: Place,
    /// The line itself.
    code: String,
    text: String,
}

/// The commit that is being written.
struct Draft {
    patch: PathBuf,
    /// An agent is still writing the message.
    writing: bool,
    committing: bool,
}

pub(super) struct Review {
    /// The files that are undone, for each turn that can be.
    undone: HashMap<PathBuf, BTreeSet<String>>,
    /// Files are being put back right now.
    busy: bool,
    /// How the last undo or commit went, under the card it belongs to.
    said: Option<(PathBuf, Result<String, String>)>,
    /// Where a commit would go. `None` when the project has no repository.
    branch: Option<String>,
    draft: Option<Draft>,
    message: Entity<TextareaState>,
    comments: Vec<Comment>,
    /// The line that a comment is being written on, and what it says.
    commenting: Option<(Place, String)>,
    comment: Entity<TextareaState>,
    /// Counts commits and undos.
    pub touched: u64,
}

impl Review {
    pub fn new(window: &mut Window, cx: &mut Context<Flows>) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .placeholder("What changed?")
        });
        let comment = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder("What should change here?")
        });
        cx.subscribe_in(&comment, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                this.add_comment(window, cx);
            }
        })
        .detach();
        Self {
            undone: HashMap::new(),
            busy: false,
            said: None,
            branch: None,
            draft: None,
            message,
            comments: vec![],
            commenting: None,
            comment,
            touched: 0,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy || self.draft.as_ref().is_some_and(|draft| draft.committing)
    }

    pub fn is_undone(&self, patch: &Path, path: &str) -> bool {
        self.undone.get(patch).is_some_and(|u| u.contains(path))
    }
}

impl Flows {
    /// The turns with changes in the chat on screen.
    fn patches(&self) -> Vec<PathBuf> {
        let entries = self.shown().map(|run| run.entries.iter());
        entries
            .into_iter()
            .flatten()
            .filter_map(|entry| match entry {
                Entry::Changed { patch, .. } => Some(patch.clone()),
                _ => None,
            })
            .collect()
    }

    /// Reads what can be undone in the chat on screen, and where a commit would go.
    pub fn read_review(&mut self, cx: &mut Context<Self>) {
        let patches = self.patches();
        if patches.is_empty() {
            return;
        }
        let folder = self.project_here().files;
        let task = cx.background_spawn(async move {
            let undone: Vec<_> = patches
                .into_iter()
                .map(|patch| (undo::undone(&patch), patch))
                .collect();
            (undone, repository::branch(&folder))
        });
        cx.spawn(async move |this, cx| {
            let (undone, branch) = task.await;
            let _ = this.update(cx, |this, cx| {
                for (undone, patch) in undone {
                    match undone {
                        Some(undone) => this.review.undone.insert(patch, undone),
                        None => this.review.undone.remove(&patch),
                    };
                }
                this.review.branch = branch;
                cx.notify();
            });
        })
        .detach();
    }

    /// Why files cannot be touched right now.
    fn hands_off(&self) -> Option<&'static str> {
        if let Some(place) = &self.place.shown {
            if place.is_removed() {
                return Some("This chat's worktree was removed. It comes back when you reply.");
            }
            if self.shown_state() == Some(State::Running) {
                return Some("Wait until this chat is done");
            }
            return self.review.busy.then_some("One moment");
        }
        if self.folder_in_use() {
            Some("Wait until no chat is working in the project folder")
        } else {
            self.review.busy.then_some("One moment")
        }
    }

    fn undo(&mut self, patch: PathBuf, paths: Vec<String>, redo: bool, cx: &mut Context<Self>) {
        if self.hands_off().is_some() {
            return;
        }
        self.review.busy = true;
        self.review.said = None;
        let project = self.project_here();
        let of = patch.clone();
        let task = cx.background_spawn(async move {
            let result = undo::undo(&project, &of, &paths, redo);
            (result, undo::undone(&of))
        });
        cx.spawn(async move |this, cx| {
            let (result, undone) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.review.busy = false;
                this.review.touched += 1;
                if let Some(undone) = undone {
                    this.review.undone.insert(patch.clone(), undone);
                }
                if let Err(problem) = result {
                    this.review.said = Some((patch, Err(problem)));
                }
                this.read_place(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Undoes these files, or brings them back when they all are undone.
    /// `None` for a turn that cannot be undone.
    pub(super) fn undo_button(
        &self,
        id: impl Into<SharedString>,
        patch: &Path,
        files: &[Change],
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let undone = self.review.undone.get(patch)?;
        let left: Vec<_> = files
            .iter()
            .map(|f| f.path.clone())
            .filter(|path| !undone.contains(path))
            .collect();
        let redo = left.is_empty();
        let paths = match redo {
            true => files.iter().map(|f| f.path.clone()).collect(),
            false => left,
        };
        let what = match files {
            [file] => file.path.clone(),
            _ => "these files".to_owned(),
        };
        let (icon, label, about) = match redo {
            true => (
                "redo-2",
                "Redo",
                format!("Make the changes to {what} again"),
            ),
            false => (
                "undo-2",
                "Undo",
                format!("Put {what} back as before this message"),
            ),
        };
        let hands_off = self.hands_off();
        let patch = patch.to_owned();
        Some(
            Button::new(id.into())
                .icon(Icon::empty().path(format!("icons/{icon}.svg")))
                .label(label)
                .accessibility_label(about.clone())
                .tooltip(hands_off.map_or(about, str::to_owned))
                .disabled(hands_off.is_some())
                .ghost()
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.undo(patch.clone(), paths.clone(), redo, cx);
                })),
        )
    }

    /// Opens the box for a commit message, and lets an agent write one.
    fn start_commit(
        &mut self,
        patch: PathBuf,
        request: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review.said = None;
        self.review.draft = Some(Draft {
            patch: patch.clone(),
            writing: true,
            committing: false,
        });
        self.review.message.update(cx, |message, cx| {
            message.set_value("", window, cx);
            message.focus(window, cx);
        });
        let folder = self.project_here().files;
        let of = patch.clone();
        let task = cx.background_spawn(async move { repository::message(&folder, &request, &of) });
        cx.spawn_in(window, async move |this, cx| {
            let written = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(draft) = this.review.draft.as_mut().filter(|d| d.patch == patch) else {
                    return;
                };
                draft.writing = false;
                // Without one, the person writes it. What they typed already stays.
                if let Ok(written) = written
                    && this.review.message.read(cx).value().trim().is_empty()
                {
                    this.review
                        .message
                        .update(cx, |message, cx| message.set_value(written, window, cx));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn commit(&mut self, patch: PathBuf, paths: Vec<String>, cx: &mut Context<Self>) {
        let message = self.review.message.read(cx).value().trim().to_owned();
        if message.is_empty() || self.hands_off().is_some() {
            return;
        }
        let Some(draft) = self.review.draft.as_mut().filter(|d| !d.committing) else {
            return;
        };
        draft.committing = true;
        self.review.said = None;
        let folder = self.project_here().files;
        let task =
            cx.background_spawn(async move { repository::commit(&folder, &paths, &message) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let branch = this.review.branch.clone().unwrap_or_default();
                let said = match result {
                    Ok(count) => {
                        this.review.draft = None;
                        let files = if count == 1 { "file" } else { "files" };
                        Ok(format!("Committed {count} {files} to {branch}."))
                    }
                    Err(problem) => {
                        if let Some(draft) = &mut this.review.draft {
                            draft.committing = false;
                        }
                        Err(problem)
                    }
                };
                this.review.touched += 1;
                this.review.said = Some((patch, said));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `None` when the project has no repository.
    pub(super) fn commit_button(
        &self,
        turn: usize,
        patch: &Path,
        files: &[Change],
        request: &str,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let branch = self.review.branch.as_ref()?;
        // Nothing is left of a turn that was undone.
        if files.iter().all(|f| self.review.is_undone(patch, &f.path)) {
            return None;
        }
        let (patch, request) = (patch.to_owned(), request.to_owned());
        Some(
            Button::new(("commit", turn))
                .icon(Icon::empty().path("icons/git-commit-horizontal.svg"))
                .label("Commit")
                .tooltip(format!("Commit these files to {branch}"))
                .small()
                .ghost()
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let open = this.review.draft.as_ref();
                    if open.is_some_and(|d| d.patch == patch) {
                        this.review.draft = None;
                        return cx.notify();
                    }
                    this.start_commit(patch.clone(), request.clone(), window, cx);
                })),
        )
    }

    /// The commit box, and how the last undo or commit went.
    pub(super) fn below_card(
        &self,
        patch: &Path,
        files: &[Change],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (border, danger, muted) = (theme.border, theme.danger, theme.muted_foreground);
        let mut parts = vec![];
        if let Some(draft) = self.review.draft.as_ref().filter(|d| d.patch == patch) {
            let paths: Vec<_> = files
                .iter()
                .map(|f| f.path.clone())
                .filter(|path| !self.review.is_undone(patch, path))
                .collect();
            let count = match paths.len() {
                1 => "1 file".to_owned(),
                n => format!("{n} files"),
            };
            let hands_off = self.hands_off();
            let empty = self.review.message.read(cx).value().trim().is_empty();
            let patch = patch.to_owned();
            let branch = self.review.branch.clone().unwrap_or_default();
            let hint = if draft.writing && empty {
                "Claude is writing a message. You can also type your own.".to_owned()
            } else {
                format!("Goes to {branch}, with only these files.")
            };
            parts.push(
                v_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .border_t_1()
                    .border_color(border)
                    .child(Textarea::new(&self.review.message))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(ui::note(hint, cx).flex_1().min_w_0())
                            .child(
                                Button::new("commit-cancel")
                                    .label("Cancel")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.review.draft = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("commit-now")
                                    .label(format!("Commit {count}"))
                                    .small()
                                    .primary()
                                    .loading(draft.committing)
                                    .disabled(empty || hands_off.is_some() || draft.committing)
                                    .when_some(hands_off, |b, why| b.tooltip(why))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.commit(patch.clone(), paths.clone(), cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if let Some((_, said)) = self.review.said.as_ref().filter(|(of, _)| of == patch) {
            let (text, color) = match said {
                Ok(text) => (text, muted),
                Err(text) => (text, danger),
            };
            parts.push(
                div()
                    .px_4()
                    .py_2()
                    .text_sm()
                    .border_t_1()
                    .border_color(border)
                    .text_color(color)
                    .child(text.clone())
                    .into_any_element(),
            );
        }
        parts
    }

    /// Opens a box under a line, or closes it.
    pub(super) fn comment_on(
        &mut self,
        place: Place,
        code: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.commenting_on(&place) {
            return self.close_comment(cx);
        }
        self.review.commenting = Some((place, code));
        self.review.comment.update(cx, |comment, cx| {
            comment.set_value("", window, cx);
            comment.focus(window, cx);
        });
        cx.notify();
    }

    fn commenting_on(&self, place: &Place) -> bool {
        let on = self.review.commenting.as_ref();
        on.is_some_and(|(on, _)| on == place)
    }

    fn close_comment(&mut self, cx: &mut Context<Self>) {
        self.review.commenting = None;
        cx.notify();
    }

    fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.review.comment.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        if let Some((place, code)) = self.review.commenting.take() {
            self.review.comments.push(Comment { place, code, text });
        }
        self.focus(window, cx);
        cx.notify();
    }

    /// The comments on a line, and the box to write another.
    pub(super) fn comments_on(&self, place: &Place, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (border, back, font) = (theme.border, theme.popover, theme.font_family.clone());
        let frame = || {
            div()
                .my_1()
                .ml(px(60.))
                .w(px(300.))
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(border)
                .bg(back)
                .font_family(font.clone())
                .text_sm()
        };
        let mut parts: Vec<_> = self
            .review
            .comments
            .iter()
            .enumerate()
            .filter(|(_, comment)| comment.place == *place)
            .map(|(at, comment)| {
                frame()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .child(comment.text.clone()),
                            )
                            .child(
                                Button::new(("remove-comment", at))
                                    .icon(Icon::empty().path("icons/x.svg"))
                                    .accessibility_label("Remove this comment")
                                    .tooltip("Remove this comment")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if at < this.review.comments.len() {
                                            this.review.comments.remove(at);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        if self.commenting_on(place) {
            parts.push(
                frame()
                    .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                        this.close_comment(cx);
                        cx.stop_propagation();
                    }))
                    .child(Textarea::new(&self.review.comment).appearance(false))
                    .child(
                        h_flex()
                            .pt_1()
                            .gap_1()
                            .justify_end()
                            .child(
                                Button::new("comment-cancel")
                                    .label("Cancel")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| this.close_comment(cx))),
                            )
                            .child(
                                Button::new("comment-add")
                                    .label("Add comment")
                                    .xsmall()
                                    .primary()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_comment(window, cx)
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        parts
    }

    /// Sends every comment in this chat as one reply. `None` when there are none.
    pub(super) fn send_comments_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let patches = self.patches();
        let comments = self.review.comments.iter();
        let count = comments
            .filter(|c| patches.contains(&c.place.patch))
            .count();
        let label = match count {
            0 => return None,
            1 => "Send 1 comment".to_owned(),
            n => format!("Send {n} comments"),
        };
        let why = match self.shown_state() {
            Some(State::Waiting) => Some("Answer the question in the chat first"),
            Some(_) => Some("Wait until this chat is done"),
            None => self.target_flow(cx).is_none().then_some(
                "The picked diagram has a mistake. Pick another one in the message box.",
            ),
        };
        Some(
            Button::new("send-comments")
                .label(label)
                .small()
                .primary()
                .disabled(why.is_some())
                .tooltip(why.map_or_else(
                    || format!("Reply with them to {}", self.target_name(cx)),
                    str::to_owned,
                ))
                .on_click(cx.listener(|this, _, window, cx| this.send_comments(window, cx))),
        )
    }

    fn send_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let patches = self.patches();
        let mine = |comment: &Comment| patches.contains(&comment.place.patch);
        let text = write_up(self.review.comments.iter().filter(|c| mine(c)));
        if self.send(text, window, cx) {
            self.review.comments.retain(|comment| !mine(comment));
        }
    }
}

/// The comments as a message that reads well in the chat and says enough for an agent.
fn write_up<'a>(comments: impl Iterator<Item = &'a Comment>) -> String {
    let mut text = "Please look at my comments on these lines:".to_owned();
    for Comment {
        place,
        code,
        text: said,
    } in comments
    {
        let removed = match place.kind {
            Line::Removed => "removed line",
            _ => "line",
        };
        let code: String = code.trim().chars().take(200).collect();
        text += &format!("\n\n{}, {removed} {}", place.path, place.number);
        if !code.is_empty() {
            text += &format!(": {code}");
        }
        text += &format!("\n→ {}", said.replace('\n', "\n   "));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_become_one_message() {
        let comment = |kind, number, code: &str, text: &str| Comment {
            place: Place {
                patch: PathBuf::new(),
                path: "src/a.py".into(),
                kind,
                number,
            },
            code: code.into(),
            text: text.into(),
        };
        let comments = [
            comment(
                Line::Added,
                12,
                "    return 3",
                "Use a constant.\nAnd name it.",
            ),
            comment(Line::Removed, 4, "", "Keep this."),
        ];
        assert_eq!(
            write_up(comments.iter()),
            "Please look at my comments on these lines:\n\n\
             src/a.py, line 12: return 3\n→ Use a constant.\n   And name it.\n\n\
             src/a.py, removed line 4\n→ Keep this."
        );
    }
}
