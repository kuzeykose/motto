//! The worktrees screen: every worktree of every project, what is in it, and what to do with it.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use motto_core::project::Project;
use motto_core::worktrees::{self, Refused, Row};

use crate::diagram::State;
use crate::flows::Flows;
use crate::ui;

const WIDTH: f32 = 860.;

/// The person wants to see this chat.
pub struct OpenChat {
    pub project: PathBuf,
    pub id: String,
    /// In a tab of its own.
    pub apart: bool,
}

struct Group {
    project: Project,
    /// The project's chats, if it was opened since the app started.
    flows: Option<Entity<Flows>>,
    /// `None` while they are being read.
    rows: Option<Vec<Line>>,
}

struct Line {
    row: Row,
    size: Option<u64>,
}

pub struct Worktrees {
    groups: Vec<Group>,
    /// Worktrees that something is being done to.
    busy: Vec<PathBuf>,
    /// The one whose removal has to be confirmed.
    asked: Option<PathBuf>,
    /// How the last thing went, by worktree.
    said: Option<(PathBuf, Result<String, String>)>,
    /// Counts reads, so an older one never replaces a newer one.
    read: u64,
}

impl EventEmitter<OpenChat> for Worktrees {}

fn count(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}

fn megabytes(bytes: u64) -> String {
    match bytes as f64 / 1e6 {
        mb if mb >= 1000. => format!("{:.1} GB", mb / 1000.),
        mb if mb >= 1. => format!("{mb:.0} MB"),
        _ => "under 1 MB".into(),
    }
}

impl Group {
    fn live(&self, row: &Row, cx: &App) -> Option<State> {
        let (id, _) = row.chat.as_ref()?;
        self.flows.as_ref()?.read(cx).live_state(id)
    }

    fn folder_in_use(&self, cx: &App) -> bool {
        let flows = self.flows.as_ref();
        flows.is_some_and(|flows| flows.read(cx).folder_in_use())
    }
}

/// Nothing in it would be missed: its chat is done, and its work is in the project.
fn is_finished(row: &Row, live: Option<State>) -> bool {
    row.chat.is_some() && live.is_none() && row.waiting == Ok(0) && row.commits == 0
}

impl Worktrees {
    pub fn new() -> Self {
        Self {
            groups: vec![],
            busy: vec![],
            asked: None,
            said: None,
            read: 0,
        }
    }

    pub fn show(
        &mut self,
        projects: Vec<(Project, Option<Entity<Flows>>)>,
        cx: &mut Context<Self>,
    ) {
        let mut old = std::mem::take(&mut self.groups);
        self.groups = projects
            .into_iter()
            .map(|(project, flows)| {
                // What was read last time stays until there is something newer.
                let same = old
                    .iter_mut()
                    .find(|group| group.project.folder == project.folder);
                Group {
                    rows: same.and_then(|group| group.rows.take()),
                    project,
                    flows,
                }
            })
            .collect();
        self.asked = None;
        self.said = None;
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.read += 1;
        let read = self.read;
        for group in &self.groups {
            let project = group.project.clone();
            let folder = project.folder.clone();
            let task = cx.background_spawn(async move { worktrees::list(&project) });
            cx.spawn(async move |this, cx| {
                let rows = task.await;
                let tops: Vec<_> = rows.iter().map(|row| row.top.clone()).collect();
                let current = this.update(cx, |this, cx| {
                    let group = this
                        .groups
                        .iter_mut()
                        .find(|group| this.read == read && group.project.folder == folder);
                    let Some(group) = group else { return false };
                    let old = group.rows.take().unwrap_or_default();
                    let size = |row: &Row| old.iter().find(|line| line.row.top == row.top)?.size;
                    group.rows = Some(
                        rows.into_iter()
                            .map(|row| Line {
                                size: size(&row),
                                row,
                            })
                            .collect(),
                    );
                    cx.notify();
                    true
                });
                if !current.unwrap_or(false) {
                    return;
                }
                // Sizes take longer, so they come one by one.
                for top in tops {
                    let folder = top.clone();
                    let size = cx.background_spawn(async move { worktrees::size(&folder) });
                    let size = size.await;
                    let shown = this.update(cx, |this, cx| {
                        let lines = this.groups.iter_mut().filter_map(|g| g.rows.as_mut());
                        for line in lines.flatten().filter(|line| line.row.top == top) {
                            line.size = Some(size);
                        }
                        cx.notify();
                        this.read == read
                    });
                    if !shown.unwrap_or(false) {
                        return;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// Does something slow to a worktree, then reads the list again.
    fn work(
        &mut self,
        top: PathBuf,
        cx: &mut Context<Self>,
        job: impl FnOnce() -> Result<Option<String>, String> + Send + 'static,
    ) {
        if self.busy.contains(&top) {
            return;
        }
        self.busy.push(top.clone());
        self.asked = None;
        self.said = None;
        let task = cx.background_spawn(async move { job() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy.retain(|busy| *busy != top);
                if let Some(said) = result.transpose() {
                    this.said = Some((top, said));
                }
                this.reload(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn bring(&mut self, project: Project, id: String, top: PathBuf, cx: &mut Context<Self>) {
        self.work(top, cx, move || {
            match worktrees::bring(&project, &project.runs_dir().join(id)) {
                Ok(n) => Ok(Some(format!("{} came into the project.", count(n, "file")))),
                Err(Refused::Problem(problem)) => Err(problem),
                Err(Refused::Clash(files)) => Err(format!(
                    "Nothing was changed, because the project changed on the same lines of {}. \
                     Open the chat to let its agent fix it.",
                    files.join(", ")
                )),
            }
        });
    }

    fn remove(&mut self, project: Project, row: &Row, cx: &mut Context<Self>) {
        let top = row.top.clone();
        let id = row.chat.as_ref().map(|(id, _)| id.clone());
        self.work(top.clone(), cx, move || {
            match id {
                Some(id) => worktrees::remove(&project, &project.runs_dir().join(id)),
                None => worktrees::remove_other(&project, &top),
            }
            .map(|()| None)
        });
    }

    fn remove_finished(&mut self, cx: &mut Context<Self>) {
        let mut finished = vec![];
        for group in &self.groups {
            for line in group.rows.iter().flatten() {
                if is_finished(&line.row, group.live(&line.row, cx)) {
                    finished.push((group.project.clone(), line.row.clone()));
                }
            }
        }
        for (project, row) in finished {
            self.remove(project, &row, cx);
        }
    }

    fn line(&self, group: &Group, line: &Line, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, danger, muted) = (theme.border, theme.danger, theme.muted_foreground);
        let row = &line.row;
        let live = group.live(row, cx);
        let busy = self.busy.contains(&row.top);
        let key = row.top.display().to_string();
        let id = |what: &str| SharedString::from(format!("{what}-{key}"));
        let folder = row.top.file_name().unwrap_or_default().to_string_lossy();
        let title = match (&row.chat, &row.branch) {
            (Some((_, title)), _) if !title.is_empty() => title.clone(),
            (_, Some(branch)) => branch.clone(),
            _ => folder.to_string(),
        };
        let waiting = *row.waiting.as_ref().unwrap_or(&0);
        let commits = count(row.commits, "commit");
        let (state, color) = match (live, &row.waiting) {
            (Some(State::Waiting), _) => ("Waiting for you".into(), theme.warning),
            (Some(_), _) => ("Working".into(), theme.primary),
            _ if row.missing => ("Its folder is gone".into(), danger),
            (_, Err(problem)) => (problem.clone(), danger),
            (_, Ok(0)) if row.commits > 0 => {
                (format!("{commits} on no other branch"), theme.warning)
            }
            (_, Ok(0)) if row.chat.is_some() => ("All in the project".into(), theme.success),
            (_, Ok(0)) => ("Nothing unsaved".into(), theme.success),
            (_, Ok(n)) if row.chat.is_some() => (
                format!("{} not in the project", count(*n, "file")),
                theme.warning,
            ),
            (_, Ok(n)) => (
                format!("{} not committed", count(*n, "file")),
                theme.warning,
            ),
        };
        let mut about = vec![row.branch.clone().unwrap_or_else(|| "no branch".into())];
        if row.chat.is_none() {
            about.push("not made by Motto".into());
        }
        about.extend(row.age.clone());
        if !row.missing {
            about.push(line.size.map_or_else(|| "…".into(), megabytes));
        }

        let open = row.chat.as_ref().map(|(chat, _)| {
            let (project, chat) = (group.project.folder.clone(), chat.clone());
            Button::new(id("open"))
                .label("Open chat")
                .small()
                .ghost()
                .on_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
                    cx.emit(OpenChat {
                        project: project.clone(),
                        id: chat.clone(),
                        apart: event.modifiers().platform,
                    });
                }))
        });
        let in_use = group.folder_in_use(cx);
        let bring = row.chat.as_ref().filter(|_| waiting > 0 && live.is_none());
        let bring = bring.map(|(chat, _)| {
            let (project, chat, top) = (group.project.clone(), chat.clone(), row.top.clone());
            Button::new(id("bring"))
                .label("Bring into project")
                .tooltip(if in_use {
                    "Wait until no chat is working in the project folder"
                } else {
                    "Puts this work into the project folder. Nothing is committed."
                })
                .small()
                .disabled(in_use || busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bring(project.clone(), chat.clone(), top.clone(), cx);
                }))
        });
        let top = row.top.clone();
        let finder = ui::icon_button(id("finder"), "folder-search", "Show in Finder")
            .small()
            .disabled(row.missing)
            .on_click(move |_, _, cx| cx.reveal_path(&top));
        // Git would refuse too, but it is better to say so before.
        let blocked = if live.is_some() {
            Some("Its chat is not done yet")
        } else if row.chat.is_none() && waiting > 0 {
            Some("It has files that are not committed. Save them first")
        } else {
            None
        };
        let sure = is_finished(row, live) || row.missing;
        let (project, target) = (group.project.clone(), row.clone());
        let remove = ui::icon_button(
            id("remove"),
            "trash",
            blocked.unwrap_or("Remove this worktree"),
        )
        .small()
        .loading(busy)
        .disabled(blocked.is_some() || busy)
        .on_click(cx.listener(move |this, _, _, cx| {
            if sure {
                this.remove(project.clone(), &target, cx);
            } else {
                this.said = None;
                this.asked = Some(target.top.clone());
                cx.notify();
            }
        }));

        let confirm = (self.asked.as_ref() == Some(&row.top)).then(|| {
            let mut text = String::new();
            if row.chat.is_some() && waiting > 0 {
                text += &format!(
                    "{} not in the project. Motto remembers them, and they come back when you \
                     reply in the chat. ",
                    match waiting {
                        1 => "1 file is".into(),
                        n => format!("{n} files are"),
                    }
                );
            }
            if row.commits > 0 {
                text += &match &row.branch {
                    Some(branch) => format!("{commits} will stay on the branch {branch}. "),
                    None => format!("{commits} on no branch will be hard to find again. "),
                };
            }
            text += "Ignored files, such as builds, are deleted for good.";
            let (project, target) = (group.project.clone(), row.clone());
            h_flex()
                .pl(px(18.))
                .gap_2()
                .child(ui::note(text, cx).flex_1().min_w_0())
                .child(
                    Button::new(id("keep"))
                        .label("Cancel")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.asked = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(id("sure"))
                        .label("Remove")
                        .small()
                        .danger()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove(project.clone(), &target, cx);
                        })),
                )
        });
        let said = self.said.as_ref().filter(|(top, _)| *top == row.top);
        let said = said.map(|(_, said)| {
            let (text, color) = match said {
                Ok(text) => (text, muted),
                Err(text) => (text, danger),
            };
            div()
                .pl(px(18.))
                .text_xs()
                .text_color(color)
                .child(text.clone())
        });
        v_flex()
            .px_3()
            .py_2()
            .gap_1()
            .when(!first, |d| d.border_t_1().border_color(border))
            .child(
                h_flex()
                    .gap_3()
                    .child(div().size(px(7.)).flex_shrink_0().rounded_full().bg(color))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap_2()
                                    .child(div().min_w_0().truncate().child(title))
                                    .child(ui::note(state, cx).flex_shrink_0()),
                            )
                            .child(ui::note(about.join(" · "), cx).truncate()),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .children(bring)
                            .children(open)
                            .child(finder)
                            .child(remove),
                    ),
            )
            .children(confirm)
            .children(said)
            .into_any_element()
    }
}

fn name(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

impl Render for Worktrees {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let reading = self.groups.iter().any(|group| group.rows.is_none());
        let lines = || self.groups.iter().filter_map(|g| g.rows.as_ref()).flatten();
        let (total, space) = (
            lines().count(),
            lines().filter_map(|line| line.size).sum::<u64>(),
        );
        let finished: usize = self
            .groups
            .iter()
            .flat_map(|g| g.rows.iter().flatten().map(move |line| (g, line)))
            .filter(|(g, line)| is_finished(&line.row, g.live(&line.row, cx)))
            .count();
        let summary = match total {
            0 if reading => "Looking for worktrees…".into(),
            0 => "None right now. When you start a chat, press Project folder under the message \
                  box to give it a worktree: its own copy of the project, on its own branch."
                .into(),
            n => format!("{}, {} in all", count(n, "worktree"), megabytes(space)),
        };
        let groups: Vec<_> = self
            .groups
            .iter()
            .filter(|group| group.rows.as_ref().is_some_and(|rows| !rows.is_empty()))
            .map(|group| {
                let rows: Vec<_> = group
                    .rows
                    .iter()
                    .flatten()
                    .enumerate()
                    .map(|(at, line)| self.line(group, line, at == 0, cx))
                    .collect();
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .px_3()
                            .gap_2()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Icon::empty().path("icons/folder.svg").small())
                            .child(name(&group.project.folder)),
                    )
                    .child(
                        v_flex()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(border)
                            .overflow_hidden()
                            .children(rows),
                    )
            })
            .collect();
        v_flex()
            .id("worktrees")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(WIDTH))
                    .mx_auto()
                    .px_6()
                    .pt(px(40.))
                    .pb_8()
                    .gap_6()
                    .child(
                        h_flex()
                            .px_3()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_2xl()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Worktrees"),
                                    )
                                    .child(ui::note(summary, cx)),
                            )
                            .when(finished > 0, |d| {
                                d.child(
                                    Button::new("remove-finished")
                                        .label(format!("Remove {finished} finished"))
                                        .tooltip(
                                            "Removes worktrees whose chat is done and whose work \
                                             is all in the project",
                                        )
                                        .small()
                                        .disabled(!self.busy.is_empty())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.remove_finished(cx)),
                                        ),
                                )
                            }),
                    )
                    .children(groups),
            )
    }
}
