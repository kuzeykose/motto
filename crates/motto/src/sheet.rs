//! One open diagram: its picture, where each agent's model is picked, and its file.

mod builder;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Editor, EditorState, InputEvent, TextareaState};
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::agents::AgentKind;
use motto_core::flow::{Flow, Step, set_agent};

use crate::diagram::{Trail, diagram};
use crate::models::Models;
use crate::ui;

use builder::Builder;

pub struct Sheet {
    path: Option<PathBuf>,
    parsed: Result<Flow, String>,
    editor: Entity<EditorState>,
    error: Option<String>,
    /// The step whose model is being picked.
    picked: Option<String>,
    models: Entity<Models>,
    /// What is going on in the Build tab.
    builder: Builder,
    _subscriptions: Vec<Subscription>,
}

/// The agent and model of a step, if it has them.
fn agent_of(step: &Step) -> Option<(AgentKind, Option<&str>)> {
    match step {
        Step::Agent(s) => Some((s.agent, s.model.as_deref())),
        Step::Manager(s) => Some((s.agent, s.model.as_deref())),
        _ => None,
    }
}

/// How wide the sheet at the side is, in this much room.
fn side_width(room: f32) -> f32 {
    (room * 0.6).min(320.)
}

/// The sheet at the right of a diagram, for what was picked in it.
fn side(id: &'static str, cx: &gpui::App) -> gpui::Stateful<gpui::Div> {
    v_flex()
        .id(id)
        .flex_shrink_0()
        .w(px(320.))
        .max_w(gpui::relative(0.6))
        .h_full()
        .overflow_y_scroll()
        .border_l_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
}

impl Sheet {
    pub fn new(models: Entity<Models>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("toml")
                .line_number(true)
        });
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(5, 16)
                .placeholder("What should this step do?")
        });
        let _subscriptions = vec![
            cx.subscribe(&editor, |this, editor, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let source = editor.read(cx).value().to_string();
                    this.save(&source, cx);
                }
            }),
            cx.subscribe_in(&prompt, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.prompt_changed(window, cx);
                }
            }),
            cx.observe(&models, |_, _, cx| cx.notify()),
        ];
        Self {
            path: None,
            parsed: Err("There is no diagram here yet.".into()),
            editor,
            error: None,
            picked: None,
            models,
            builder: Builder::new(prompt),
            _subscriptions,
        }
    }

    pub fn flow(&self) -> Result<&Flow, &String> {
        self.parsed.as_ref()
    }

    /// What is wrong with the diagram, or with saving it.
    pub fn problem(&self) -> Option<String> {
        self.error.clone().or(self.parsed.as_ref().err().cloned())
    }

    /// Shows a flow file, or reads it again if it is the one showing.
    pub fn open(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.path.as_deref() != Some(path) {
            self.picked = None;
            self.builder.reset();
            self.select(None, window, cx);
        }
        self.path = Some(path.into());
        self.error = None;
        match std::fs::read_to_string(path) {
            Ok(source) => {
                // Keeps the cursor where it is when nothing changed.
                if self.editor.read(cx).value().as_str() != source {
                    self.editor.update(cx, |editor, cx| {
                        editor.set_value(source.clone(), window, cx)
                    });
                }
                self.parsed = Flow::parse(&source);
            }
            Err(e) => self.parsed = Err(format!("Could not open this diagram: {e}")),
        }
        cx.notify();
    }

    fn save(&mut self, source: &str, cx: &mut Context<Self>) {
        let Some(path) = &self.path else { return };
        self.error = std::fs::write(path, source)
            .err()
            .map(|e| format!("Not saved: {e}"));
        self.parsed = Flow::parse(source);
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.focus(window, cx));
    }

    fn pick(&mut self, step: String, cx: &mut Context<Self>) {
        let agent = self
            .parsed
            .as_ref()
            .ok()
            .and_then(|flow| agent_of(flow.steps.get(&step)?));
        if let Some((agent, _)) = agent {
            self.models.update(cx, |models, cx| models.ask(agent, cx));
        }
        self.picked = Some(step);
        cx.notify();
    }

    fn set_agent(
        &mut self,
        agent: AgentKind,
        model: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(step) = &self.picked else { return };
        let source = self.editor.read(cx).value().to_string();
        match set_agent(&source, step, agent, model) {
            Ok(source) => {
                self.save(&source, cx);
                self.editor
                    .update(cx, |editor, cx| editor.set_value(source, window, cx));
            }
            Err(e) => self.error = Some(format!("The model was not changed: {e}")),
        }
        self.models.update(cx, |models, cx| models.ask(agent, cx));
        cx.notify();
    }

    pub fn source(&self) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .child(Editor::new(&self.editor).h_full().bordered(false))
            .into_any_element()
    }

    /// The picture. Clicking an agent opens its models below.
    pub fn picture(&self, trail: &Trail, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let pick = Rc::new(move |step: &str, _: &mut Window, cx: &mut gpui::App| {
            let step = step.to_owned();
            this.update(cx, |this, cx| this.pick(step, cx));
        });
        let models = self.models.read(cx);
        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_stretch()
            .child(
                div()
                    .id("canvas")
                    .flex_1()
                    .min_w_0()
                    .overflow_scroll()
                    .children(self.parsed.as_ref().ok().map(|flow| {
                        diagram(flow, trail, self.picked.as_deref(), models, pick, cx)
                    })),
            )
            .children(self.picker(cx))
            .into_any_element()
    }

    fn picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let step = self.picked.as_ref()?;
        let kind = self.parsed.as_ref().ok()?.steps.get(step)?;
        let (agent, model) = agent_of(kind)?;
        let list = self.models.read(cx).list(agent).cloned();
        let list = list.as_ref();
        let known = list.and_then(|list| list.as_ref().ok());
        let choice = |id: Option<String>, name: String, about: String, cx: &mut Context<Self>| {
            let on = id.as_deref() == model;
            let key = id.clone().unwrap_or_default();
            Button::new(SharedString::from(format!("model-{key}")))
                .accessibility_label(name.clone())
                .toggled(on)
                .ghost()
                .w_full()
                .h(px(32.))
                .px_2()
                .rounded(px(8.))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_agent(agent, id.as_deref(), window, cx)
                }))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .text_sm()
                        .child(div().size(px(16.)).flex_shrink_0().when(on, |d| {
                            d.child(Icon::empty().path("icons/check.svg").small())
                        }))
                        .child(div().flex_shrink_0().child(name))
                        .child(ui::note(about, cx).min_w_0().truncate()),
                )
        };
        let mut rows = vec![choice(
            None,
            "Default".into(),
            format!("Whatever {} is set to use", agent.label()),
            cx,
        )];
        // A model the agent does not list can still be in the file.
        if let Some(id) = model
            && known.is_none_or(|list| list.iter().all(|m| m.id != id))
        {
            rows.push(choice(
                Some(id.into()),
                id.into(),
                "Written in the file".into(),
                cx,
            ));
        }
        for m in known.into_iter().flatten() {
            let about = if m.name == m.id { "" } else { &m.about };
            rows.push(choice(Some(m.id.clone()), m.name.clone(), about.into(), cx));
        }
        let status = match list {
            None => Some(format!("Asking {} for its models…", agent.label())),
            Some(Err(why)) => Some(why.clone()),
            Some(Ok(_)) => None,
        };
        let manages = matches!(kind, Step::Manager(_));
        Some(
            side("model-side", cx)
                .p_3()
                .gap_2()
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pl_2()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(step.clone()),
                        )
                        .child(
                            ui::icon_button("close-picker", "x", "Close").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.picked = None;
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .children(AgentKind::ALL.map(|kind| {
                            ui::tab(kind.label(), kind == agent)
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // Another agent does not know this one's models.
                                    if kind != agent {
                                        this.set_agent(kind, None, window, cx)
                                    }
                                }))
                        })),
                )
                .when(manages, |d| {
                    d.child(
                        ui::note(
                            "This is the manager's model. The agents it hands work to use their defaults.",
                            cx,
                        )
                        .px_2(),
                    )
                })
                .child(
                    v_flex()
                        .id("models")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(rows)
                        .children(status.map(|text| ui::note(text, cx).px_2().py_1())),
                )
                .into_any_element(),
        )
    }
}
