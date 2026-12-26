//! The diagrams screen: every diagram as a card, and one of them opened up.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::flow::Flow;
use motto_core::library::Library;
use motto_core::project::Project;

use crate::diagram::{Trail, thumbnail};
use crate::models::Models;
use crate::sheet::Sheet;
use crate::ui;

const NEW_FLOW: &str = r#"name = "New diagram"
start = "first"

[steps.first]
type = "agent"
agent = "claude"       # claude, chatgpt or grok
access = "read"        # read, edit or auto
prompt = "{{input}}"
next = "check"

[steps.check]
type = "choice"
when = [
  { if = 'first.output contains "error"', next = "first" },
]
default = "end"
"#;

const CARD: f32 = 250.;

/// The person wants to run this diagram in the current project.
pub struct Use(pub String);

/// The person wants this diagram in a tab of its own.
pub struct Apart {
    pub name: String,
    pub own: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Place {
    name: String,
    /// Whether only the current project has it.
    own: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Diagram,
    Build,
    Edit,
}

pub struct Diagrams {
    library: Library,
    project: Option<Project>,
    /// The cards, read when the screen shows.
    shared: Vec<(String, Result<Flow, String>)>,
    own: Vec<(String, Result<Flow, String>)>,
    opened: Option<Place>,
    view: View,
    /// How each one was looked at last, for when a tab goes back to it.
    views: HashMap<PathBuf, View>,
    sheet: Entity<Sheet>,
    error: Option<String>,
    _subscription: Subscription,
}

impl EventEmitter<Use> for Diagrams {}
impl EventEmitter<Apart> for Diagrams {}

fn read(path: PathBuf) -> Result<Flow, String> {
    let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    Flow::parse(&source)
}

impl Diagrams {
    pub fn new(models: Entity<Models>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sheet = cx.new(|cx| Sheet::new(models, window, cx));
        let library = Library::standard();
        let error = library
            .prepare()
            .err()
            .map(|e| format!("Could not make the library: {e}"));
        Self {
            library,
            project: None,
            shared: vec![],
            own: vec![],
            opened: None,
            view: View::Diagram,
            views: HashMap::new(),
            _subscription: cx.observe(&sheet, |_, _, cx| cx.notify()),
            sheet,
            error,
        }
    }

    /// Shows one diagram or all cards, for the project that is open now.
    pub fn show(
        &mut self,
        project: Option<Project>,
        place: Option<(String, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project = project;
        self.opened = None;
        self.error = None;
        self.reload(cx);
        if let Some((name, own)) = place.filter(|(name, own)| self.has(name, *own)) {
            let place = Place { name, own };
            let view = self.views.get(&self.path(&place)).copied();
            self.open(place, window, cx);
            if let Some(view) = view.filter(|view| *view != View::Diagram) {
                self.look(view, window, cx);
            }
        }
    }

    /// The diagram that is open, and whether only the project has it.
    pub fn at(&self) -> Option<(String, bool)> {
        let place = self.opened.as_ref()?;
        Some((place.name.clone(), place.own))
    }

    pub fn has(&self, name: &str, own: bool) -> bool {
        let list = if own { &self.own } else { &self.shared };
        list.iter().any(|(there, _)| there == name)
    }

    /// What the open diagram calls itself.
    pub fn title(&self, cx: &App) -> Option<String> {
        let place = self.opened.as_ref()?;
        let flow = self.sheet.read(cx).flow();
        Some(flow.map_or_else(|_| place.name.clone(), |flow| flow.name.clone()))
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.shared = self
            .library
            .names()
            .into_iter()
            .map(|name| (name.clone(), read(self.library.path(&name))))
            .collect();
        self.own = self.project.as_ref().map_or(vec![], |project| {
            project
                .own_flow_names()
                .into_iter()
                .map(|name| (name.clone(), read(project.own_flow_path(&name))))
                .collect()
        });
        cx.notify();
    }

    fn path(&self, place: &Place) -> PathBuf {
        match &self.project {
            Some(project) if place.own => project.own_flow_path(&place.name),
            _ => self.library.path(&place.name),
        }
    }

    fn open(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path(&place);
        self.sheet
            .update(cx, |sheet, cx| sheet.open(&path, window, cx));
        self.opened = Some(place);
        self.view = View::Diagram;
        self.error = None;
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.opened = None;
        self.error = None;
        self.reload(cx);
    }

    /// Opens the diagram that `result` names, or says what went wrong.
    fn went(&mut self, result: io::Result<Place>, window: &mut Window, cx: &mut Context<Self>) {
        match result {
            Ok(place) => {
                self.reload(cx);
                self.open(place, window, cx);
            }
            Err(e) => {
                self.error = Some(format!("That did not work: {e}"));
                cx.notify();
            }
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let added = self.library.add("new-diagram", NEW_FLOW);
        let ok = added.is_ok();
        self.went(added.map(|name| Place { name, own: false }), window, cx);
        if ok {
            self.look(View::Build, window, cx);
        }
    }

    fn look(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.view = view;
        if let Some(place) = &self.opened {
            self.views.insert(self.path(place), view);
        }
        self.sheet.update(cx, |sheet, cx| match view {
            View::Diagram => {}
            View::Build => sheet.arrange(window, cx),
            View::Edit => sheet.focus(window, cx),
        });
        cx.notify();
    }

    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.opened.clone() else {
            return;
        };
        let copy = std::fs::read_to_string(self.path(&place))
            .and_then(|source| self.library.add(&place.name, &source))
            .map(|name| Place { name, own: false });
        self.went(copy, window, cx);
    }

    /// Moves a project's diagram to the library, or copies a library one to the project.
    fn hand_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(place), Some(project)) = (self.opened.clone(), &self.project) else {
            return;
        };
        let done = if place.own {
            project
                .move_to_library(&place.name)
                .map(|name| Place { name, own: false })
        } else {
            project
                .copy_from_library(&place.name)
                .map(|()| Place { own: true, ..place })
        };
        self.went(done, window, cx);
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(place) = &self.opened else { return };
        match self.library.remove(&self.path(place)) {
            Ok(()) => self.close(cx),
            Err(e) => {
                self.error = Some(format!("Could not remove it: {e}"));
                cx.notify();
            }
        }
    }

    /// Whether the current project has its own diagram with this name.
    fn covered(&self, name: &str) -> bool {
        self.own.iter().any(|(own, _)| own == name)
    }

    fn cards(&self, own: bool, cx: &mut Context<Self>) -> AnyElement {
        let list = if own { &self.own } else { &self.shared };
        h_flex()
            .flex_wrap()
            .items_start()
            .gap_4()
            .children(
                list.iter()
                    .map(|(name, flow)| self.card(name, flow, own, cx)),
            )
            .into_any_element()
    }

    fn card(
        &self,
        name: &str,
        flow: &Result<Flow, String>,
        own: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (title, about) = match flow {
            // Without a description, the file tells two diagrams of the same name apart.
            Ok(flow) if flow.description.is_empty() => (flow.name.clone(), format!("{name}.toml")),
            Ok(flow) => (flow.name.clone(), flow.description.clone()),
            Err(_) => (name.to_owned(), "This file has an error.".into()),
        };
        let place = Place {
            name: name.into(),
            own,
        };
        Button::new(SharedString::from(format!("card-{own}-{name}")))
            .accessibility_label(title.clone())
            .ghost()
            .w(px(CARD))
            .h(px(226.))
            .p_0()
            .rounded(px(12.))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.modifiers().platform {
                    let Place { name, own } = place.clone();
                    cx.emit(Apart { name, own });
                } else {
                    this.open(place.clone(), window, cx);
                }
            }))
            .child(
                v_flex()
                    .size_full()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(
                        div()
                            .w_full()
                            .h(px(140.))
                            .bg(theme.popover)
                            .border_b_1()
                            .border_color(theme.border)
                            .children(flow.as_ref().ok().map(|flow| thumbnail(flow, cx))),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .px_3()
                            .py_2()
                            .gap(px(2.))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                ui::note(about, cx)
                                    .h(px(36.))
                                    .overflow_hidden()
                                    .whitespace_normal(),
                            ),
                    ),
            )
    }

    fn all(&self, cx: &mut Context<Self>) -> AnyElement {
        let heading = |text: String| {
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let project = self.project.as_ref().map(Project::name);
        v_flex()
            .id("diagrams")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .px_6()
                    .py_4()
                    .gap_4()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                v_flex()
                                    .child(heading("Library".into()))
                                    .child(ui::note("Every project can use these.", cx)),
                            )
                            .child(
                                Button::new("new-diagram")
                                    .icon(Icon::empty().path("icons/plus.svg"))
                                    .label("New diagram")
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add(window, cx)
                                    })),
                            ),
                    )
                    .child(self.cards(false, cx))
                    .when_some(project.filter(|_| !self.own.is_empty()), |d, name| {
                        d.child(
                            v_flex()
                                .pt_4()
                                .child(heading(format!("Only in {name}")))
                                .child(ui::note(
                                    "Kept in the project folder. Open one to move it to the library.",
                                    cx,
                                )),
                        )
                        .child(self.cards(true, cx))
                    }),
            )
            .into_any_element()
    }

    fn one(&self, place: &Place, cx: &mut Context<Self>) -> AnyElement {
        let sheet = self.sheet.read(cx);
        let title = sheet
            .flow()
            .map_or_else(|_| place.name.clone(), |flow| flow.name.clone());
        let works = sheet.flow().is_ok();
        let problem = sheet.problem();
        let covered = !place.own && self.covered(&place.name);
        let where_ = match &self.project {
            Some(project) if place.own => format!("Only in {}", project.name()),
            Some(project) if covered => format!(
                "In the library, but {} uses its own copy of it",
                project.name()
            ),
            _ => "In the library. A change here reaches every project.".into(),
        };
        let hand_over = self.project.as_ref().filter(|_| !covered).map(|project| {
            if place.own {
                (
                    "Move to library".to_owned(),
                    "Every project can then use it",
                )
            } else {
                (
                    format!("Copy to {}", project.name()),
                    "Makes a copy that only this project uses and changes",
                )
            }
        });
        let name = place.name.clone();
        let body = match self.view {
            View::Edit => sheet.source(),
            View::Build => self.sheet.update(cx, |sheet, cx| sheet.build(cx)),
            View::Diagram => self
                .sheet
                .update(cx, |sheet, cx| sheet.picture(&Trail::default(), cx)),
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .child(
                        ui::icon_button("all-diagrams", "arrow-left", "All diagrams")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(ui::note(where_, cx).truncate()),
                    )
                    .children(
                        [
                            ("Diagram", View::Diagram),
                            ("Build", View::Build),
                            ("Edit", View::Edit),
                        ]
                        .map(|(label, view)| {
                            ui::tab(label, self.view == view).small().on_click(
                                cx.listener(move |this, _, window, cx| this.look(view, window, cx)),
                            )
                        }),
                    )
                    .child(div().w(px(8.)))
                    .children(hand_over.map(|(label, about)| {
                        Button::new("hand-over")
                            .label(label)
                            .tooltip(about)
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| this.hand_over(window, cx)))
                    }))
                    .child(
                        ui::icon_button("duplicate", "copy", "Duplicate in the library")
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.duplicate(window, cx)),
                            ),
                    )
                    .child(
                        ui::icon_button(
                            "remove-diagram",
                            "trash",
                            "Remove. The file is kept in the library's removed folder.",
                        )
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                    )
                    .when(works && self.project.is_some(), |d| {
                        d.child(
                            Button::new("use")
                                .label("Use")
                                .tooltip("Start a new run with this diagram")
                                .small()
                                .primary()
                                .on_click(
                                    cx.listener(move |_, _, _, cx| cx.emit(Use(name.clone()))),
                                ),
                        )
                    }),
            )
            .children(problem.map(|problem| ui::problem(problem, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(body),
            )
            .into_any_element()
    }
}

impl Render for Diagrams {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.opened.clone() {
            Some(place) => self.one(&place, cx),
            None => self.all(cx),
        };
        v_flex()
            .size_full()
            .children(self.error.clone().map(|error| ui::problem(error, cx)))
            .child(div().flex_1().min_h_0().child(body))
    }
}
