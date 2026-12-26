//! The tabs in the header. Whatever is opened goes through `visit`, so the tab on screen always
//! says what the screen shows.

use std::path::Path;

use gpui::{
    Action, AnyElement, App, AppContext, ClickEvent, Context, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex};
use motto_core::tabs::{Page, Tab, View};

use super::{Motto, Screen, dot, light};
use crate::flows::At;
use crate::ui;
use crate::{CloseTab, NewTab, NextTab, PreviousTab, ReopenTab};

const WIDTH: f32 = 190.;
/// They shrink to this, and then the row scrolls.
const LEAST: f32 = 132.;
/// Up to this many tabs have room for the name of their project.
const ROOMY: usize = 6;

/// Goes to the tab at this place. The last one is number 9, as in browsers.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = motto, no_json)]
pub(super) struct GoToTab(usize);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-shift-t", ReopenTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new("cmd-}", NextTab, None),
        KeyBinding::new("cmd-{", PreviousTab, None),
    ]);
    let numbers = [
        "cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9",
    ];
    let numbers = numbers.into_iter().enumerate();
    cx.bind_keys(numbers.map(|(at, key)| KeyBinding::new(key, GoToTab(at + 1), None)));
}

/// Whether a click asks for a tab of its own.
pub(super) fn apart(event: &ClickEvent) -> bool {
    event.modifiers().platform
}

/// A tab that is being dragged, and what follows the pointer.
#[derive(Clone)]
struct Dragged {
    key: u64,
    title: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .h(px(30.))
            .max_w(px(WIDTH))
            .px_3()
            .rounded(px(8.))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .text_size(px(13.))
            .text_color(theme.foreground)
            .child(div().min_w_0().truncate().child(self.title.clone()))
    }
}

fn name_of(folder: Option<&Path>) -> String {
    let name = folder.and_then(Path::file_name);
    name.map_or_else(|| "Project".into(), |name| name.to_string_lossy().into())
}

/// What a tab says, and its icon.
fn label(tab: &Tab) -> (String, &'static str) {
    let titled = |other: &str| match tab.title.as_str() {
        "" => other.to_owned(),
        title => title.to_owned(),
    };
    match &tab.page.view {
        View::Home => (name_of(tab.page.folder.as_deref()), "folder"),
        View::New => ("New chat".into(), "square-pen"),
        View::Chat(_) => (titled("Chat"), "message-circle"),
        View::Context => ("Shared context".into(), "book-open"),
        View::Diagrams => ("Diagrams".into(), "workflow"),
        View::Diagram { name, .. } => (titled(name), "workflow"),
        View::Worktrees => ("Worktrees".into(), "git-branch"),
        View::Settings => ("Settings".into(), "settings"),
    }
}

impl Motto {
    /// What the screen shows. `None` while that is not certain, as when a chat is being read.
    fn on_page(&self, cx: &App) -> Option<Page> {
        let view = match self.screen {
            Screen::Flows => match self.current()?.flows.read(cx).at()? {
                At::Home => View::Home,
                At::New => View::New,
                At::Chat(id) => View::Chat(id),
            },
            Screen::Context => View::Context,
            Screen::Diagrams => match self.diagrams.read(cx).at() {
                Some((name, own)) => View::Diagram { name, own },
                None => View::Diagrams,
            },
            Screen::Worktrees => View::Worktrees,
            Screen::Settings => View::Settings,
        };
        Some(Page::new(self.current.clone(), view))
    }

    /// Goes to a page: in the tab that has it, else in the tab on screen, or in one of its own.
    /// Returns whether that worked. If not, everything stays as it was.
    pub(super) fn visit(
        &mut self,
        mut page: Page,
        title: Option<String>,
        apart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.error = None;
        let wanted = page.folder.take().or_else(|| self.current.clone());
        let first = || self.projects.folders().first().cloned();
        if let Some(folder) = wanted.or_else(first)
            && self.current.as_ref() != Some(&folder)
            && !self.open(&folder, window, cx)
        {
            return false;
        }
        // The folder may have been saved under another path.
        page.folder = self.current.clone();
        if let (View::Chat(id), Some(open)) = (&page.view, self.current())
            && !open.project.runs_dir().join(id).is_dir()
        {
            let folder = open.project.folder.clone();
            self.tabs.drop_chat(&folder, id);
            page.view = View::Home;
            self.error = Some("That chat is not there any more.".into());
        }
        self.tabs.visit(page, title, apart);
        self.present(window, cx);
        true
    }

    /// Makes the screen show the page of the tab it is on.
    fn present(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.tabs.active().map(|tab| tab.page.clone()) else {
            self.screen = Screen::Flows;
            return cx.notify();
        };
        if let Some(at) = self.tabs.active().and_then(|tab| self.tabs.place(tab.key)) {
            self.tab_scroll.scroll_to_item(at);
        }
        let flows = self.current().map(|open| open.flows.clone());
        let shown = flows.as_ref().and_then(|flows| flows.read(cx).at());
        let screen = match page.view {
            View::Home | View::New | View::Chat(_) => Screen::Flows,
            View::Context => Screen::Context,
            View::Diagrams | View::Diagram { .. } => Screen::Diagrams,
            View::Worktrees => Screen::Worktrees,
            View::Settings => Screen::Settings,
        };
        let project = self.current().map(|open| open.project.clone());
        // What is there already is left alone, so it stays scrolled to where it was.
        if let Some(flows) = flows {
            flows.update(cx, |flows, cx| match &page.view {
                View::Home if shown != Some(At::Home) => flows.home(window, cx),
                View::New if shown != Some(At::New) => flows.new_chat(window, cx),
                View::Chat(id) if shown != Some(At::Chat(id.clone())) => {
                    flows.open_run(id.clone(), window, cx)
                }
                _ => {}
            });
        }
        let place = match page.view {
            View::Diagram { name, own } => Some((name, own)),
            _ => None,
        };
        if screen == Screen::Diagrams {
            self.diagrams
                .update(cx, |diagrams, cx| diagrams.show(project, place, window, cx));
        }
        self.show(screen, window, cx);
        self.name_tabs(cx);
    }

    /// The screen may have moved on by itself: something was sent, archived or picked.
    pub(super) fn follow_screen(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.on_page(cx) {
            let before = self.tabs.active().map(|tab| &tab.page.view);
            let gone = matches!(before, Some(View::Diagram { name, own })
                if !self.diagrams.read(cx).has(name, *own));
            if self.tabs.follow(page, gone) {
                cx.notify();
            }
        }
        self.name_tabs(cx);
    }

    /// Learns the names of chats and diagrams, which also change while a tab is open.
    fn name_tabs(&mut self, cx: &mut Context<Self>) {
        let on_screen = self.tabs.active().map(|tab| tab.key);
        let named: Vec<_> = self
            .tabs
            .list()
            .iter()
            .filter_map(|tab| {
                let title = match &tab.page.view {
                    View::Chat(id) => {
                        let flows = self.find(tab.page.folder.as_deref()?)?.flows.read(cx);
                        // Only the start of the list is read, so one further down may have been
                        // given its name by whoever opened it.
                        let first = || flows.first_line(id).filter(|_| tab.title.is_empty());
                        flows.name_of(id).or_else(first)?
                    }
                    View::Diagram { .. } if Some(tab.key) == on_screen => {
                        self.diagrams.read(cx).title(cx)?
                    }
                    _ => return None,
                };
                (title != tab.title).then_some((tab.key, title))
            })
            .collect();
        for (key, title) in named {
            self.tabs.name(key, title);
            cx.notify();
        }
    }

    pub(super) fn go_to_tab(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tabs.list().iter().find(|tab| tab.key == key);
        if let Some(page) = tab.map(|tab| tab.page.clone()) {
            self.visit(page, None, false, window, cx);
        }
    }

    /// Shows the first tab that can be shown, from the one that is on now. Without any, the
    /// project's main page gets one.
    pub(super) fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.tabs.active().and_then(|tab| self.tabs.place(tab.key));
        let mut pages: Vec<_> = self.tabs.list().iter().map(|t| t.page.clone()).collect();
        pages.rotate_left(at.unwrap_or(0));
        for page in pages {
            if self.visit(page, None, false, window, cx) {
                return;
            }
        }
        let folder = self.current.clone();
        match folder.or_else(|| self.projects.folders().first().cloned()) {
            Some(folder) => {
                self.visit(Page::new(Some(folder), View::Home), None, true, window, cx);
            }
            None => self.present(window, cx),
        }
    }

    fn close_tab(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tabs(&[key], window, cx);
    }

    /// The chats go on, they only lose their tabs.
    fn close_tabs(&mut self, keys: &[u64], window: &mut Window, cx: &mut Context<Self>) {
        let before = self.tabs.active().map(|tab| tab.key);
        for key in keys {
            self.tabs.close(*key);
        }
        if self.tabs.active().map(|tab| tab.key) != before {
            self.settle(window, cx);
        }
        cx.notify();
    }

    /// The main page alone has nothing behind it that closing could show.
    fn may_close(&self) -> bool {
        let list = self.tabs.list();
        list.len() > 1 || list.iter().any(|tab| tab.page.view != View::Home)
    }

    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(folder) = self.current.clone() {
            self.visit(Page::new(Some(folder), View::New), None, true, window, cx);
        }
    }

    pub(super) fn tab_actions(&self, root: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        root.on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                let tab = this.tabs.active().map(|tab| tab.key);
                if let Some(key) = tab.filter(|_| this.may_close()) {
                    this.close_tab(key, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ReopenTab, window, cx| {
                if this.tabs.reopen().is_some() {
                    this.settle(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.step_tab(-1, window, cx)),
            )
            .on_action(cx.listener(|this, to: &GoToTab, window, cx| {
                let list = this.tabs.list();
                let tab = match to.0 {
                    9 => list.last(),
                    n => list.get(n - 1),
                };
                if let Some(key) = tab.map(|tab| tab.key) {
                    this.go_to_tab(key, window, cx);
                }
            }))
    }

    fn step_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.tabs.next(by) {
            self.go_to_tab(key, window, cx);
        }
    }

    /// All tabs, and a button for another one.
    pub(super) fn tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on_screen = self.tabs.active().map(|tab| tab.key);
        let mut folders = self.tabs.list().iter().map(|tab| &tab.page.folder);
        let first = folders.next();
        // Which project a tab belongs to only matters when there are several. It is always in the
        // tooltip.
        let mixed = self.tabs.list().len() <= ROOMY && folders.any(|folder| Some(folder) != first);
        let tabs: Vec<_> = self
            .tabs
            .list()
            .iter()
            .map(|tab| self.tab(tab, Some(tab.key) == on_screen, mixed, cx))
            .collect();
        h_flex()
            .min_w_0()
            .gap_1()
            .child(
                h_flex()
                    .id("tabs")
                    .role(Role::TabList)
                    .aria_label("Tabs")
                    .min_w_0()
                    .gap_1()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs),
            )
            .when(self.current.is_some(), |d| {
                d.child(
                    ui::icon_button("new-tab", "plus", "New tab (⌘T)")
                        .small()
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
                )
            })
    }

    fn tab(&self, tab: &Tab, on: bool, mixed: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (accent, hover) = (theme.sidebar_accent, theme.accent);
        let (muted, plain) = (theme.muted_foreground, theme.foreground);
        let key = tab.key;
        let (title, icon) = label(tab);
        let title = SharedString::from(title);
        // The main page has the project's name already, and the last three have no project.
        let project = match tab.page.view {
            View::Home | View::Diagrams | View::Worktrees | View::Settings => None,
            View::Diagram { own: false, .. } => None,
            _ => Some(name_of(tab.page.folder.as_deref())),
        };
        let about = match &project {
            Some(project) => format!("{title} · {project}"),
            None => title.to_string(),
        };
        let group = SharedString::from(format!("tab-{key}"));
        let dragged = Dragged {
            key,
            title: title.clone(),
        };
        let this = cx.weak_entity();
        h_flex()
            .id(group.clone())
            .group(group.clone())
            .role(Role::Tab)
            .aria_label(about.clone())
            .aria_selected(on)
            .flex_shrink(1.)
            .w(px(WIDTH))
            .min_w(px(LEAST))
            .h(px(30.))
            .pl(px(10.))
            .pr(px(4.))
            .gap(px(7.))
            .rounded(px(8.))
            .text_size(px(13.))
            .text_color(if on { plain } else { muted })
            .when(on, |d| d.bg(accent))
            .hover(|d| d.bg(hover))
            .tooltip(move |window, cx| Tooltip::new(about.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_tab(key, window, cx)))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_middle_click() && this.may_close() {
                    this.close_tab(key, window, cx);
                }
            }))
            .on_drag(dragged, |dragged, _, _, cx| {
                let dragged = dragged.clone();
                cx.new(|_| dragged)
            })
            .drag_over::<Dragged>(move |style, _, _, _| style.bg(hover))
            .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                this.tabs.move_to(dragged.key, key);
                cx.notify();
            }))
            .child(self.tab_sign(tab, icon, cx))
            .child(div().min_w_0().truncate().child(title))
            .child(div().flex_1())
            .children(project.filter(|_| mixed).map(|project| {
                // Gives way to the title when there is little room.
                div()
                    .max_w(px(60.))
                    .min_w_0()
                    .flex_shrink(1000.)
                    .truncate()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child(project)
            }))
            .child(
                div()
                    .size(px(20.))
                    .flex_shrink_0()
                    .when(self.may_close(), |d| {
                        let close = ui::icon_button(format!("close-{key}"), "x", "Close tab (⌘W)")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // The tab under the button would be opened again.
                                cx.stop_propagation();
                                this.close_tab(key, window, cx);
                            }));
                        d.child(if on {
                            close
                        } else {
                            ui::hidden_until(close, group)
                        })
                    }),
            )
            .context_menu(move |menu, _, cx| tab_menu(menu, &this, key, cx))
            .into_any_element()
    }

    /// The icon of a tab. A chat that works or wants to be read has its light there instead.
    fn tab_sign(&self, tab: &Tab, icon: &str, cx: &App) -> AnyElement {
        let sign = div().w(px(15.)).flex_shrink_0().flex().justify_center();
        let chat = match (&tab.page.view, tab.page.folder.as_deref()) {
            (View::Chat(id), Some(folder)) => self.find(folder).map(|open| (id, open)),
            _ => None,
        };
        let lit = chat.and_then(|(id, open)| {
            let flows = open.flows.read(cx);
            let name = format!("tab-{id}");
            if let Some(state) = flows.live_state(id) {
                return Some(dot(&name, state, cx).into_any_element());
            }
            let why = flows.unread(id)?;
            Some(light(&name, why.color(cx), why.label()).into_any_element())
        });
        sign.child(lit.unwrap_or_else(|| {
            Icon::empty()
                .path(format!("icons/{icon}.svg"))
                .small()
                .into_any_element()
        }))
        .into_any_element()
    }
}

fn tab_menu(
    menu: PopupMenu,
    this: &WeakEntity<Motto>,
    key: u64,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(motto) = this.upgrade() else {
        return menu;
    };
    let motto = motto.read(cx);
    let keys: Vec<_> = motto.tabs.list().iter().map(|tab| tab.key).collect();
    let after = motto.tabs.place(key).map_or(keys.len(), |at| at + 1);
    let right = keys[after..].to_vec();
    let others: Vec<_> = keys.into_iter().filter(|other| *other != key).collect();
    let line = |label: &'static str, keys: Vec<u64>, off: bool| {
        let this = this.clone();
        PopupMenuItem::new(label)
            .disabled(off)
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.close_tabs(&keys, window, cx);
                    this.go_to_tab(key, window, cx);
                });
            })
    };
    let (no_others, no_right) = (others.is_empty(), right.is_empty());
    let close = {
        let this = this.clone();
        PopupMenuItem::new("Close tab")
            .disabled(!motto.may_close())
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.close_tab(key, window, cx));
            })
    };
    let reopen = {
        let this = this.clone();
        PopupMenuItem::new("Reopen closed tab")
            .disabled(!motto.tabs.can_reopen())
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.tabs.reopen().is_some() {
                        this.settle(window, cx);
                    }
                });
            })
    };
    menu.min_w(px(200.))
        .item(close)
        .item(line("Close other tabs", others, no_others))
        .item(line("Close tabs to the right", right, no_right))
        .separator()
        .item(reopen)
}
