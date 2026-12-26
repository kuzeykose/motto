//! The main page of a project: a place to write, its chats, its diagrams and its context.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};
use motto_core::engine::End;
use motto_core::history;

use super::{Flows, OpenContext, OpenRun};
use crate::diagram::{State, thumbnail};
use crate::ui;

const WIDTH: f32 = 860.;
/// How many lines of the shared context the page shows.
const CONTEXT: usize = 8;

fn heading(text: &'static str) -> gpui::Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

impl Flows {
    pub(super) fn home_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let folder = self.project.folder.display().to_string();
        v_flex()
            .id("home")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(WIDTH))
                    .mx_auto()
                    .px_6()
                    .pt(px(56.))
                    .pb_8()
                    .gap_8()
                    .child(
                        v_flex()
                            .px_3()
                            .gap_1()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.project.name()),
                            )
                            .child(ui::note(folder, cx).truncate()),
                    )
                    .child(self.composer(cx))
                    .child(self.home_chats(cx))
                    .child(self.home_diagrams(cx))
                    .child(self.home_context(cx)),
            )
            .into_any_element()
    }

    fn home_chats(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let border = theme.border;
        let more = self.runs.total - self.runs.rows.len();
        let rows: Vec<_> = self
            .runs
            .rows
            .iter()
            .enumerate()
            .map(|(i, run)| {
                let theme = cx.theme();
                let (state, color) = match (self.live_state(&run.id), run.ended) {
                    (Some(State::Waiting), _) => ("Waiting for you", theme.warning),
                    (Some(_), _) => ("Running", theme.primary),
                    (None, Some(End::Finished)) => ("Finished", theme.success),
                    (None, Some(End::Failed)) => ("Failed", theme.danger),
                    (None, Some(End::Stopped)) => ("Stopped", theme.muted_foreground),
                    (None, None) => ("Did not finish", theme.muted_foreground),
                };
                let title = if run.request.is_empty() {
                    run.flow_name.clone()
                } else {
                    run.request.clone()
                };
                let id = run.id.clone();
                div()
                    .when(i > 0, |d| d.border_t_1().border_color(border))
                    .child(
                        Button::new(SharedString::from(format!("home-{}", run.id)))
                            .accessibility_label(title.clone())
                            .ghost()
                            .w_full()
                            .h(px(44.))
                            .px_3()
                            .on_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
                                cx.emit(OpenRun {
                                    id: id.clone(),
                                    apart: event.modifiers().platform,
                                })
                            }))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_3()
                                    .child(
                                        div().size(px(7.)).flex_shrink_0().rounded_full().bg(color),
                                    )
                                    .child(div().flex_1().min_w_0().truncate().child(title))
                                    .child(ui::note(run.flow_name.clone(), cx).flex_shrink_0())
                                    .child(ui::note(state, cx).flex_shrink_0())
                                    .child(
                                        ui::note(history::age(&run.active).unwrap_or_default(), cx)
                                            .w(px(32.))
                                            .flex_shrink_0()
                                            .text_right(),
                                    ),
                            ),
                    )
            })
            .collect();
        v_flex()
            .gap_2()
            .child(heading("Chats").px_3())
            .map(|d| {
                if rows.is_empty() {
                    let text = match self.runs.archived {
                        0 => "Write something above to start the first one.",
                        _ => "All chats are archived. Write something above to start another.",
                    };
                    d.child(ui::note(text, cx).px_3())
                } else {
                    d.child(
                        v_flex()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(border)
                            .overflow_hidden()
                            .children(rows),
                    )
                }
            })
            .when(more > 0, |d| {
                d.child(
                    h_flex().child(
                        Button::new("home-more")
                            .label(format!("Show more ({more})"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.more_runs(cx))),
                    ),
                )
            })
    }

    /// The diagrams. Pressing one picks it for the next message.
    fn home_diagrams(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (border, primary) = (theme.border, theme.primary.opacity(0.45));
        let cards: Vec<_> = self
            .choices
            .iter()
            .map(|choice| {
                let on = self.direct.is_none() && choice.name == self.selected;
                let name = choice.name.clone();
                Button::new(SharedString::from(format!("home-diagram-{name}")))
                    .accessibility_label(format!("Use {}", choice.title))
                    .toggled(on)
                    .ghost()
                    .w(px(154.))
                    .h(px(120.))
                    .p_0()
                    .rounded(px(10.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.aim(name.clone(), window, cx);
                        this.focus(window, cx);
                    }))
                    .child(
                        v_flex()
                            .size_full()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(if on { primary } else { border })
                            .overflow_hidden()
                            .child(
                                div()
                                    .w_full()
                                    .flex_1()
                                    .min_h_0()
                                    .children(choice.flow.as_ref().map(|f| thumbnail(f, cx))),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .px_2()
                                    .py_1()
                                    .border_t_1()
                                    .border_color(border)
                                    .text_sm()
                                    .truncate()
                                    .child(choice.title.clone()),
                            ),
                    )
            })
            .collect();
        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .px_3()
                    .child(heading("Diagrams"))
                    .child(ui::note("Press one to use it for your next message.", cx)),
            )
            .child(h_flex().flex_wrap().gap_3().children(cards))
    }

    fn home_context(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lines: Vec<&str> = self.shared.trim().lines().collect();
        let mut text = lines[..lines.len().min(CONTEXT)].join("\n");
        if lines.len() > CONTEXT {
            text.push_str("\n…");
        }
        if text.is_empty() {
            text = "Nothing yet. Write what every agent in this project should know.".into();
        }
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .px_3()
                    .justify_between()
                    .child(heading("Shared context"))
                    .child(
                        Button::new("home-context")
                            .label("Edit")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenContext))),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
    }
}
