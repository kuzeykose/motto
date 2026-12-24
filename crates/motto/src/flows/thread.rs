//! The conversation: what was asked, what each agent did, and the box to ask in.

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, Textarea};
use gpui_component::spinner::Spinner;
use gpui_component::text::TextView;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::agents::{Did, Progress};
use motto_core::engine::{self, End};

use super::{Entry, Flows, Fold, RunView, Tab, plain};
use crate::ui;

/// The widest a line of the conversation gets.
const COLUMN: f32 = 740.;
/// The room for the icon in front of a step.
const ICON: f32 = 16.;
/// How many of its latest actions a working agent shows.
const LATEST: usize = 6;

pub(super) fn duration(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// What the person wrote.
fn bubble(text: &str, cx: &Context<Flows>) -> AnyElement {
    h_flex()
        .w_full()
        .justify_end()
        .py_2()
        .child(
            div()
                .max_w(gpui::relative(0.85))
                .px_4()
                .py_2()
                .rounded(px(20.))
                .bg(cx.theme().secondary)
                .child(text.to_owned()),
        )
        .into_any_element()
}

/// How a turn ended: its answer, or what went wrong.
fn answer(turn: &Turn, cx: &Context<Flows>) -> Option<AnyElement> {
    let (ok, message) = turn.end?;
    if message == engine::STOPPED || message.trim().is_empty() {
        return None;
    }
    let by = turn.entries.iter().rev().find_map(|entry| match entry {
        Entry::Task {
            agent,
            result: Some((true, text)),
            ..
        } if text.trim() == message.trim() => Some(*agent),
        _ => None,
    });
    let text = plain::readable(message);
    Some(
        v_flex()
            .w_full()
            .gap_2()
            .when(!ok, |d| d.text_color(cx.theme().danger))
            .children(by.map(ui::agent_name))
            .child(TextView::markdown(("result", turn.at), text).selectable(true))
            .into_any_element(),
    )
}

/// One message from the person, and all that came of it.
struct Turn<'a> {
    /// Its place in the chat.
    at: usize,
    request: &'a str,
    flow_name: &'a str,
    /// What the diagram did.
    entries: &'a [Entry],
    /// How it ended. `None` when it has not.
    end: Option<(bool, &'a str)>,
    /// Whether it is the chat's last.
    last: bool,
}

fn turns(run: &RunView) -> Vec<Turn<'_>> {
    let mut turns = vec![];
    let (mut request, mut flow_name) = (run.request.as_str(), run.first_flow.as_str());
    let mut rest = run.entries.as_slice();
    loop {
        let next = rest.iter().position(|e| matches!(e, Entry::Request { .. }));
        let mut entries = &rest[..next.unwrap_or(rest.len())];
        let mut end = None;
        if let [before @ .., Entry::Answer { ok, message }] = entries {
            entries = before;
            end = Some((*ok, message.as_str()));
        }
        if next.is_none() {
            end = run.finished.as_ref().map(|(ok, text)| (*ok, text.as_str()));
        }
        turns.push(Turn {
            at: turns.len(),
            request,
            flow_name,
            entries,
            end,
            last: next.is_none(),
        });
        let Some(next) = next else { return turns };
        if let Entry::Request {
            text,
            flow_name: to,
        } = &rest[next]
        {
            (request, flow_name) = (text, to);
        }
        rest = &rest[next + 1..];
    }
}

/// A small line of the steps, with an icon in front.
fn step_line(icon: &str, cx: &Context<Flows>) -> gpui::Div {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .w(px(ICON))
                .h(px(20.))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(Icon::empty().path(format!("icons/{icon}.svg")).xsmall()),
        )
}

/// One thing an agent did or said while it worked.
fn work_line(id: (usize, usize), progress: &Progress, cx: &Context<Flows>) -> AnyElement {
    let (task, at) = id;
    match progress {
        Progress::Action { did, detail } => {
            let (icon, verb, detail) = plain::action(*did, detail);
            let mono = cx.theme().mono_font_family.clone();
            step_line(icon, cx)
                .child(div().flex_shrink_0().child(verb))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(*did == Did::Run, |d| {
                            d.font_family(mono).text_xs().pt(px(2.))
                        })
                        .child(detail.to_owned()),
                )
                .into_any_element()
        }
        Progress::Text(text) => div()
            .pl(px(ICON + 8.))
            .py_1()
            .text_sm()
            .child(
                TextView::markdown(
                    SharedString::from(format!("said-{task}-{at}")),
                    plain::readable(text),
                )
                .selectable(true),
            )
            .into_any_element(),
    }
}

impl Flows {
    pub(super) fn conversation(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.theme().background;
        let body = match self.shown() {
            None => self.empty(cx),
            Some(run) => v_flex()
                .id("thread")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(COLUMN))
                        .mx_auto()
                        .px_6()
                        .py_6()
                        .gap_4()
                        .children(self.lines(run, cx)),
                )
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(
                div().relative().flex_1().min_h_0().child(body).child(
                    // The conversation fades out above the box instead of being cut off.
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        // Clear of the scrollbar.
                        .right(px(14.))
                        .h(px(28.))
                        .bg(linear_gradient(
                            0.,
                            linear_color_stop(page, 0.),
                            linear_color_stop(page.opacity(0.), 1.),
                        )),
                ),
            )
            .child(self.composer(cx))
            .into_any_element()
    }

    fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let flow = self.sheet.read(cx).flow().ok().cloned();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .px_6()
            .gap_2()
            .child(
                div().text_xl().font_weight(FontWeight::SEMIBOLD).child(
                    flow.as_ref()
                        .map_or_else(|| self.selected.clone(), |f| f.name.clone()),
                ),
            )
            .children(flow.map(|f| {
                div()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(f.description.clone())
            }))
            .into_any_element()
    }

    fn lines(&self, run: &RunView, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut lines = vec![];
        for turn in turns(run) {
            let request = match turn.request {
                "" => "(no request)",
                request => request,
            };
            lines.push(bubble(request, cx));
            lines.push(self.steps(run, &turn, cx));
            let changed = turn.entries.iter().find_map(|entry| match entry {
                Entry::Changed { files, patch } => Some((files, patch)),
                _ => None,
            });
            let waiting = turn.last && run.approval.is_some();
            if !waiting {
                lines.extend(answer(&turn, cx));
            }
            if let Some((files, patch)) = changed {
                lines.push(self.changed(turn.at, run, request, files, patch, cx));
            }
            if turn.last
                && let Some((_, message)) = &run.approval
            {
                lines.push(self.approval(message, cx));
            }
        }
        lines
    }

    /// The steps of a turn, under a line that sums them up.
    fn steps(&self, run: &RunView, turn: &Turn, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, warning, danger) = (theme.muted_foreground, theme.warning, theme.danger);
        let live = turn.last && self.shown_state().is_some();
        let waiting = turn.last && run.approval.is_some();
        let ended = turn.end.map(|(ok, message)| End::of(ok, message));
        let key = Fold::Turn(turn.at);
        // A turn that went well folds away, so the answer is what is left to read.
        let open = *run
            .open
            .get(&key)
            .unwrap_or(&(ended != Some(End::Finished)));

        let (mut tasks, mut time) = (0, 0);
        for entry in turn.entries {
            if let Entry::Task { seconds, .. } = entry {
                tasks += 1;
                time += seconds.unwrap_or(0);
            }
        }
        let state = match ended {
            _ if waiting => Some(("Waiting for you", warning)),
            _ if live => Some(("Working", muted)),
            None => Some(("Did not finish", muted)),
            Some(End::Failed) => Some(("Failed", danger)),
            Some(End::Stopped) => Some(("Stopped", muted)),
            Some(End::Finished) => None,
        };
        let mut about = vec![];
        if tasks > 0 {
            about.push(format!("{tasks} step{}", if tasks == 1 { "" } else { "s" }));
        }
        if live && let Some(begun) = run.begun {
            about.push(duration(begun.elapsed().as_secs()));
        } else if time > 0 {
            about.push(duration(time));
        }
        let chevron = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let header = h_flex().child(
            Button::new(("turn", turn.at))
                .accessibility_label(format!("Steps of {}", turn.flow_name))
                .toggled(open)
                .ghost()
                .small()
                .px_2()
                .ml(px(-8.))
                .on_click(cx.listener(move |this, _, _, cx| this.fold(key, !open, cx)))
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(if live && !waiting {
                            Spinner::new().xsmall().into_any_element()
                        } else {
                            Icon::empty()
                                .path("icons/workflow.svg")
                                .xsmall()
                                .into_any_element()
                        })
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(turn.flow_name.to_owned()),
                        )
                        .children(state.map(|(text, color)| div().text_color(color).child(text)))
                        .child(div().text_color(muted).child(about.join("  ·  ")))
                        .child(
                            Icon::empty()
                                .path(format!("icons/{chevron}.svg"))
                                .xsmall()
                                .text_color(muted),
                        ),
                ),
        );
        let mut rows = vec![];
        if open {
            let mut runs: HashMap<&str, usize> = HashMap::new();
            let last = turn
                .entries
                .iter()
                .rposition(|entry| matches!(entry, Entry::Task { .. }));
            for (i, entry) in turn.entries.iter().enumerate() {
                match entry {
                    Entry::Task { step, .. } => {
                        let run_number = runs.entry(step).or_default();
                        *run_number += 1;
                        let tries = *run_number;
                        // What was found last is what the person has to decide about.
                        let asked_about = waiting && last == Some(i);
                        rows.push(self.task(run, turn, entry, tries, asked_about, cx));
                    }
                    Entry::Decision {
                        from,
                        to,
                        kind,
                        why,
                    } => {
                        let again = runs.contains_key(to.as_str());
                        if let Some(text) = plain::decision(from, to, *kind, why, again) {
                            let why = SharedString::from(why.clone());
                            rows.push(
                                step_line("corner-down-right", cx)
                                    .id(("decision", turn.at * 10_000 + i))
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(why.clone()).build(window, cx)
                                    })
                                    .child(div().min_w_0().child(text))
                                    .into_any_element(),
                            );
                        }
                    }
                    Entry::Answer { .. } | Entry::Request { .. } | Entry::Changed { .. } => {}
                }
            }
            if turn.entries.is_empty() {
                let text = if live {
                    "Starting"
                } else {
                    "Nothing was saved for this message."
                };
                rows.push(ui::note(text, cx).into_any_element());
            }
        }
        v_flex()
            .w_full()
            .gap_3()
            .child(header)
            .children(rows)
            .into_any_element()
    }

    pub(super) fn fold(&mut self, key: Fold, open: bool, cx: &mut Context<Self>) {
        if let Some(run) = self.shown_mut() {
            run.open.insert(key, open);
        }
        cx.notify();
    }

    /// One agent's work: who, how it went, and what it is doing or has done.
    fn task(
        &self,
        run: &RunView,
        turn: &Turn,
        entry: &Entry,
        tries: usize,
        asked_about: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Entry::Task {
            task,
            agent,
            model,
            step,
            work,
            result,
            files,
            seconds,
            begun,
            ..
        } = entry
        else {
            return div().into_any_element();
        };
        let task = *task;
        let theme = cx.theme();
        let (muted, danger, success) = (theme.muted_foreground, theme.danger, theme.success);
        let working = result.is_none() && turn.last && self.shown_state().is_some();
        let stopped = matches!(result, Some((false, text)) if text == engine::STOPPED);
        let key = Fold::Task(task);
        let chosen = run.open.get(&key).copied();
        let open = chosen.unwrap_or(working || asked_about);

        let glyph = |icon: &str, color| {
            Icon::empty()
                .path(format!("icons/{icon}.svg"))
                .small()
                .text_color(color)
                .into_any_element()
        };
        let (glyph, state) = match result {
            None if working => (Spinner::new().small().into_any_element(), "working"),
            None => (glyph("circle-dashed", muted), "did not finish"),
            Some((true, _)) => (glyph("circle-check", success), "done"),
            Some(_) if stopped => (glyph("ban", muted), "stopped"),
            Some(_) => (glyph("circle-x", danger), "failed"),
        };
        let by = model.as_ref().map_or_else(
            || agent.label().to_owned(),
            |model| self.models.read(cx).name(*agent, model),
        );
        let name = plain::human(step);
        let time = match begun {
            Some(begun) if working => Some(begun.elapsed().as_secs()),
            _ => *seconds,
        };
        let chevron = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let head = Button::new(("task", task))
            .accessibility_label(format!("{name}, {by}, {state}"))
            .toggled(open)
            .ghost()
            .w_full()
            .h(px(28.))
            .px_0()
            .on_click(cx.listener(move |this, _, _, cx| this.fold(key, !open, cx)))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .w(px(ICON))
                            .flex()
                            .flex_shrink_0()
                            .justify_center()
                            .child(glyph),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .text_color(muted)
                            .child(
                                div()
                                    .size(px(7.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(ui::agent_color(*agent)),
                            )
                            .child(div().min_w_0().truncate().child(by))
                            .when(tries > 1, |d| {
                                d.child(div().flex_shrink_0().child(format!("·  try {tries}")))
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(muted)
                            .children(time.map(duration)),
                    )
                    .child(
                        Icon::empty()
                            .path(format!("icons/{chevron}.svg"))
                            .xsmall()
                            .text_color(muted),
                    ),
            );

        let mut body = vec![];
        let text = result.as_ref().map_or("", |(_, text)| text.as_str());
        // The answer of the turn is shown whole under the steps.
        let below = turn
            .end
            .is_some_and(|(ok, message)| ok && message.trim() == text.trim());
        if open {
            // The last thing an agent says is its answer, which comes after its work.
            let said =
                matches!(work.last(), Some(Progress::Text(last)) if last.trim() == text.trim());
            let shown = &work[..work.len() - usize::from(said)];
            let skip = if working && chosen.is_none() {
                shown.len().saturating_sub(LATEST)
            } else {
                0
            };
            if skip > 0 {
                let earlier = format!("{skip} earlier. Press the step to see all.");
                body.push(step_line("ellipsis", cx).child(earlier).into_any_element());
            }
            for (i, progress) in shown.iter().enumerate().skip(skip) {
                body.push(work_line((task, i), progress, cx));
            }
            if working && work.is_empty() {
                body.push(
                    step_line("ellipsis", cx)
                        .child("Thinking")
                        .into_any_element(),
                );
            }
        } else if !work.is_empty() {
            let line = if working {
                plain::doing(work)
            } else {
                plain::summary(work)
            };
            if !line.is_empty() {
                body.push(
                    ui::note(line, cx)
                        .pl(px(ICON + 8.))
                        .truncate()
                        .into_any_element(),
                );
            }
        }
        if !text.is_empty() && !stopped {
            let failed = matches!(result, Some((false, _)));
            let content = if failed {
                Some(div().text_color(danger).child(text.to_owned()))
            } else if below {
                open.then(|| div().text_color(muted).child("Its answer is below."))
            } else if open {
                let id = SharedString::from(format!("answer-{task}"));
                Some(
                    div()
                        .py_1()
                        .child(TextView::markdown(id, plain::readable(text)).selectable(true)),
                )
            } else {
                Some(
                    div()
                        .text_color(muted)
                        .truncate()
                        .child(plain::preview(text)),
                )
            };
            body.extend(content.map(|d| d.w_full().pl(px(ICON + 8.)).text_sm().into_any_element()));
        }
        v_flex()
            .w_full()
            .child(head)
            .child(v_flex().w_full().gap_1().children(body))
            .child(
                div()
                    .pl(px(ICON + 8.))
                    .children(ui::images(files, &format!("task-{task}"))),
            )
            .into_any_element()
    }

    fn approval(&self, message: &str, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .p_4()
            .gap_3()
            .rounded(px(16.))
            .border_1()
            .border_color(cx.theme().warning)
            .bg(cx.theme().popover)
            .child(ui::note("The diagram needs your answer to go on", cx))
            .child(message.to_owned())
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("yes")
                            .label("Approve")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.answer(true, cx))),
                    )
                    .child(
                        Button::new("no")
                            .label("No")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.answer(false, cx))),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn composer(&self, cx: &mut Context<Self>) -> AnyElement {
        let round = |id: &'static str, icon: &str, about: &'static str| {
            Button::new(id)
                .icon(Icon::empty().path(format!("icons/{icon}.svg")))
                .accessibility_label(about)
                .tooltip(about)
                .primary()
                .rounded(px(17.))
                .size(px(34.))
        };
        let button = if self.shown_state().is_some() {
            round("stop", "square", "Stop this chat")
                .on_click(cx.listener(|this, _, _, _| this.stop()))
        } else {
            round(
                "run",
                "arrow-up",
                if self.replies() {
                    "Reply"
                } else {
                    "Start a chat"
                },
            )
            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
        };
        let theme = cx.theme();
        let (border, box_color) = (theme.border, theme.popover);
        v_flex()
            .w_full()
            .when(!self.is_home(), |d| {
                d.max_w(px(COLUMN + 40.)).mx_auto().px_5().pb_3()
            })
            .gap_1()
            .children(self.place_bar(cx))
            .child(
                h_flex()
                    .relative()
                    // The list of diagrams gets these keys before the text does.
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                        if this.move_mention(-1, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                        if this.move_mention(1, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                        if this.accept_mention(window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                        if this.accept_mention(window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                        if this.dismiss_mention(cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .children(self.mention_list(cx))
                    .w_full()
                    .items_end()
                    .gap_2()
                    .pl_3()
                    .pr_2()
                    .py(px(7.))
                    .rounded(px(25.))
                    .border_1()
                    .border_color(border)
                    .bg(box_color)
                    .shadow_xs()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Textarea::new(&self.input).appearance(false)),
                    )
                    .child(button),
            )
            .child(
                h_flex()
                    .px_3()
                    .gap_1()
                    .child(
                        Button::new("diagram")
                            .icon(Icon::empty().path("icons/workflow.svg"))
                            .label(self.selected.clone())
                            .tooltip("The diagram that gets this. Type @ or # to pick another.")
                            .xsmall()
                            .ghost()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.start_mention(window, cx)),
                            ),
                    )
                    .children(self.place_button(cx))
                    // The main page has no side panel to show it in.
                    .when(!self.is_home(), |d| {
                        d.child(
                            Button::new("flow-context")
                                .icon(Icon::empty().path("icons/book-open.svg"))
                                .label("Flow context")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_tab(Tab::Context, window, cx)
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}
