//! The chats of a project in the sidebar, and what a right click on one can do.

use std::path::{Path, PathBuf};
use std::process::Command;

use gpui::{
    Action, App, AppContext, ClipboardItem, Context, Entity, Focusable, InteractiveElement,
    IntoElement, KeyBinding, KeyDownEvent, ParentElement, PromptButton, PromptLevel, SharedString,
    Styled, Subscription, WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use gpui_base::actions::Cancel;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex};
use motto_core::history::Summary;
use motto_core::project::Project;
use motto_core::{chats, worktrees};

use super::tabs::apart;
use super::{Motto, Open, Screen, dot, light};
use crate::flows::Flows;
use crate::ui;

/// What a letter does while the menu of a chat is open, and a click on the same line.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = chat, no_json)]
enum Do {
    /// Opens it in a tab of its own.
    Apart,
    Pin,
    Read,
    Rename,
    Fork,
    Archive,
    Delete,
}

pub fn bind_keys(cx: &mut App) {
    let key = |key, what| KeyBinding::new(key, what, Some("Chat > PopupMenu"));
    cx.bind_keys([
        key("t", Do::Apart),
        key("p", Do::Pin),
        key("u", Do::Read),
        key("r", Do::Rename),
        key("f", Do::Fork),
        key("a", Do::Archive),
        key("backspace", Do::Delete),
    ]);
}

/// The chat of one row, as it was when the row was drawn.
#[derive(Clone)]
struct Chat {
    folder: PathBuf,
    run: Summary,
    title: String,
    /// It is archived.
    away: bool,
    unread: bool,
    /// It works or waits for an answer.
    live: bool,
}

impl Chat {
    fn can(&self, what: &Do) -> bool {
        match what {
            Do::Apart | Do::Rename => true,
            Do::Pin => !self.away,
            // One that is going has to stay in sight, and its files still change.
            Do::Read => !self.away && !self.live,
            Do::Fork | Do::Archive | Do::Delete => !self.live,
        }
    }
}

/// The chat whose name is being written.
pub(super) struct Renaming {
    folder: PathBuf,
    id: String,
    before: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// Programs that open a folder, by the names of their apps.
const TERMINALS: [&str; 4] = ["Terminal", "iTerm", "Ghostty", "Warp"];
const EDITORS: [&str; 6] = [
    "Cursor",
    "Visual Studio Code",
    "Zed",
    "Windsurf",
    "Sublime Text",
    "Xcode",
];

fn find_app(name: &str) -> Option<PathBuf> {
    let own = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications"));
    let shared = ["/Applications", "/System/Applications/Utilities"].map(PathBuf::from);
    let places = shared.into_iter().chain(own);
    let mut apps = places.map(|place| place.join(format!("{name}.app")));
    apps.find(|app| app.is_dir())
}

fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

/// What a chat is called in the list.
fn title(run: &Summary) -> String {
    match run.request.as_str() {
        "" => run.flow_name.clone(),
        request => request.to_owned(),
    }
}

fn files(count: usize) -> String {
    match count {
        1 => "1 file".into(),
        n => format!("{n} files"),
    }
}

/// What the person should know before a chat with this worktree goes.
fn warning(waiting: Option<Result<usize, String>>) -> String {
    let trash = "It goes to the Trash.";
    match waiting {
        None => trash.into(),
        Some(Ok(0)) => format!("{trash} Its worktree is removed."),
        Some(Ok(n)) => format!(
            "{trash} Its worktree is removed too, with work in {} that is not in the project. \
             To keep that, cancel and press Bring into project in the chat first.",
            files(n)
        ),
        Some(Err(problem)) => format!(
            "{trash} Its worktree is removed too, and Motto could not see whether all its work \
             is in the project: {problem}"
        ),
    }
}

impl Motto {
    /// One chat. A right click opens its menu.
    pub(super) fn run_row(
        &self,
        open: &Open,
        run: Summary,
        away: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if let Some(input) = self.renaming_input(&open.project.folder, &run.id) {
            return self.name_row(input, cx).into_any_element();
        }
        let accent = cx.theme().sidebar_accent;
        // The whole row changes, not only the part that is a button.
        let hover = cx.theme().accent;
        let muted = cx.theme().muted_foreground;
        let flows = open.flows.read(cx);
        let shown = flows.shown_id().filter(|_| self.screen == Screen::Flows);
        let current = shown.as_ref() == Some(&run.id);
        let state = flows.live_state(&run.id);
        let unread = flows.unread(&run.id);
        // The slot is always there, so the title does not change width with what is in it.
        let end = ui::slot().map(|slot| match (state, unread) {
            (Some(state), _) => slot.child(dot(&run.id, state, cx)),
            (None, Some(why)) => slot.child(light(&run.id, why.color(cx), why.label())),
            _ if run.pinned => slot.child(icon("pin").xsmall().text_color(muted)),
            _ => slot,
        });
        let chat = Chat {
            folder: open.project.folder.clone(),
            title: title(&run),
            away,
            unread: unread.is_some(),
            live: state.is_some(),
            run,
        };
        let run = &chat.run;
        let (this, for_click, for_menu, for_keys) =
            (cx.weak_entity(), chat.clone(), chat.clone(), chat.clone());
        h_flex()
            .id(SharedString::from(format!("chat-{}", run.id)))
            .key_context("Chat")
            .on_action(cx.listener(move |this, what: &Do, window, cx| {
                this.choose(what, &for_keys, window, cx);
            }))
            .w_full()
            .rounded(px(8.))
            .when(current, |d| d.bg(accent).hover(|d| d.bg(hover)))
            .child(
                div().flex_1().min_w_0().child(
                    ui::text_row(format!("run-{}", run.id), chat.title.clone())
                        .toggled(current)
                        .when(away, |row| row.text_color(muted))
                        .tooltip(run.flow_name.clone())
                        .on_click(cx.listener(move |this, event, window, cx| {
                            this.open_row(&for_click, apart(event), window, cx);
                        })),
                ),
            )
            .child(end)
            .context_menu(move |menu, window, cx| chat_menu(menu, &this, &for_menu, window, cx))
            .into_any_element()
    }

    fn open_row(&mut self, chat: &Chat, apart: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (id, title) = (chat.run.id.clone(), chat.title.clone());
        self.open_chat(&chat.folder, id, Some(title), apart, window, cx);
    }

    /// Does what was picked, by a click or by its letter.
    fn choose(&mut self, what: &Do, chat: &Chat, window: &mut Window, cx: &mut Context<Self>) {
        if !chat.can(what) {
            return;
        }
        // A click has closed the menu already, and a letter has not.
        if let Some(menu) = self.menu.take().and_then(|menu| menu.upgrade())
            && menu.focus_handle(cx).contains_focused(window, cx)
        {
            window.dispatch_action(Box::new(Cancel), cx);
        }
        let Some(open) = self.find(&chat.folder) else {
            return;
        };
        let (flows, id) = (open.flows.clone(), &chat.run.id);
        if *what == Do::Apart {
            return self.open_row(chat, true, window, cx);
        }
        self.error = match what {
            Do::Apart => None,
            Do::Pin => flows
                .update(cx, |flows, cx| flows.pin(id, !chat.run.pinned, cx))
                .err(),
            Do::Read if chat.unread => {
                flows.update(cx, |flows, cx| flows.seen(id, cx));
                None
            }
            Do::Read => flows
                .update(cx, |flows, cx| {
                    flows.mark_unread(id, &chat.title, window, cx)
                })
                .err(),
            Do::Archive => {
                let done = flows.update(cx, |flows, cx| flows.archive(id, !chat.away, window, cx));
                if done.is_ok() && !chat.away {
                    self.tabs.drop_chat(&chat.folder, id);
                }
                done.err()
            }
            Do::Rename => {
                self.rename(chat, window, cx);
                None
            }
            Do::Fork => {
                self.fork(chat, flows, window, cx);
                None
            }
            Do::Delete => {
                self.ask_to_delete(chat, flows, window, cx);
                None
            }
        };
        cx.notify();
    }

    fn renaming_input(&self, folder: &Path, id: &str) -> Option<&Entity<InputState>> {
        let naming = self.renaming.as_ref()?;
        (naming.folder == folder && naming.id == id).then_some(&naming.input)
    }

    /// The row while its name is being written.
    fn name_row(&self, input: &Entity<InputState>, cx: &mut Context<Self>) -> gpui::Div {
        h_flex()
            .w_full()
            .h(px(ui::ROW_HEIGHT))
            // The field starts its text a little before a row does.
            .pl(px(ui::NEST + 2.))
            .rounded(px(8.))
            .bg(cx.theme().sidebar_accent)
            // Like in Finder, a click somewhere else keeps the name.
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.named(cx)))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.renaming = None;
                    this.focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .aria_label("Name of the chat"),
            )
    }

    fn rename(&mut self, chat: &Chat, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(chat.title.clone()));
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        let _subscription =
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.named(cx);
                    this.focus(window, cx);
                }
                InputEvent::Blur => this.named(cx),
                _ => {}
            });
        self.renaming = Some(Renaming {
            folder: chat.folder.clone(),
            id: chat.run.id.clone(),
            before: chat.title.clone(),
            input,
            _subscription,
        });
    }

    fn named(&mut self, cx: &mut Context<Self>) {
        let Some(naming) = self.renaming.take() else {
            return;
        };
        let name = naming.input.read(cx).value();
        if name.trim() != naming.before
            && let Some(open) = self.find(&naming.folder)
        {
            self.error = open
                .flows
                .clone()
                .update(cx, |flows, cx| flows.rename(&naming.id, &name, cx))
                .err();
        }
        cx.notify();
    }

    /// Makes a second chat from this one and shows it.
    fn fork(
        &mut self,
        chat: &Chat,
        flows: Entity<Flows>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.find(&chat.folder) else {
            return;
        };
        let (project, id, folder) = (
            open.project.clone(),
            chat.run.id.clone(),
            chat.folder.clone(),
        );
        let task = cx.background_spawn(async move { chats::fork(&project, &id) });
        cx.spawn_in(window, async move |this, cx| {
            let made = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match made {
                    Ok(id) => {
                        flows.update(cx, |flows, cx| flows.reload_runs(cx));
                        if this.current.as_ref() == Some(&folder) {
                            this.open_chat(&folder, id, None, true, window, cx);
                        }
                    }
                    Err(problem) => this.error = Some(problem),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Gives the chat to another project, and follows it there if it was on screen.
    fn move_chat(&mut self, chat: &Chat, to: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.find(&chat.folder) else {
            return;
        };
        let (project, flows) = (open.project.clone(), open.flows.clone());
        let (id, from) = (chat.run.id.clone(), chat.folder.clone());
        if flows.read(cx).live_state(&id).is_some() {
            return;
        }
        let shown = flows.update(cx, |flows, cx| flows.leave(&id, window, cx));
        // The tab stays until the chat is really gone, unless the screen left it already.
        let apart = shown && self.tabs.drop_chat(&from, &id);
        let title = chat.title.clone();
        let (there, moving) = (to.clone(), id.clone());
        let task = cx.background_spawn(async move {
            let other = Project::open(&there)
                .map_err(|e| format!("Could not open {}: {e}", there.display()))?;
            chats::move_to(&project, &moving, &other)
        });
        cx.spawn_in(window, async move |this, cx| {
            let moved = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                flows.update(cx, |flows, cx| flows.reload_runs(cx));
                if let Some(other) = this.find(&to) {
                    let flows = other.flows.clone();
                    flows.update(cx, |flows, cx| flows.reload_runs(cx));
                }
                let follow = shown && this.waits_in(&from, &flows, cx);
                match moved {
                    Ok(new) => {
                        this.tabs.drop_chat(&from, &id);
                        if follow {
                            this.open_chat(&to, new, Some(title), apart, window, cx);
                        }
                    }
                    Err(problem) => {
                        if follow {
                            this.open_chat(&from, id, Some(title), apart, window, cx);
                        }
                        this.error = Some(problem);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether the person still looks at the main page that took the place of a chat.
    fn waits_in(&self, folder: &Path, flows: &Entity<Flows>, cx: &App) -> bool {
        self.screen == Screen::Flows
            && self.current.as_deref() == Some(folder)
            && flows.read(cx).is_home()
    }

    fn ask_to_delete(
        &mut self,
        chat: &Chat,
        flows: Entity<Flows>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.find(&chat.folder) else {
            return;
        };
        let (project, id) = (open.project.clone(), chat.run.id.clone());
        let folder = chat.folder.clone();
        let question = format!("Delete “{}”?", chat.title);
        let look = {
            let (project, run) = (project.clone(), project.runs_dir().join(&id));
            cx.background_spawn(async move {
                let place = worktrees::of(&run)?;
                // Nothing is lost when the folder went earlier and all its work is in.
                let waiting = worktrees::waiting(&project, &run).map(|files| files.len());
                (!place.is_removed() || waiting != Ok(0)).then_some(waiting)
            })
        };
        cx.spawn_in(window, async move |this, cx| {
            let detail = warning(look.await);
            let answers = [PromptButton::ok("Delete"), PromptButton::cancel("Cancel")];
            let answer = this.update_in(cx, |_, window, cx| {
                window.prompt(PromptLevel::Warning, &question, Some(&detail), &answers, cx)
            })?;
            if answer.await != Ok(0) {
                return Ok(());
            }
            let task = this.update_in(cx, |this, window, cx| {
                // Somebody may have written in it in the meantime.
                if flows.read(cx).live_state(&id).is_some() {
                    this.error = Some("This chat is working. Stop it first.".into());
                    cx.notify();
                    return None;
                }
                let shown = flows.update(cx, |flows, cx| flows.leave(&id, window, cx));
                let apart = shown && this.tabs.drop_chat(&folder, &id);
                let gone = id.clone();
                let task = cx.background_spawn(async move { chats::delete(&project, &gone) });
                Some((shown, apart, task))
            })?;
            if let Some((shown, apart, task)) = task {
                let deleted = task.await;
                this.update_in(cx, |this, window, cx| {
                    flows.update(cx, |flows, cx| flows.reload_runs(cx));
                    if deleted.is_ok() {
                        this.tabs.drop_chat(&folder, &id);
                    } else if shown && this.waits_in(&folder, &flows, cx) {
                        this.open_chat(&folder, id, None, apart, window, cx);
                    }
                    this.error = deleted.err();
                    cx.notify();
                })?;
            }
            gpui::Result::<()>::Ok(())
        })
        .detach();
    }

    /// Opens the folder that a chat works in with one of the person's programs.
    fn open_in(&mut self, app: PathBuf, folder: PathBuf, cx: &mut Context<Self>) {
        let name = app.file_stem().unwrap_or_default().to_string_lossy();
        let failed = format!("{name} could not open {}.", folder.display());
        let task = cx.background_spawn(async move {
            let mut open = Command::new("/usr/bin/open");
            let done = open.arg("-a").arg(app).arg(folder).output();
            done.is_ok_and(|done| done.status.success())
        });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            let _ = this.update(cx, |this, cx| {
                this.error = (!opened).then_some(failed);
                cx.notify();
            });
        })
        .detach();
    }

    /// The other projects of the list, with what tells two of the same name apart.
    fn others(&self, folder: &Path) -> Vec<(PathBuf, String)> {
        let there = |other: &&PathBuf| *other != folder && !self.missing.contains(*other);
        let others = self.projects.folders().iter().filter(there);
        others
            .map(|other| {
                let name = other.file_name().unwrap_or(other.as_os_str());
                let name = name.to_string_lossy();
                let label = match self.projects.parent_hint(other) {
                    Some(parent) => format!("{name} ({parent})"),
                    None => name.into_owned(),
                };
                (other.clone(), label)
            })
            .collect()
    }
}

/// Lines with a letter only name what to do, so that a click and the letter do the same.
fn line(chat: &Chat, what: Do, name: &str, label: &str) -> PopupMenuItem {
    PopupMenuItem::new(label.to_owned())
        .icon(icon(name))
        .disabled(!chat.can(&what))
        .action(Box::new(what))
}

/// A line that does something to the window.
fn step(
    name: &str,
    label: impl Into<SharedString>,
    this: &WeakEntity<Motto>,
    run: impl Fn(&mut Motto, &mut Window, &mut Context<Motto>) + 'static,
) -> PopupMenuItem {
    let this = this.clone();
    PopupMenuItem::new(label)
        .icon(icon(name))
        .on_click(move |_, window, cx| {
            let _ = this.update(cx, |this, cx| run(this, window, cx));
        })
}

fn copy(name: &str, label: &str, text: String) -> PopupMenuItem {
    PopupMenuItem::new(label.to_owned())
        .icon(icon(name))
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

fn chat_menu(
    menu: PopupMenu,
    this: &WeakEntity<Motto>,
    chat: &Chat,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let view = cx.entity().downgrade();
    let known = this.update(cx, |this, _| {
        this.menu = Some(view);
        let project = this.find(&chat.folder)?.project.clone();
        Some((project, this.others(&chat.folder)))
    });
    let Ok(Some((project, others))) = known else {
        return menu;
    };
    // The letters are known once the menu was drawn.
    cx.on_next_frame(window, |_, _, cx| cx.notify());
    let run = project.runs_dir().join(&chat.run.id);
    let place = chats::place(&project, &chat.run.id);
    let branch = worktrees::of(&run).map(|worktree| worktree.branch);

    let menu = menu
        .min_w(px(220.))
        .item(line(chat, Do::Apart, "app-window", "Open in new tab"))
        .submenu_with_icon(
            Some(icon("square-arrow-out-up-right")),
            "Open in",
            window,
            cx,
            {
                let (this, place) = (this.clone(), place.clone());
                move |menu, _, _| {
                    let finder = place.clone();
                    let menu = menu.item(
                        PopupMenuItem::new("Finder")
                            .icon(icon("folder"))
                            .on_click(move |_, _, cx| cx.open_with_system(&finder)),
                    );
                    let add = |menu: PopupMenu, names: &[&'static str], picture: &str| {
                        names.iter().fold(menu, |menu, name| {
                            let Some(app) = find_app(name) else {
                                return menu;
                            };
                            let place = place.clone();
                            menu.item(step(picture, *name, &this, move |this, _, cx| {
                                this.open_in(app.clone(), place.clone(), cx);
                            }))
                        })
                    };
                    let menu = add(menu, &TERMINALS, "terminal").separator();
                    add(menu, &EDITORS, "code")
                }
            },
        );
    let menu = menu.separator();
    let menu = if chat.away {
        menu
    } else {
        let (pin, pinned) = match chat.run.pinned {
            true => ("pin-off", "Unpin"),
            false => ("pin", "Pin"),
        };
        let (mail, read) = match chat.unread {
            true => ("mail-open", "Mark as read"),
            false => ("mail", "Mark as unread"),
        };
        menu.item(line(chat, Do::Pin, pin, pinned))
            .item(line(chat, Do::Read, mail, read))
    };
    menu.item(line(chat, Do::Rename, "pencil", "Rename"))
        .separator()
        .submenu_with_icon(Some(icon("folder-input")), "Move", window, cx, {
            let (this, chat) = (this.clone(), chat.clone());
            move |menu, _, _| {
                if others.is_empty() {
                    return menu.item(PopupMenuItem::new("No other projects yet").disabled(true));
                }
                others.iter().fold(menu, |menu, (folder, label)| {
                    let (folder, moved) = (folder.clone(), chat.clone());
                    menu.item(
                        step("folder", label.clone(), &this, move |this, window, cx| {
                            this.move_chat(&moved, folder.clone(), window, cx);
                        })
                        .disabled(chat.live),
                    )
                })
            }
        })
        .separator()
        .item(line(chat, Do::Fork, "git-fork", "Fork"))
        .submenu_with_icon(Some(icon("ellipsis")), "More", window, cx, {
            let id = chat.run.id.clone();
            move |menu, _, _| {
                let (project, id, run) = (project.clone(), id.clone(), run.clone());
                menu.item(
                    PopupMenuItem::new("Copy chat as Markdown")
                        .icon(icon("copy"))
                        .on_click(move |_, _, cx| {
                            if let Some(text) = chats::text(&project, &id) {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                        }),
                )
                .item(copy(
                    "folder",
                    "Copy folder path",
                    place.display().to_string(),
                ))
                .when_some(branch.clone(), |menu, branch| {
                    menu.item(copy("git-branch", "Copy branch name", branch))
                })
                .separator()
                .item(
                    PopupMenuItem::new("Show the chat's files in Finder")
                        .icon(icon("file-text"))
                        .on_click(move |_, _, cx| cx.reveal_path(&run)),
                )
            }
        })
        .separator()
        .item(match chat.away {
            true => line(chat, Do::Archive, "archive-restore", "Unarchive"),
            false => line(chat, Do::Archive, "archive", "Archive"),
        })
        .item(line(chat, Do::Delete, "trash", "Delete").danger())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_that_works_stays_where_it_is() {
        let chat = |away, live| Chat {
            folder: "/shop".into(),
            run: Summary {
                id: "1".into(),
                active: "1".into(),
                flow_name: "Router".into(),
                request: String::new(),
                started: String::new(),
                ended: None,
                pinned: false,
            },
            title: "Router".into(),
            away,
            unread: false,
            live,
        };
        let all = [
            Do::Pin,
            Do::Read,
            Do::Rename,
            Do::Fork,
            Do::Archive,
            Do::Delete,
        ];
        let can = |chat: Chat| all.clone().map(|what| chat.can(&what));
        assert_eq!(can(chat(false, false)), [true; 6]);
        assert_eq!(
            can(chat(false, true)),
            [true, false, true, false, false, false]
        );
        assert_eq!(
            can(chat(true, false)),
            [false, false, true, true, true, true]
        );
    }

    #[test]
    fn says_what_a_deleted_chat_takes_along() {
        assert_eq!(warning(None), "It goes to the Trash.");
        assert!(!warning(Some(Ok(0))).contains("not in the project"));
        assert!(warning(Some(Ok(1))).contains("work in 1 file that is not in the project"));
        assert!(warning(Some(Err("No git.".into()))).ends_with("No git."));
    }
}
