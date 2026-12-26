//! The window: the projects, which one is showing, and which of its screens.

mod chats;
mod needs;
mod tabs;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext, ClickEvent, Context, Entity, FocusHandle, Hsla, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Editor, EditorState, InputEvent};
use gpui_component::menu::PopupMenu;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};
use motto_core::agents::data_dir;
use motto_core::project::Project;
use motto_core::projects::{self, Projects};
use motto_core::tabs::{Page, Tabs, View};

use crate::diagram::State;
use crate::flows::{Flows, OpenContext, OpenRun, Told};
use crate::github::GitHub;
use crate::library::{Apart, Diagrams, Use};
use crate::models::Models;
use crate::settings::Settings;
use crate::ui;
use crate::usage::Usage;
use crate::worktrees::{OpenChat, Worktrees};
use crate::{NewChat, OpenFolder, ToggleSidebar};

use tabs::apart;

pub fn bind_keys(cx: &mut App) {
    chats::bind_keys(cx);
    tabs::bind_keys(cx);
}

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Flows,
    Diagrams,
    Worktrees,
    Settings,
    Context,
}

struct Open {
    project: Project,
    flows: Entity<Flows>,
    context: Entity<EditorState>,
    _subscriptions: [Subscription; 5],
}

pub struct Motto {
    projects: Projects,
    /// Every project opened since the app started. They stay open, so runs go on
    /// and unsent text is kept while another project is showing.
    opened: Vec<Open>,
    current: Option<PathBuf>,
    /// The project row under the pointer. Its hidden buttons only take mouse clicks then.
    hovered: Option<PathBuf>,
    /// Listed folders that are gone. Checked off the UI thread, since a folder on a slow
    /// mount can take a while to answer.
    missing: HashSet<PathBuf>,
    /// Each folder is checked on its own, so a stalled mount holds up only itself. One
    /// check per folder at a time. A request that comes while one runs makes the running
    /// answer stale, and the folder is checked again when it ends.
    probing: HashSet<PathBuf>,
    stale: HashSet<PathBuf>,
    sidebar: bool,
    tabs: Tabs,
    tab_scroll: ScrollHandle,
    /// What the tab on screen shows.
    screen: Screen,
    /// Has the keyboard on pages without a place to write, so that shortcuts work there.
    rest: FocusHandle,
    usage: Entity<Usage>,
    models: Entity<Models>,
    diagrams: Entity<Diagrams>,
    worktrees: Entity<Worktrees>,
    settings: Entity<Settings>,
    github: Entity<GitHub>,
    /// The menu of a chat that was opened last.
    menu: Option<WeakEntity<PopupMenu>>,
    renaming: Option<chats::Renaming>,
    /// The notifications that the system still shows.
    notified: HashSet<String>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Motto {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let models = cx.new(|_| Models::default());
        let diagrams = cx.new(|cx| Diagrams::new(models.clone(), window, cx));
        let worktrees = cx.new(|_| Worktrees::new());
        let usage = cx.new(|_| Usage::new());
        let settings = cx.new(|cx| Settings::new(models.clone(), usage.clone(), cx));
        let github = cx.new(|cx| GitHub::new(window, cx));
        let _subscriptions = vec![
            cx.subscribe_in(
                &worktrees,
                window,
                |this, _, event: &OpenChat, window, cx| {
                    let id = event.id.clone();
                    this.open_chat(&event.project, id, None, event.apart, window, cx);
                },
            ),
            cx.subscribe_in(&diagrams, window, |this, _, event: &Apart, window, cx| {
                let view = View::Diagram {
                    name: event.name.clone(),
                    own: event.own,
                };
                this.go(view, true, window, cx);
            }),
            cx.observe(&diagrams, |this, _, cx| this.follow_screen(cx)),
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::theme::follow_system(window, cx);
            }),
            // Coming back from Finder, a folder may have been restored or removed.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh_missing(cx);
                    // Somebody may have committed in a terminal.
                    this.github.update(cx, |github, cx| github.read(cx));
                    this.see(window, cx);
                }
            }),
            cx.subscribe_in(&diagrams, window, |this, _, event: &Use, window, cx| {
                this.go(View::New, false, window, cx);
                if let Some(open) = this.current() {
                    let name = event.0.clone();
                    open.flows
                        .clone()
                        .update(cx, |flows, cx| flows.use_diagram(name, window, cx));
                }
            }),
        ];
        let projects = Projects::load(data_dir());
        let mut this = Self {
            worktrees,
            settings,
            github,
            tabs: Tabs::load(data_dir().join("tabs.json"), projects.folders()),
            tab_scroll: ScrollHandle::new(),
            rest: cx.focus_handle(),
            projects,
            opened: vec![],
            current: None,
            hovered: None,
            missing: HashSet::new(),
            probing: HashSet::new(),
            stale: HashSet::new(),
            sidebar: true,
            screen: Screen::Flows,
            usage,
            models,
            diagrams,
            menu: None,
            renaming: None,
            notified: HashSet::new(),
            error: None,
            _subscriptions,
        };
        let asked = std::env::args().nth(1).map(PathBuf::from);
        let page = asked.map(|folder| Page::new(Some(folder), View::Home));
        if !page.is_some_and(|page| this.visit(page, None, true, window, cx)) {
            let error = this.error.take();
            match this
                .projects
                .last()
                .filter(|_| this.tabs.active().is_none())
            {
                Some(folder) => this.home(&folder, false, window, cx),
                None => this.settle(window, cx),
            }
            this.error = error.or(this.error.take());
        }
        this.refresh_missing(cx);
        Self::watch_missing(cx);
        Self::listen(window, cx);
        this
    }

    /// Something changed, so answers that are still on their way are out of date.
    fn refresh_missing(&mut self, cx: &mut Context<Self>) {
        for folder in self.projects.folders().to_vec() {
            self.probe(folder, true, cx);
        }
    }

    /// The timer's look. A slow check is left to finish, or none would ever count.
    fn poll_missing(&mut self, cx: &mut Context<Self>) {
        for folder in self.projects.folders().to_vec() {
            self.probe(folder, false, cx);
        }
    }

    fn probe(&mut self, folder: PathBuf, changed: bool, cx: &mut Context<Self>) {
        if !self.probing.insert(folder.clone()) {
            if changed {
                self.stale.insert(folder);
            }
            return;
        }
        let path = folder.clone();
        let task = cx.background_spawn(async move { projects::is_missing(&path) });
        cx.spawn(async move |this, cx| {
            let gone = task.await;
            this.update(cx, |this, cx| {
                this.probing.remove(&folder);
                if this.stale.remove(&folder) {
                    return this.probe(folder, true, cx);
                }
                let listed = this.projects.folders().contains(&folder);
                let changed = if gone && listed {
                    this.missing.insert(folder)
                } else {
                    this.missing.remove(&folder)
                };
                if changed {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Looks again every few seconds, since a folder can come or go from outside the app.
    fn watch_missing(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;
                if this.update(cx, |this, cx| this.poll_missing(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// A hidden button should not act on a mouse click that did not start over its row.
    /// A keyboard or VoiceOver press is always fine.
    fn may_press(&self, event: &ClickEvent, folder: &Path) -> bool {
        event.is_keyboard() || self.hovered.as_deref() == Some(folder)
    }

    fn find(&self, folder: &Path) -> Option<&Open> {
        self.opened.iter().find(|o| o.project.folder == folder)
    }

    fn current(&self) -> Option<&Open> {
        self.find(self.current.as_deref()?)
    }

    /// Makes this the current project. True when it opened. The folder may have been saved under another path.
    fn open(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let project = match Project::open(folder) {
            Ok(project) => project,
            Err(e) => {
                self.error = Some(format!("Could not open {}: {e}", folder.display()));
                self.refresh_missing(cx);
                cx.notify();
                return false;
            }
        };
        self.error = self
            .projects
            .opened(&project.folder)
            .err()
            .map(|e| format!("The list of projects was not saved: {e}"));
        self.refresh_missing(cx);
        self.current = Some(project.folder.clone());
        if self.current().is_none() {
            let open = self.load(project, window, cx);
            self.opened.push(open);
        }
        true
    }

    /// Shows one chat of a project.
    fn open_chat(
        &mut self,
        folder: &Path,
        id: String,
        title: Option<String>,
        apart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = Page::new(Some(folder.into()), View::Chat(id));
        self.visit(page, title, apart, window, cx);
    }

    /// Shows a page of the current project.
    fn go(&mut self, view: View, apart: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.visit(Page::new(None, view), None, apart, window, cx);
    }

    fn load(&self, project: Project, window: &mut Window, cx: &mut Context<Self>) -> Open {
        let context = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
                .soft_wrap(true)
                .default_value(project.context())
        });
        let path = project.context_path();
        let saves = cx.subscribe(&context, move |this, editor, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.error = std::fs::write(&path, editor.read(cx).value().as_str())
                    .err()
                    .map(|e| format!("Shared context was not saved: {e}"));
                cx.notify();
            }
        });
        let (models, github) = (self.models.clone(), self.github.clone());
        let flows = cx.new(|cx| Flows::new(project.clone(), models, github, window, cx));
        let opens = cx.subscribe_in(&flows, window, |this, _, _: &OpenContext, window, cx| {
            this.go(View::Context, false, window, cx);
        });
        let folder = project.folder.clone();
        let shows = cx.subscribe_in(
            &flows,
            window,
            move |this, flows, event: &OpenRun, window, cx| {
                let title = flows.read(cx).name_of(&event.id);
                this.open_chat(&folder, event.id.clone(), title, event.apart, window, cx);
            },
        );
        // Another chat may work in another folder, and one that is done changed files.
        let moves = cx.observe_in(&flows, window, |this, flows, window, cx| {
            if this.current().is_some_and(|open| open.flows == flows) {
                this.github
                    .update(cx, |github, cx| github.follow(&flows, window, cx));
            }
            this.follow_screen(cx);
            this.see(window, cx);
        });
        let folder = project.folder.clone();
        let tells = cx.subscribe_in(&flows, window, move |this, _, event: &Told, window, cx| {
            this.told(&folder, &event.0, window, cx);
        });
        Open {
            flows,
            context,
            project,
            _subscriptions: [saves, opens, shows, moves, tells],
        }
    }

    /// Takes a project off the list, and shows another if it was the current one.
    fn remove(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let live = |open: &Open| open.flows.read(cx).live().is_some();
        if self.find(folder).is_some_and(live) {
            return;
        }
        self.error = self
            .projects
            .remove(folder)
            .err()
            .map(|e| format!("The list of projects was not saved: {e}"));
        self.opened.retain(|o| o.project.folder != folder);
        self.refresh_missing(cx);
        self.tabs.drop_project(folder);
        if self.current.as_deref() == Some(folder) {
            self.current = None;
            let error = self.error.take();
            self.settle(window, cx);
            self.error = error.or(self.error.take());
        }
        cx.notify();
    }

    /// Puts the cursor where typing makes sense on this screen.
    fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.current() else {
            return self.rest.focus(window, cx);
        };
        match self.screen {
            Screen::Flows => open.flows.update(cx, |flows, cx| flows.focus(window, cx)),
            Screen::Diagrams | Screen::Worktrees | Screen::Settings => self.rest.focus(window, cx),
            Screen::Context => open
                .context
                .update(cx, |editor, cx| editor.focus(window, cx)),
        }
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await
                && let Some(folder) = paths.first()
            {
                let _ = this.update_in(cx, |this, window, cx| this.home(folder, false, window, cx));
            }
        })
        .detach();
    }

    fn show(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = screen;
        if let Some(flows) = self.current().map(|open| open.flows.clone()) {
            self.github
                .update(cx, |github, cx| github.follow(&flows, window, cx));
        }
        match (screen, self.current()) {
            (Screen::Flows, Some(open)) => open
                .flows
                .clone()
                .update(cx, |flows, cx| flows.refresh(window, cx)),
            (Screen::Worktrees, _) => {
                let there = |folder: &&PathBuf| !self.missing.contains(*folder);
                let projects = self.projects.folders().iter().filter(there);
                let projects = projects
                    .filter_map(|folder| match self.find(folder) {
                        Some(open) => Some((open.project.clone(), Some(open.flows.clone()))),
                        None => Some((Project::open(folder).ok()?, None)),
                    })
                    .collect();
                self.worktrees
                    .update(cx, |worktrees, cx| worktrees.show(projects, cx));
            }
            (Screen::Settings, _) => self.settings.update(cx, |settings, cx| settings.show(cx)),
            _ => {}
        }
        // Later, since whoever calls this may be about to open another chat.
        cx.defer_in(window, |this, window, cx| this.see(window, cx));
        self.focus(window, cx);
        cx.notify();
    }

    fn new_chat(&mut self, apart: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.current.is_some() {
            self.go(View::New, apart, window, cx);
        }
    }

    /// Shows the main page of a project.
    fn home(&mut self, folder: &Path, apart: bool, window: &mut Window, cx: &mut Context<Self>) {
        let page = Page::new(Some(folder.into()), View::Home);
        self.visit(page, None, apart, window, cx);
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar = !self.sidebar;
        cx.notify();
    }

    fn sidebar_button(&self, cx: &mut Context<Self>) -> Button {
        ui::icon_button("sidebar", "panel-left", "Show or hide the sidebar")
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
    }

    fn side_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let accent = cx.theme().sidebar_accent;
        let current = self.current();
        let on_diagrams = self.screen == Screen::Diagrams;
        let on_worktrees = self.screen == Screen::Worktrees;
        let on_settings = self.screen == Screen::Settings;
        let blank = current.is_some_and(|open| open.flows.read(cx).is_blank());
        let on_new = self.screen == Screen::Flows && blank;
        v_flex()
            .w(px(270.))
            .h_full()
            .flex_shrink_0()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                // Room for the window buttons.
                h_flex()
                    .h(px(HEADER))
                    .flex_shrink_0()
                    .pl(px(WINDOW_BUTTONS))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(self.sidebar_button(cx))
                    .child(ui::moves_window(div()).flex_1().h_full()),
            )
            .child(
                v_flex()
                    .p_2()
                    .gap(px(2.))
                    .when(current.is_some(), |d| {
                        d.child(
                            ui::row("new-chat", "square-pen", "New chat")
                                .toggled(on_new)
                                .when(on_new, |row| row.bg(accent))
                                .on_click(cx.listener(|this, event, window, cx| {
                                    this.new_chat(apart(event), window, cx)
                                })),
                        )
                    })
                    .child(
                        ui::row("diagrams", "workflow", "Diagrams")
                            .toggled(on_diagrams)
                            .when(on_diagrams, |row| row.bg(accent))
                            .on_click(cx.listener(|this, event, window, cx| {
                                this.go(View::Diagrams, apart(event), window, cx)
                            })),
                    )
                    .child(
                        ui::row("worktrees", "git-branch", "Worktrees")
                            .toggled(on_worktrees)
                            .when(on_worktrees, |row| row.bg(accent))
                            .on_click(cx.listener(|this, event, window, cx| {
                                this.go(View::Worktrees, apart(event), window, cx)
                            })),
                    ),
            )
            .children(self.needs_you(cx))
            .child(
                h_flex()
                    .pl_4()
                    .pr_3()
                    .pt_3()
                    .pb_1()
                    .justify_between()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Projects"),
                    )
                    .child(
                        ui::icon_button("add-project", "folder-plus", "Add a project folder")
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.choose_folder(window, cx)),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .id("projects")
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .gap(px(2.))
                    .overflow_y_scroll()
                    .children(
                        self.projects
                            .folders()
                            .iter()
                            .map(|folder| self.project_rows(folder, cx)),
                    ),
            )
            .child(
                div()
                    .p_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.usage.clone())
                    .child(
                        ui::row("settings", "settings", "Settings")
                            .toggled(on_settings)
                            .when(on_settings, |row| row.bg(accent))
                            .on_click(cx.listener(|this, event, window, cx| {
                                this.go(View::Settings, apart(event), window, cx)
                            })),
                    ),
            )
    }

    /// A project, and its context and chats when it is the current one.
    fn project_rows(&self, folder: &Path, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let path = folder.display().to_string();
        let name = folder
            .file_name()
            .map_or(path.clone(), |name| name.to_string_lossy().into_owned());
        let current = self.current.as_deref() == Some(folder);
        let flows = self.find(folder).map(|open| open.flows.read(cx));
        let live = flows.and_then(|flows| flows.live());
        let group = SharedString::from(format!("project-{path}"));
        let (to_open, to_remove, to_add) =
            (folder.to_owned(), folder.to_owned(), folder.to_owned());
        let accent = cx.theme().sidebar_accent;
        let hover = cx.theme().accent;
        let on_home =
            current && self.screen == Screen::Flows && flows.is_some_and(|flows| flows.is_home());
        let missing = self.missing.contains(folder);
        let parent = self.projects.parent_hint(folder);
        let muted = cx.theme().muted_foreground;
        // Clear until the row is hovered, not removed, so VoiceOver can still reach them.
        let add = div().when(missing, |d| d.invisible()).child(
            ui::hidden_until(
                ui::icon_button(format!("chat-{path}"), "plus", "New chat in this project"),
                group.clone(),
            )
            .on_click(cx.listener(move |this, event, window, cx| {
                if !this.may_press(event, &to_add) {
                    return;
                }
                let page = Page::new(Some(to_add.clone()), View::New);
                this.visit(page, None, apart(event), window, cx);
            })),
        );
        let end = match live {
            Some(state) => dot(&path, state, cx).into_any_element(),
            None => ui::slot()
                .child(
                    ui::hidden_until(
                        ui::icon_button(
                            format!("remove-{path}"),
                            "x",
                            "Remove from this list. The folder stays as it is.",
                        ),
                        group.clone(),
                    )
                    .on_click(cx.listener(move |this, event, window, cx| {
                        if this.may_press(event, &to_remove) {
                            this.remove(&to_remove, window, cx)
                        }
                    })),
                )
                .into_any_element(),
        };
        let hover_folder = folder.to_owned();
        let icon = if current { "folder-open" } else { "folder" };
        v_flex()
            .w_full()
            .gap(px(2.))
            .child(
                h_flex()
                    .id(SharedString::from(format!("row-{path}")))
                    .group(group)
                    .on_hover(cx.listener(move |this, hovered: &bool, _, _| {
                        if *hovered {
                            this.hovered = Some(hover_folder.clone());
                        } else if this.hovered.as_deref() == Some(hover_folder.as_path()) {
                            this.hovered = None;
                        }
                    }))
                    .w_full()
                    .rounded(px(8.))
                    .when(on_home, |d| d.bg(accent).hover(|d| d.bg(hover)))
                    .child(
                        div().flex_1().min_w_0().child(
                            ui::row_with_hint(
                                format!("open-{path}"),
                                icon,
                                name,
                                parent.map(|parent| (parent, muted)),
                            )
                            .when(missing, |row| row.text_color(muted))
                            .tooltip(if missing {
                                SharedString::from("Folder not found")
                            } else {
                                SharedString::from(path)
                            })
                            .on_click(cx.listener(
                                move |this, event, window, cx| {
                                    this.home(&to_open, apart(event), window, cx)
                                },
                            )),
                        ),
                    )
                    .child(add)
                    .child(end),
            )
            .when_some(self.current().filter(|_| current), |rows, open| {
                rows.child(self.run_rows(open, cx))
            })
    }

    fn run_rows(&self, open: &Open, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let accent = cx.theme().sidebar_accent;
        let muted = cx.theme().muted_foreground;
        let on_context = self.screen == Screen::Context;
        let flows = open.flows.read(cx);
        let runs = flows.runs().clone();
        let away = flows.archived().map(<[_]>::to_vec);
        let more = runs.total - runs.rows.len();
        let rows: Vec<_> = runs
            .rows
            .into_iter()
            .map(|run| self.run_row(open, run, false, cx))
            .collect();
        let shelf = (runs.archived > 0).then(|| match away {
            Some(_) => "Hide archived".into(),
            None => format!("Archived ({})", runs.archived),
        });
        let away: Vec<_> = away
            .into_iter()
            .flatten()
            .map(|run| self.run_row(open, run, true, cx))
            .collect();
        v_flex()
            .w_full()
            .pb_1()
            .gap(px(2.))
            .child(
                div().pl(px(ui::NEST)).child(
                    ui::row("context", "book-open", "Shared context")
                        .toggled(on_context)
                        .when(on_context, |row| row.bg(accent))
                        .on_click(cx.listener(|this, event, window, cx| {
                            this.go(View::Context, apart(event), window, cx)
                        })),
                ),
            )
            .when(rows.is_empty() && shelf.is_none(), |d| {
                d.child(
                    div()
                        .pl(px(ui::LABEL))
                        .h(px(ui::ROW_HEIGHT))
                        .flex()
                        .items_center()
                        .text_sm()
                        .text_color(muted)
                        .child("No chats yet"),
                )
            })
            .children(rows)
            .when(more > 0, |d| {
                d.child(
                    ui::action_row("more-runs", format!("Show more ({more})"))
                        .text_color(muted)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(open) = this.current() {
                                open.flows
                                    .clone()
                                    .update(cx, |flows, cx| flows.more_runs(cx));
                            }
                        })),
                )
            })
            .children(shelf.map(|label| {
                ui::action_row("archived", label)
                    .text_color(muted)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(open) = this.current() {
                            open.flows
                                .clone()
                                .update(cx, |flows, cx| flows.toggle_archived(cx));
                        }
                    }))
            }))
            .children(away)
    }

    /// The line above the page: the tabs, and what can be shown or hidden.
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let panel = self
            .current()
            .filter(|open| self.screen == Screen::Flows && !open.flows.read(cx).is_home())
            .map(|open| open.flows.clone());
        h_flex()
            .w_full()
            .h(px(HEADER))
            .flex_shrink_0()
            .pl_2()
            .pr_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(!self.sidebar, |d| {
                d.pl(px(WINDOW_BUTTONS)).child(self.sidebar_button(cx))
            })
            .child(self.tab_strip(cx))
            .child(ui::moves_window(div()).flex_1().min_w(px(40.)).h_full())
            .children(panel.map(|flows| {
                let open = flows.read(cx).panel_open();
                ui::icon_button("panel", "panel-right", "Show or hide the flow")
                    .small()
                    .toggled(open)
                    .on_click(move |_, _, cx| flows.update(cx, |flows, cx| flows.toggle_panel(cx)))
            }))
    }
}

/// The height of the line that holds the window buttons, and how far they reach.
const HEADER: f32 = 44.;
const WINDOW_BUTTONS: f32 = 88.;

/// Says that a run is going, or that it waits for the person.
fn dot(id: &str, state: State, cx: &App) -> impl IntoElement + use<> {
    let (color, label) = match state {
        State::Waiting => (cx.theme().warning, "Waiting for you"),
        _ => (cx.theme().primary, "Running"),
    };
    light(id, color, label)
}

/// A small round light that says what it means when the pointer is on it.
fn light(id: &str, color: Hsla, label: &'static str) -> impl IntoElement + use<> {
    div()
        .id(SharedString::from(format!("live-{id}")))
        .w(px(ui::SLOT))
        .flex()
        .justify_center()
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        .child(div().size(px(7.)).rounded_full().bg(color))
}

impl Render for Motto {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screen = match self.current() {
            _ if self.screen == Screen::Diagrams => self.diagrams.clone().into_any_element(),
            _ if self.screen == Screen::Worktrees => self.worktrees.clone().into_any_element(),
            _ if self.screen == Screen::Settings => self.settings.clone().into_any_element(),
            None => v_flex()
                .size_full()
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Open a project folder"),
                        )
                        .child(ui::note(
                            "Claude, ChatGPT and Grok will share this folder and its context.",
                            cx,
                        ))
                        .child(Button::new("open").label("Open folder").primary().on_click(
                            cx.listener(|this, _, window, cx| this.choose_folder(window, cx)),
                        )),
                )
                .into_any_element(),
            Some(open) => match self.screen {
                Screen::Diagrams | Screen::Worktrees | Screen::Settings | Screen::Flows => open.flows.clone().into_any_element(),
                Screen::Context => v_flex()
                    .size_full()
                    .child(
                        v_flex()
                            .px_6()
                            .py_3()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(format!("Shared context of {}", open.project.name())),
                            )
                            .child(ui::note(
                                "Only this project has it. Its agents read it before each task, in every \
                                     diagram. Saved as you type in .motto/CONTEXT.md.",
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(Editor::new(&open.context).h_full().bordered(false)),
                    )
                    .into_any_element(),
            },
        };
        let body = h_flex()
            .size_full()
            .items_start()
            .when(self.sidebar, |d| d.child(self.side_bar(cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.header(cx))
                    .child(div().flex_1().min_h_0().w_full().child(screen)),
            );
        self.tab_actions(v_flex(), cx)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(div().track_focus(&self.rest))
            .on_action(
                cx.listener(|this, _: &OpenFolder, window, cx| this.choose_folder(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NewChat, window, cx| this.new_chat(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .when_some(self.error.clone(), |d, error| {
                d.child(ui::problem(error, cx))
            })
            .child(div().flex_1().min_h_0().child(body))
    }
}
