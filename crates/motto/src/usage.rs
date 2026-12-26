//! The row in the sidebar that shows what is left of each plan.

use gpui::{
    Anchor, AppContext, ClickEvent, Context, FontWeight, IntoElement, ParentElement, Render,
    Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::popover::Popover;
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme, h_flex, v_flex};
use motto_core::agents::AgentKind;
use motto_core::usage::{self, Level, Limit};

use crate::ui;

#[derive(Clone)]
struct Row {
    agent: AgentKind,
    asking: bool,
    /// The last answer. It stays up while a newer one is on its way.
    answer: Option<Result<Vec<Limit>, String>>,
}

pub struct Usage {
    open: bool,
    rows: [Row; 3],
}

impl Usage {
    pub fn new() -> Self {
        Self {
            open: false,
            rows: AgentKind::ALL.map(|agent| Row {
                agent,
                asking: false,
                answer: None,
            }),
        }
    }

    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.refresh(cx);
        }
        cx.notify();
    }

    /// Asks every agent again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        for i in 0..self.rows.len() {
            self.ask(i, cx);
        }
        cx.notify();
    }

    /// One card for each agent, to show on a page of their own.
    pub fn cards(&self, cx: &gpui::App) -> Vec<gpui::AnyElement> {
        let cards = self.rows.iter().map(|row| card(row, cx).into_any_element());
        cards.collect()
    }

    fn ask(&mut self, i: usize, cx: &mut Context<Self>) {
        let row = &mut self.rows[i];
        if row.asking {
            return;
        }
        row.asking = true;
        let agent = row.agent;
        let task = cx.background_spawn(async move { usage::read(agent) });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            let _ = this.update(cx, |this, cx| {
                this.rows[i].asking = false;
                this.rows[i].answer = Some(answer);
                cx.notify();
            });
        })
        .detach();
    }
}

fn limit(limit: &Limit, id: String, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.theme();
    let color = match limit.level() {
        Level::Low => theme.danger,
        Level::Medium => theme.warning,
        Level::Ok => theme.success,
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .items_baseline()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(limit.name.clone()),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_baseline()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color)
                                .child(format!("{}%", limit.left)),
                        )
                        .child(ui::note("left", cx)),
                ),
        )
        .child(
            Progress::new(gpui::SharedString::from(id))
                .h(px(4.))
                .rounded_full()
                .value(limit.left.into())
                .color(color),
        )
        .when_some(limit.resets.as_ref(), |d, time| {
            d.child(ui::note(format!("Resets {time}"), cx))
        })
}

fn card(row: &Row, cx: &gpui::App) -> impl IntoElement {
    v_flex()
        .gap_3()
        .p_3()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(8.))
        .child(
            h_flex()
                .justify_between()
                .child(ui::agent_name(row.agent))
                .when(row.asking && row.answer.is_some(), |d| {
                    d.child(ui::note("Checking…", cx))
                }),
        )
        .map(|d| match &row.answer {
            Some(Ok(limits)) => d.children(
                limits
                    .iter()
                    .enumerate()
                    .map(|(i, l)| limit(l, format!("{}-limit-{i}", row.agent.id()), cx)),
            ),
            Some(Err(why)) => d.child(ui::note(why.clone(), cx)),
            None => d.child(ui::note("Checking…", cx)),
        })
}

impl Render for Usage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        Popover::new("usage")
            .anchor(Anchor::BottomLeft)
            .open(self.open)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| this.set_open(*open, cx)))
            .trigger(
                ui::row("usage-row", "gauge", "Usage left")
                    // The popover opens on mouse down, which VoiceOver never sends.
                    .on_click(cx.listener(|this, event, _, cx| {
                        if !matches!(event, ClickEvent::Mouse(_)) {
                            this.set_open(true, cx);
                        }
                    })),
            )
            .content(move |_, _, cx| {
                v_flex()
                    .w(px(300.))
                    .p_1()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Usage left"),
                            )
                            .child(ui::note("Updated when you open this", cx)),
                    )
                    .children(rows.iter().map(|row| card(row, cx)))
            })
    }
}
