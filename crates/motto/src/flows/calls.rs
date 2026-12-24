//! The history of a chat: which agents were called, by which diagram, and how it went.

use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::text::TextView;
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::agents::AgentKind;
use motto_core::engine::{self, End};

use super::thread::duration;
use super::{Entry, Flows, RunView, Shown, plain};
use crate::ui;

/// How much of an answer a call shows. The chat has all of it.
const ANSWER: usize = 1500;

/// How many calls there were, by whom, and how long they took together.
fn totals(run: &RunView) -> String {
    let mut time = 0;
    let mut by = AgentKind::ALL.map(|agent| (agent, 0));
    for entry in &run.entries {
        if let Entry::Task { agent, seconds, .. } = entry {
            time += seconds.unwrap_or(0);
            by.iter_mut()
                .filter(|(a, _)| a == agent)
                .for_each(|(_, n)| *n += 1);
        }
    }
    let count: usize = by.iter().map(|(_, n)| n).sum();
    let mut parts = vec![if count == 1 {
        "1 call".to_owned()
    } else {
        format!("{count} calls")
    }];
    let used = by.iter().filter(|(_, n)| *n > 0);
    parts.extend(used.map(|(agent, n)| format!("{} {n}", agent.label())));
    if time > 0 {
        parts.push(format!("{} of work", duration(time)));
    }
    parts.join("  ·  ")
}

impl Flows {
    pub(super) fn history_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(run) = self.shown() else {
            return div()
                .p_4()
                .child(ui::note(
                    "Every agent this chat calls will be listed here, with how it went.",
                    cx,
                ))
                .into_any_element();
        };
        let border = cx.theme().border;
        let mut lines = vec![self.turn(&run.first_flow, &run.request, cx)];
        for (at, entry) in run.entries.iter().enumerate() {
            lines.push(match entry {
                Entry::Request { text, flow_name } => self.turn(flow_name, text, cx),
                Entry::Answer { ok, message } => self.end(Some((*ok, message)), run, cx),
                Entry::Decision { from, to, why, .. } => h_flex()
                    .items_start()
                    .gap_2()
                    .pl(px(9.))
                    .py_1()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        Icon::empty()
                            .path("icons/arrow-down.svg")
                            .xsmall()
                            .mt(px(2.)),
                    )
                    .child(ui::note(format!("{from} → {to}  ·  {why}"), cx).min_w_0())
                    .into_any_element(),
                Entry::Task { .. } => self.call(at, entry, cx),
                // The changes have their own tab.
                Entry::Changed { .. } => continue,
            });
        }
        let finished = run.finished.as_ref();
        lines.push(self.end(finished.map(|(ok, text)| (*ok, text)), run, cx));
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                ui::note(totals(run), cx)
                    .flex_shrink_0()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(border),
            )
            .child(
                v_flex()
                    .id("calls")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(v_flex().w_full().px_4().pb_4().gap_1().children(lines)),
            )
            .into_any_element()
    }

    /// The start of a turn: the diagram that got the message, and the message.
    fn turn(&self, flow: &str, request: &str, cx: &Context<Self>) -> AnyElement {
        v_flex()
            .pt_4()
            .pb_1()
            .gap(px(2.))
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(Icon::empty().path("icons/workflow.svg").small())
                    .child(flow.to_owned()),
            )
            .child(ui::note(engine::title(request), cx).pl(px(24.)).truncate())
            .into_any_element()
    }

    /// How a turn ended, or that it has not.
    fn end(
        &self,
        result: Option<(bool, &String)>,
        run: &RunView,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (text, color) = match result {
            Some((ok, message)) => match End::of(ok, message) {
                End::Finished => ("Finished".to_owned(), theme.success),
                End::Stopped => ("Stopped".to_owned(), theme.muted_foreground),
                End::Failed => (format!("Failed: {}", engine::title(message)), theme.danger),
            },
            None if run.approval.is_some() => ("Waiting for you".to_owned(), theme.warning),
            None if matches!(self.shown, Shown::Chat(_)) => return div().into_any_element(),
            None => ("Did not finish".to_owned(), theme.muted_foreground),
        };
        div()
            .pl(px(9.))
            .pt_1()
            .text_xs()
            .text_color(color)
            .child(text)
            .into_any_element()
    }

    /// One call to an agent. Pressing it shows what was asked and answered.
    fn call(&self, at: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let Entry::Task {
            agent,
            model,
            step,
            title,
            prompt,
            work,
            result,
            seconds,
            files,
            ..
        } = entry
        else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let open = self.open_calls.contains(&at);
        let working = matches!(self.shown, Shown::Chat(_));
        let (state, color): (&str, Hsla) = match result {
            None if working => ("Working", theme.primary),
            None => ("Did not finish", muted),
            Some((true, _)) => ("Done", theme.success),
            Some((false, text)) if text == engine::STOPPED => ("Stopped", muted),
            Some((false, _)) => ("Failed", theme.danger),
        };
        let runs_on = model.as_ref().map_or_else(
            || agent.label().to_owned(),
            |model| self.models.read(cx).name(*agent, model),
        );
        let time = seconds.map(duration).unwrap_or_default();
        let head = Button::new(("call", at))
            .accessibility_label(format!("{step}, {runs_on}, {state}"))
            .toggled(open)
            .ghost()
            .w_full()
            .h(px(36.))
            .px_3()
            .rounded(px(8.))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open_calls.remove(&at) {
                    this.open_calls.insert(at);
                }
                cx.notify();
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .size(px(8.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(ui::agent_color(*agent)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(step.clone()),
                    )
                    .child(div().min_w_0().truncate().text_color(muted).child(runs_on))
                    .child(div().flex_1())
                    .child(ui::note(time, cx).flex_shrink_0())
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(color)
                            .child(state),
                    ),
            );
        let part = |name: &'static str, text: String| {
            v_flex().gap_1().child(ui::note(name, cx)).child(
                div().text_sm().child(
                    TextView::markdown(SharedString::from(format!("{name}-{at}")), text)
                        .selectable(true),
                ),
            )
        };
        let asked = if prompt.is_empty() { title } else { prompt };
        let answer = match result {
            Some((_, text)) if text.chars().count() > ANSWER => {
                let start: String = text.chars().take(ANSWER).collect();
                format!("{start}…\n\n(The chat has the whole answer.)")
            }
            Some((_, text)) => plain::readable(text),
            None => plain::doing(work),
        };
        v_flex()
            .w_full()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .child(head)
            .when(result.is_none() && working && !open, |d| {
                d.child(ui::note(plain::doing(work), cx).px_3().pb_2().truncate())
            })
            .when(open, |d| {
                d.child(
                    v_flex()
                        .px_3()
                        .py_2()
                        .gap_3()
                        .border_t_1()
                        .border_color(border)
                        .when(!asked.is_empty(), |d| d.child(part("Asked", asked.clone())))
                        .when(!answer.is_empty(), |d| d.child(part("Answered", answer)))
                        .when(!files.is_empty(), |d| {
                            d.child(ui::note(format!("Made {} files", files.len()), cx))
                        }),
                )
            })
            .into_any_element()
    }
}
