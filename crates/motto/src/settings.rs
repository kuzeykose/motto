//! The settings page: the agents and their models, what is left of each plan, the colors,
//! and where Motto keeps its files. Everything the sidebar's small menus show is here too.

use std::path::PathBuf;

use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};
use motto_core::agents::{AgentKind, data_dir};

use crate::models::Models;
use crate::ui;
use crate::usage::Usage;

const WIDTH: f32 = 760.;

pub struct Settings {
    models: Entity<Models>,
    usage: Entity<Usage>,
    /// Where each agent's program is, or `None` when it is not installed.
    found: Vec<(AgentKind, Option<PathBuf>)>,
    _subscriptions: [Subscription; 2],
}

impl Settings {
    pub fn new(models: Entity<Models>, usage: Entity<Usage>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscriptions: [
                cx.observe(&models, |_, _, cx| cx.notify()),
                cx.observe(&usage, |_, _, cx| cx.notify()),
            ],
            models,
            usage,
            found: vec![],
        }
    }

    /// Looks again at everything, each time the page shows.
    pub fn show(&mut self, cx: &mut Context<Self>) {
        // Looking along every folder of PATH can stall on a slow mount.
        // Each agent on its own, so a stall holds up only that one.
        for agent in AgentKind::ALL {
            let task = cx.background_spawn(async move { agent.find() });
            cx.spawn(async move |this, cx| {
                let path = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.found.retain(|(other, _)| *other != agent);
                    this.found.push((agent, path));
                    cx.notify();
                });
            })
            .detach();
        }
        for agent in AgentKind::ALL {
            self.models.update(cx, |models, cx| models.again(agent, cx));
        }
        self.usage.update(cx, |usage, cx| usage.refresh(cx));
        cx.notify();
    }

    fn section(title: &'static str, about: &'static str, cx: &gpui::App) -> gpui::Div {
        v_flex().gap_3().child(
            v_flex()
                .gap_0p5()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(ui::note(about, cx)),
        )
    }

    fn boxed(cx: &gpui::App) -> gpui::Div {
        v_flex()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(8.))
    }

    /// `found` is `None` until the program has been looked for.
    fn agent(
        &self,
        agent: AgentKind,
        found: Option<&Option<PathBuf>>,
        cx: &gpui::App,
    ) -> AnyElement {
        let list = self.models.read(cx).list(agent);
        let muted = cx.theme().muted_foreground;
        let (state, color) = match found {
            None => ("Looking…", muted),
            Some(Some(_)) => ("Installed", cx.theme().success),
            Some(None) => ("Not installed", cx.theme().danger),
        };
        let place = match found {
            None => "Looking in the usual places.".to_owned(),
            Some(Some(path)) => path.display().to_string(),
            Some(None) => "Nothing found in the usual places.".to_owned(),
        };
        Self::boxed(cx)
            .child(
                h_flex()
                    .justify_between()
                    .child(ui::agent_name(agent))
                    .child(ui::note(state, cx).text_color(color)),
            )
            .child(ui::note(format!("Good for {}", agent.strengths()), cx))
            .child(ui::note(place, cx))
            .child(div().pt_1().text_sm().child("Models"))
            .children(
                self.models
                    .read(cx)
                    .out_of_date(agent)
                    .filter(|_| found != Some(&None))
                    .map(|why| {
                        ui::note(
                            format!("Could not update this list, so it may be out of date. {why}"),
                            cx,
                        )
                        .text_color(cx.theme().warning)
                    }),
            )
            .children(match list {
                // A list from before it was removed is no longer true.
                _ if found == Some(&None) => {
                    vec![ui::note("Not installed, so it offers no models.", cx).into_any_element()]
                }
                None => vec![ui::note("Checking…", cx).into_any_element()],
                Some(Err(why)) => vec![ui::note(why.clone(), cx).into_any_element()],
                Some(Ok(models)) => models
                    .iter()
                    .map(|model| {
                        let detail = if model.about.is_empty() {
                            model.id.clone()
                        } else {
                            format!("{} · {}", model.id, model.about)
                        };
                        h_flex()
                            .gap_2()
                            .items_baseline()
                            .text_sm()
                            .child(div().flex_shrink_0().child(model.name.clone()))
                            .child(
                                // Wraps, so a long description can be read in full.
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(detail),
                            )
                            .into_any_element()
                    })
                    .collect(),
            })
            .into_any_element()
    }

    fn themes(cx: &gpui::App) -> AnyElement {
        let dark = cx.theme().mode.is_dark();
        let card = |name: &'static str, about: &'static str, on: bool| {
            Self::boxed(cx)
                .flex_1()
                .when(on, |d| d.border_color(cx.theme().primary))
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .when(on, |d| d.child(ui::note("In use", cx))),
                )
                .child(ui::note(about, cx))
        };
        h_flex()
            .gap_3()
            .child(card("Paper", "For a light Mac", !dark))
            .child(card("Graphite", "For a dark Mac", dark))
            .into_any_element()
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agents: Vec<_> = AgentKind::ALL
            .into_iter()
            .map(|agent| {
                let found = self.found.iter().find(|(other, _)| *other == agent);
                self.agent(agent, found.map(|(_, path)| path), cx)
            })
            .collect();
        let data = data_dir().display().to_string();
        div().id("settings").size_full().overflow_y_scroll().child(
            v_flex()
                .w_full()
                .max_w(px(WIDTH))
                .mx_auto()
                .px_6()
                .py_6()
                .gap_6()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Settings"),
                )
                .child(
                    Self::section(
                        "Agents and models",
                        "The programs Motto runs, and the models each one offers.",
                        cx,
                    )
                    .children(agents),
                )
                .child(
                    Self::section(
                        "Usage left",
                        "What is left of each plan. Checked when you open this page.",
                        cx,
                    )
                    .children(self.usage.read(cx).cards(cx))
                    .child(
                        h_flex().child(
                            Button::new("check-usage")
                                .label("Check again")
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.usage.update(cx, |usage, cx| usage.refresh(cx))
                                })),
                        ),
                    ),
                )
                .child(
                    Self::section(
                        "Appearance",
                        "Motto follows the light or dark mode of your Mac.",
                        cx,
                    )
                    .child(Self::themes(cx)),
                )
                .child(
                    Self::section(
                        "Files",
                        "Where Motto keeps what belongs to no project. Each project keeps its own in .motto.",
                        cx,
                    )
                    .child(Self::boxed(cx).child(ui::note(data, cx))),
                ),
        )
    }
}
