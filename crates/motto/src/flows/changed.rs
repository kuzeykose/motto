//! What a turn changed: the card under its answer, and the lines in the side panel.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::changes::{self, Change, FileDiff, Line};

use super::review::Place;
use super::{Entry, Flows, Fold, RunView, Tab};
use crate::ui;

/// How many files the card lists before the rest is asked for.
const FILES: usize = 3;
/// How many lines of a file show at once. More would make the panel slow.
pub(crate) const LINES: usize = 600;

/// The changes in the side panel.
pub(super) struct Diff {
    patch: PathBuf,
    files: Vec<Change>,
    /// The lines of each file, once they are read.
    lines: Result<Vec<FileDiff>, String>,
    open: HashSet<usize>,
}

/// The last changes in the chat.
fn latest(run: &RunView) -> Option<(&Vec<Change>, &PathBuf)> {
    run.entries.iter().rev().find_map(|entry| match entry {
        Entry::Changed { files, patch } => Some((files, patch)),
        _ => None,
    })
}

pub(crate) fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `+937 −208`
pub(crate) fn counts(added: usize, removed: usize, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    h_flex()
        .flex_shrink_0()
        .gap_2()
        .when(added > 0, |d| {
            d.child(div().text_color(theme.success).child(format!("+{added}")))
        })
        .when(removed > 0, |d| {
            d.child(div().text_color(theme.danger).child(format!("−{removed}")))
        })
}

fn totals(files: &[Change]) -> (String, usize, usize) {
    let count = match files.len() {
        1 => "1 file".to_owned(),
        n => format!("{n} files"),
    };
    let sum = |of: fn(&Change) -> usize| files.iter().map(of).sum();
    (count, sum(|f| f.added), sum(|f| f.removed))
}

impl Flows {
    /// The card under a turn's answer.
    pub(super) fn changed(
        &self,
        turn: usize,
        run: &RunView,
        request: &str,
        files: &[Change],
        patch: &Path,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let (success, danger) = (theme.success, theme.danger);
        let (count, added, removed) = totals(files);
        let key = Fold::Files(turn);
        let all = run.open.get(&key).copied().unwrap_or(false);
        // One more row than the limit takes no more room than the button would.
        let shown = if all || files.len() <= FILES + 1 {
            files.len()
        } else {
            FILES
        };
        let most = files.iter().map(|f| f.added.max(f.removed)).max();
        let most = most.unwrap_or(1).max(1) as f32;
        // The root keeps small changes visible next to large ones.
        let bar = |lines: usize, color| {
            let width = 4. + 28. * (lines as f32 / most).sqrt();
            (lines > 0).then(|| div().w(px(width)).h(px(4.)).rounded_full().bg(color))
        };
        let rows: Vec<_> = files[..shown]
            .iter()
            .enumerate()
            .map(|(at, file)| {
                let (files, patch) = (files.to_vec(), patch.to_owned());
                let about = format!("{}  +{} −{}", file.path, file.added, file.removed);
                let undone = self.review.is_undone(&patch, &file.path);
                Button::new(SharedString::from(format!("changed-{turn}-{at}")))
                    .accessibility_label(about.clone())
                    .tooltip(about)
                    .ghost()
                    .w_full()
                    .h(px(30.))
                    .px_2()
                    .rounded(px(8.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.read_changes(files.clone(), patch.clone(), Some(at), cx);
                        this.uncommitted = false;
                        this.show_tab(Tab::Changes, window, cx);
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_3()
                            .text_sm()
                            .child(
                                Icon::empty()
                                    .path("icons/code-xml.svg")
                                    .xsmall()
                                    .text_color(muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(undone, |d| d.line_through().text_color(muted))
                                    .child(name(&file.path).to_owned()),
                            )
                            .when(undone, |d| d.child(ui::note("undone", cx)))
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap(px(2.))
                                    .children(bar(file.added, success))
                                    .children(bar(file.removed, danger)),
                            ),
                    )
            })
            .collect();
        let undo = self
            .undo_button(format!("undo-{turn}"), patch, files, cx)
            .map(|button| button.small());
        let commit = self.commit_button(turn, patch, files, request, cx);
        let below = self.below_card(patch, files, cx);
        let (to_view, patch) = (files.to_vec(), patch.to_owned());
        let more = files.len() - shown;
        v_flex()
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(border)
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .text_sm()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("Changed {count}")),
                    )
                    .child(counts(added, removed, cx))
                    .child(
                        Button::new(("view-changes", turn))
                            .label("View changes")
                            .tooltip("Everything that changed in the folder while this worked")
                            .small()
                            .ghost()
                            .text_color(muted)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.read_changes(to_view.clone(), patch.clone(), None, cx);
                                this.uncommitted = false;
                                this.show_tab(Tab::Changes, window, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .children(undo)
                    .children(commit),
            )
            .child(v_flex().p_2().children(rows).when(
                more > 0 || (all && files.len() > FILES + 1),
                |d| {
                    let label = if all {
                        "Show less".to_owned()
                    } else {
                        format!("Show {more} more")
                    };
                    d.child(
                        h_flex().pl(px(22.)).child(
                            Button::new(("more-files", turn))
                                .label(label)
                                .small()
                                .ghost()
                                .text_color(muted)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.fold(key, !all, cx)),
                                ),
                        ),
                    )
                },
            ))
            .children(below)
            .into_any_element()
    }

    /// Reads the lines on a background thread. `open` is the file to show, or the first few.
    fn read_changes(
        &mut self,
        files: Vec<Change>,
        patch: PathBuf,
        open: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let open = match open {
            Some(at) => HashSet::from([at]),
            None => (0..files.len().min(FILES)).collect(),
        };
        self.diff = Some(Diff {
            patch: patch.clone(),
            files,
            lines: Ok(vec![]),
            open,
        });
        let path = patch.clone();
        let task = cx.background_spawn(async move { changes::read_patch(&path) });
        cx.spawn(async move |this, cx| {
            let lines = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(diff) = this.diff.as_mut().filter(|diff| diff.patch == patch) {
                    diff.lines = lines.map_err(|e| format!("The changes were not saved: {e}"));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows the chat's last changes, unless earlier ones of the same chat were picked.
    pub(super) fn latest_changes(&mut self, cx: &mut Context<Self>) {
        let run = self.shown();
        let kept = run.zip(self.diff.as_ref()).is_some_and(|(run, diff)| {
            run.entries.iter().any(|entry| {
                matches!(entry, Entry::Changed { files, patch }
                    if *patch == diff.patch && *files == diff.files)
            })
        });
        if kept {
            return;
        }
        let last = run
            .and_then(latest)
            .map(|(files, patch)| (files.clone(), patch.clone()));
        self.diff = None;
        if let Some((files, patch)) = last {
            self.read_changes(files, patch, None, cx);
        }
    }

    pub(super) fn changes_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let waiting = self.github.read(cx).totals().map_or(0, |(files, ..)| files);
        let all = self.uncommitted || (self.diff.is_none() && waiting > 0);
        // Without anything to commit, the chat's own changes are all there is.
        let both = waiting > 0 || self.uncommitted;
        let scope = |label, on: bool, uncommitted: bool, cx: &mut Context<Self>| {
            ui::tab(label, on)
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.uncommitted = uncommitted;
                    cx.notify();
                }))
        };
        let scopes = (both && self.diff.is_some()).then(|| {
            h_flex()
                .flex_shrink_0()
                .px_3()
                .pt_2()
                .gap_1()
                .child(scope("This chat", !all, false, cx))
                .child(scope("Uncommitted", all, true, cx))
        });
        let body = match (&self.diff, all) {
            (_, true) => self
                .github
                .update(cx, |github, cx| github.uncommitted_tab(cx)),
            (Some(diff), _) => self.chat_changes(diff, cx),
            (None, _) => div()
                .p_4()
                .child(ui::note(
                    "Files that are added, changed or removed will be listed here.",
                    cx,
                ))
                .into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .children(scopes)
            .child(body)
            .into_any_element()
    }

    fn chat_changes(&self, diff: &Diff, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let (count, added, removed) = totals(&diff.files);
        let files: Vec<_> = diff
            .files
            .iter()
            .enumerate()
            .map(|(at, file)| self.file_changes(diff, at, file, cx))
            .collect();
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .text_sm()
                    .border_b_1()
                    .border_color(border)
                    .child(format!("Changed {count}"))
                    .child(counts(added, removed, cx))
                    .child(div().flex_1())
                    .children(self.send_comments_button(cx)),
            )
            .children(
                diff.lines
                    .as_ref()
                    .err()
                    .map(|e| ui::problem(e.clone(), cx)),
            )
            .child(
                v_flex()
                    .id("changes")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(files),
            )
            .into_any_element()
    }

    fn file_changes(
        &self,
        diff: &Diff,
        at: usize,
        file: &Change,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let open = diff.open.contains(&at);
        let lines = diff.lines.as_ref().ok().and_then(|files| files.get(at));
        let kind = lines.and_then(|file| {
            if file.new {
                Some("new")
            } else {
                file.deleted.then_some("removed")
            }
        });
        let chevron = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let folder = file.path.strip_suffix(name(&file.path)).unwrap_or_default();
        let undone = self.review.is_undone(&diff.patch, &file.path);
        let undo = self.undo_button(
            format!("undo-file-{at}"),
            &diff.patch,
            std::slice::from_ref(file),
            cx,
        );
        let head = Button::new(("file", at))
            .accessibility_label(format!(
                "{}, {} added, {} removed",
                file.path, file.added, file.removed
            ))
            .tooltip(file.path.clone())
            .toggled(open)
            .ghost()
            .w_full()
            .h(px(36.))
            .px_3()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(diff) = &mut this.diff
                    && !diff.open.remove(&at)
                {
                    diff.open.insert(at);
                }
                cx.notify();
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .text_sm()
                    .child(
                        Icon::empty()
                            .path(format!("icons/{chevron}.svg"))
                            .xsmall()
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(FontWeight::MEDIUM)
                            .when(undone, |d| d.line_through().text_color(muted))
                            .child(name(&file.path).to_owned()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(folder.trim_end_matches('/').to_owned()),
                    )
                    .children(kind.map(|kind| ui::note(kind, cx).flex_shrink_0()))
                    .child(counts(file.added, file.removed, cx).text_xs()),
            );
        v_flex()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .w_full()
                    .child(div().flex_1().min_w_0().child(head))
                    .children(undo.map(|button| button.xsmall().mr_2())),
            )
            .children(
                lines
                    .filter(|_| open)
                    .map(|lines| self.lines_of(at, diff, &file.path, lines, cx)),
            )
            .into_any_element()
    }

    fn lines_of(
        &self,
        at: usize,
        diff: &Diff,
        path: &str,
        file: &FileDiff,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        if file.lines.is_empty() {
            return ui::note("Not text, or an empty file.", cx)
                .px_4()
                .pb_3()
                .into_any_element();
        }
        let hover = muted.opacity(0.12);
        let rows: Vec<_> = file
            .lines
            .iter()
            .take(LINES)
            .enumerate()
            .map(|(row, (kind, number, text))| {
                if *kind == Line::Gap {
                    return gap(cx).into_any_element();
                }
                let place = Place {
                    patch: diff.patch.clone(),
                    path: path.to_owned(),
                    kind: *kind,
                    number: *number,
                };
                let comments = self.comments_on(&place, cx);
                let code = text.clone();
                let line = code_line(row, *kind, *number, text, cx)
                    .cursor_pointer()
                    .hover(|d| d.bg(hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.comment_on(place.clone(), code.clone(), window, cx);
                    }));
                v_flex()
                    .min_w_full()
                    .child(line)
                    .children(comments)
                    .into_any_element()
            })
            .collect();
        code_box(("lines", at), rows, file.lines.len(), cx)
    }
}

/// Where lines were left out.
pub(crate) fn gap(cx: &App) -> gpui::Div {
    div()
        .h(px(20.))
        .pl(px(52.))
        .text_color(cx.theme().muted_foreground)
        .child("⋯")
}

/// One line of a changed file.
pub(crate) fn code_line(
    row: usize,
    kind: Line,
    number: usize,
    text: &str,
    cx: &App,
) -> Stateful<gpui::Div> {
    let theme = cx.theme();
    let (sign, color) = match kind {
        Line::Added => ("+", Some(theme.success)),
        Line::Removed => ("−", Some(theme.danger)),
        _ => (" ", None),
    };
    h_flex()
        .id(("line", row))
        .min_w_full()
        .h(px(18.))
        .when_some(color, |d, color| d.bg(color.opacity(0.12)))
        .child(
            div()
                .w(px(40.))
                .flex_shrink_0()
                .text_right()
                .text_color(theme.muted_foreground)
                .child(number.to_string()),
        )
        .child(
            div()
                .w(px(20.))
                .flex_shrink_0()
                .text_center()
                .when_some(color, |d, color| d.text_color(color))
                .child(sign),
        )
        .child(
            div()
                .flex_shrink_0()
                .pr_4()
                .whitespace_nowrap()
                // A tab has no width of its own here.
                .child(text.replace('\t', "    ")),
        )
}

/// The lines of a file, which scroll sideways, and how many of `all` are not there.
pub(crate) fn code_box(
    id: (&'static str, usize),
    rows: Vec<AnyElement>,
    all: usize,
    cx: &App,
) -> AnyElement {
    let more = all.saturating_sub(rows.len());
    v_flex()
        .w_full()
        .pb_2()
        .child(
            div()
                .id(id)
                .w_full()
                .overflow_x_scroll()
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .child(v_flex().min_w_full().flex_shrink_0().children(rows)),
        )
        .when(more > 0, |d| {
            d.child(ui::note(format!("{more} more lines"), cx).px_4().pt_2())
        })
        .into_any_element()
}
