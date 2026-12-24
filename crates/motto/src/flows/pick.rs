//! Picking who answers: the diagram, or one model with no diagram in between.

use gpui::{
    Anchor, AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::agents::AgentKind;
use motto_core::direct::Direct;
use motto_core::flow::Flow;

use super::Flows;
use super::mention::Choice;
use crate::ui;

/// One line of the list.
struct Line {
    pick: Option<Direct>,
    name: String,
    about: String,
}

impl Flows {
    /// The diagram that gets messages when nobody picked one.
    pub(super) fn auto(&self) -> Option<&str> {
        let router = self.choices.iter().find(|c| c.name == "router");
        router.or(self.choices.first()).map(|c| c.name.as_str())
    }

    /// The diagram that was called with `@`.
    pub(super) fn called(&self) -> Option<&Choice> {
        if self.direct.is_some() || self.auto() == Some(&self.selected) {
            return None;
        }
        self.choices.iter().find(|c| c.name == self.selected)
    }

    /// What a new chat starts with. `None` keeps what is picked, for a message that was begun
    /// on the project's page or in an empty chat and moves between the two.
    pub(super) fn for_new_chat(&self, cx: &Context<Self>) -> Option<String> {
        let begun =
            (self.is_home() || self.is_blank()) && !self.input.read(cx).value().trim().is_empty();
        self.auto().filter(|_| !begun).map(str::to_owned)
    }

    /// What the next message goes to: a diagram's name, or the id of one model.
    pub(super) fn target(&self) -> String {
        match &self.direct {
            Some(direct) => direct.id(),
            None => self.selected.clone(),
        }
    }

    /// The same, as the person knows it.
    pub(super) fn target_name(&self, cx: &Context<Self>) -> String {
        match &self.direct {
            Some(direct) => self.model_name(direct, cx),
            None => self.selected.clone(),
        }
    }

    /// `None` when the picked diagram has a mistake.
    pub(super) fn target_flow(&self, cx: &Context<Self>) -> Option<Flow> {
        match &self.direct {
            Some(direct) => Some(direct.flow(&self.model_name(direct, cx))),
            None => self.sheet.read(cx).flow().ok().cloned(),
        }
    }

    fn model_name(&self, direct: &Direct, cx: &Context<Self>) -> String {
        let agent = direct.agent.label();
        match &direct.model {
            Some(id) => {
                let model = self.models.read(cx).name(direct.agent, id);
                format!("{agent} · {model}")
            }
            None => agent.to_owned(),
        }
    }

    /// Shows what an earlier message went to, or what was picked.
    pub(super) fn aim(&mut self, target: String, window: &mut Window, cx: &mut Context<Self>) {
        self.direct = Direct::parse(&target);
        match &self.direct {
            Some(direct) => {
                let agent = direct.agent;
                self.models.update(cx, |models, cx| models.ask(agent, cx));
                self.drop_mention(window, cx);
                self.save_error = None;
                cx.notify();
            }
            None => self.select(target, window, cx),
        }
    }

    fn set_picking(&mut self, open: bool, cx: &mut Context<Self>) {
        self.picking = open;
        if open {
            if let Some(direct) = &self.direct {
                self.picking_from = direct.agent;
            }
            self.models.update(cx, |models, cx| {
                for agent in AgentKind::ALL {
                    models.ask(agent, cx);
                }
            });
        }
        cx.notify();
    }

    fn pick(&mut self, pick: Option<Direct>, window: &mut Window, cx: &mut Context<Self>) {
        self.picking = false;
        let target = match pick {
            Some(direct) => direct.id(),
            None => self.auto().unwrap_or(&self.selected).to_owned(),
        };
        self.drop_mention(window, cx);
        self.aim(target, window, cx);
        self.focus(window, cx);
    }

    fn pick_line(&self, line: Line, cx: &mut Context<Self>) -> AnyElement {
        let on = line.pick == self.direct && self.called().is_none();
        let key = line.pick.as_ref().map_or("auto".into(), Direct::id);
        Button::new(SharedString::from(format!("pick-{key}")))
            .accessibility_label(line.name.clone())
            .toggled(on)
            .ghost()
            .w_full()
            .h(px(30.))
            .px_2()
            .rounded(px(8.))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick(line.pick.clone(), window, cx);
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
                    .child(div().flex_shrink_0().child(line.name))
                    .child(ui::note(line.about, cx).min_w_0().truncate()),
            )
            .into_any_element()
    }

    fn agent_lines(&self, agent: AgentKind, cx: &mut Context<Self>) -> AnyElement {
        let list = self.models.read(cx).list(agent).cloned();
        let mut lines = vec![Line {
            pick: Some(Direct { agent, model: None }),
            name: "Default".into(),
            about: format!("Whatever {} is set to use", agent.label()),
        }];
        let known = list.as_ref().and_then(|list| list.as_ref().ok());
        // An earlier chat may have used a model that is not listed any more.
        if let Some(direct) = self.direct.as_ref().filter(|direct| direct.agent == agent)
            && let Some(id) = &direct.model
            && known.is_none_or(|known| known.iter().all(|m| m.id != *id))
        {
            lines.push(Line {
                pick: Some(direct.clone()),
                name: id.clone(),
                about: String::new(),
            });
        }
        for model in known.into_iter().flatten() {
            lines.push(Line {
                pick: Some(Direct {
                    agent,
                    model: Some(model.id.clone()),
                }),
                name: model.name.clone(),
                about: match model.name == model.id {
                    true => String::new(),
                    false => model.about.clone(),
                },
            });
        }
        let status = match &list {
            None => Some(format!("Asking {} for its models…", agent.label())),
            Some(Err(why)) => Some(why.clone()),
            Some(Ok(_)) => None,
        };
        let lines: Vec<_> = lines
            .into_iter()
            .map(|line| self.pick_line(line, cx))
            .collect();
        v_flex()
            .id("pick-models")
            // The same for every agent, so the buttons above it stay where they are.
            .h(px(300.))
            .overflow_y_scroll()
            .children(lines)
            .children(status.map(|text| ui::note(text, cx).px_2().py_1()))
            .into_any_element()
    }

    fn pick_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let auto = Line {
            pick: None,
            name: "Auto".into(),
            about: "Motto decides. Type @ for a diagram.".into(),
        };
        let auto = self.pick_line(auto, cx);
        let from = self.picking_from;
        let agents = AgentKind::ALL.map(|agent| {
            ui::tab(agent.label(), agent == from)
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.picking_from = agent;
                    cx.notify();
                }))
        });
        let models = self.agent_lines(from, cx);
        v_flex()
            .w(px(380.))
            .gap_1()
            .child(
                div()
                    .px_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Who answers"),
            )
            .child(auto)
            .child(
                div()
                    .px_2()
                    .pt_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Or one model, without a diagram"),
            )
            .child(h_flex().px_1().gap_1().children(agents))
            .child(models)
            .into_any_element()
    }

    /// Under the message box: who gets the next message.
    pub(super) fn pick_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = match &self.direct {
            Some(direct) => self.model_name(direct, cx),
            None => match self.called() {
                Some(choice) => choice.title.clone(),
                None => "Auto".into(),
            },
        };
        let icon = match self.called() {
            Some(_) => "icons/workflow.svg",
            None => "icons/sparkles.svg",
        };
        let color = self.direct.as_ref().map(|d| ui::agent_color(d.agent));
        let muted = cx.theme().muted_foreground;
        let this = cx.entity();
        Popover::new("pick")
            // Towards the side that has room.
            .anchor(match self.is_home() {
                true => Anchor::TopLeft,
                false => Anchor::BottomLeft,
            })
            .open(self.picking)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| this.set_picking(*open, cx)))
            .trigger(
                Button::new("pick-button")
                    .accessibility_label(format!("Who answers: {label}"))
                    .xsmall()
                    .ghost()
                    // The popover opens on mouse down, which VoiceOver never sends.
                    .on_click(cx.listener(|this, event, _, cx| {
                        if !matches!(event, ClickEvent::Mouse(_)) {
                            this.set_picking(true, cx);
                        }
                    }))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(match color {
                                Some(color) => div()
                                    .size(px(8.))
                                    .mx(px(2.))
                                    .rounded_full()
                                    .bg(color)
                                    .into_any_element(),
                                None => Icon::empty().path(icon).xsmall().into_any_element(),
                            })
                            .child(label)
                            .child(
                                Icon::empty()
                                    .path("icons/chevron-down.svg")
                                    .xsmall()
                                    .text_color(muted),
                            ),
                    ),
            )
            .content(move |_, _, cx| this.update(cx, |this, cx| this.pick_list(cx)))
            .into_any_element()
    }
}
