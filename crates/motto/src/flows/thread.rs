//! The conversation: what was asked, what each agent did, and the box to ask in.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, Textarea};
use gpui_component::text::TextView;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::agents::{AgentKind, Did, Progress};
use motto_core::engine::{self, End};

use super::motion::{arrive, pulse};
use super::{Entry, Flows, Fold, RunView, Tab, plain};
use crate::ui;

/// The widest a line of the conversation gets.
const COLUMN: f32 = 740.;

pub(super) fn duration(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// What the person wrote. It fades in when it was `just` sent.
fn bubble(text: &str, at: usize, just: bool, cx: &Context<Flows>) -> AnyElement {
    let row = h_flex().w_full().justify_end().py_2().child(
        div()
            .max_w(gpui::relative(0.85))
            .px_4()
            .py_2()
            .rounded(px(18.))
            .bg(cx.theme().secondary)
            .child(text.to_owned()),
    );
    if just {
        arrive(format!("asked-{at}"), row)
    } else {
        row.into_any_element()
    }
}

/// Something an agent said. Its name stays the same while it comes in, when it is done and when
/// it turns out to be the answer, so it never has to be drawn anew.
fn said(run: &RunView, key: (usize, usize), text: String) -> AnyElement {
    let id = SharedString::from(format!("said-{}-{}", key.0, key.1));
    div()
        .w_full()
        .child(TextView::markdown(id, run.visible(key, text)).selectable(true))
        .into_any_element()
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

/// Where the answer of a turn was said.
struct Said {
    agent: AgentKind,
    model: Option<String>,
    key: (usize, usize),
}

impl Turn<'_> {
    /// The message that is the answer, when an agent said exactly that.
    fn said(&self) -> Option<Said> {
        let (true, message) = self.end? else {
            return None;
        };
        self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Task {
                task,
                agent,
                model,
                work,
                result: Some((true, text)),
                ..
            } if text.trim() == message.trim() => {
                let last = |p: &Progress| matches!(p, Progress::Text(t) if t.trim() == text.trim());
                Some(Said {
                    agent: *agent,
                    model: model.clone(),
                    key: (*task, work.iter().rposition(last).unwrap_or(work.len())),
                })
            }
            _ => None,
        })
    }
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

/// A quiet line between what agents say.
fn quiet(cx: &Context<Flows>) -> gpui::Div {
    h_flex()
        .w_full()
        .min_w_0()
        .min_h(px(22.))
        .gap(px(6.))
        .text_sm()
        .text_color(cx.theme().muted_foreground)
}

/// What an agent did, and to what: the first is easier to see than the second.
fn deed(verb: &str, detail: &str, code: bool, cx: &Context<Flows>) -> gpui::Div {
    let mono = cx.theme().mono_font_family.clone();
    quiet(cx)
        .child(div().flex_shrink_0().child(verb.to_owned()))
        .child(
            div()
                .min_w_0()
                .truncate()
                .opacity(0.75)
                .when(code, |d| d.font_family(mono).text_xs())
                .child(detail.to_owned()),
        )
}

/// A part of an agent's work.
enum Part<'a> {
    Said(usize, &'a str),
    /// Things it did in a row, and where the first one is.
    Did(usize, &'a [Progress]),
}

fn parts(work: &[Progress]) -> Vec<Part<'_>> {
    let mut parts = vec![];
    let mut at = 0;
    while let Some(progress) = work.get(at) {
        if let Progress::Text(text) = progress {
            parts.push(Part::Said(at, text));
            at += 1;
            continue;
        }
        let rest = &work[at..];
        let end = rest.iter().position(|p| matches!(p, Progress::Text(_)));
        let group = &rest[..end.unwrap_or(rest.len())];
        parts.push(Part::Did(at, group));
        at += group.len();
    }
    parts
}

/// A line that can be pressed to see more or less of what is under it.
fn fold_line(id: impl Into<gpui::ElementId>, open: Option<bool>, inside: gpui::Div) -> Button {
    Button::new(id)
        .ghost()
        .h(px(26.))
        .max_w_full()
        .px_2()
        .ml(px(-8.))
        .rounded(px(7.))
        .toggled(false)
        .child(inside.w_auto().children(open.map(|open| {
            let icon = if open {
                "chevron-down"
            } else {
                "chevron-right"
            };
            Icon::empty()
                .path(format!("icons/{icon}.svg"))
                .xsmall()
                .opacity(0.7)
        })))
}

/// How the work of an agent is shown.
struct Look {
    /// How often its step ran by then.
    tries: usize,
    /// No other agent works on this turn.
    alone: bool,
    /// Whether it is open, unless the person decided.
    open: bool,
    /// The message that is the answer of the turn.
    answer: Option<(usize, usize)>,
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
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .child(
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
                    )
                    .children(self.shown().and_then(|_| self.latest_button(cx))),
            )
            .child(self.composer(cx))
            .into_any_element()
    }

    fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let flow = self.target_flow(cx).map(|flow| match self.direct {
            Some(_) => (
                flow.name,
                "Your message goes straight to it. It can read and change your files.".into(),
            ),
            None if self.called().is_none() => ("Auto".into(), flow.description),
            None => (flow.name, flow.description),
        });
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .px_6()
            .gap_2()
            .child(
                div().text_xl().font_weight(FontWeight::SEMIBOLD).child(
                    flow.as_ref()
                        .map_or_else(|| self.selected.clone(), |(name, _)| name.clone()),
                ),
            )
            .children(flow.map(|(_, about)| {
                div()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(about)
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
            let begun = run.begun.filter(|_| turn.last);
            let just = begun.is_some_and(|begun| begun.elapsed().as_secs() < 1);
            lines.push(bubble(request, turn.at, just, cx));
            lines.push(self.steps(run, &turn, cx));
            let changed = turn.entries.iter().find_map(|entry| match entry {
                Entry::Changed { files, patch } => Some((files, patch)),
                _ => None,
            });
            let waiting = turn.last && run.approval.is_some();
            let mut whole = true;
            if !waiting {
                let said = turn.said();
                whole = said
                    .as_ref()
                    .is_none_or(|s| !run.reveal.contains_key(&s.key));
                lines.extend(self.result(run, &turn, said, whole, cx));
            }
            // What comes under the answer waits until all of it is there.
            if let Some((files, patch)) = changed
                && whole
                && (waiting || turn.end.is_some() || !turn.last)
            {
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

    /// How a turn ended: its answer, or what went wrong.
    fn result(
        &self,
        run: &RunView,
        turn: &Turn,
        by: Option<Said>,
        whole: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (ok, message) = turn.end?;
        if message == engine::STOPPED || message.trim().is_empty() {
            return None;
        }
        let text = plain::readable(message);
        let text = match &by {
            Some(by) => said(run, by.key, text),
            None => div()
                .w_full()
                .when(!ok, |d| d.text_color(cx.theme().danger))
                .child(TextView::markdown(("result", turn.at), text).selectable(true))
                .into_any_element(),
        };
        let muted = cx.theme().muted_foreground;
        let (at, copied) = (turn.at, self.motion.copied == Some(turn.at));
        let foot = (ok && whole).then(|| {
            let message = message.to_owned();
            let icon = if copied { "check" } else { "copy" };
            h_flex()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(
                    Button::new(("copy", at))
                        .icon(Icon::empty().path(format!("icons/{icon}.svg")))
                        .accessibility_label("Copy the answer")
                        .tooltip(if copied { "Copied" } else { "Copy" })
                        .ghost()
                        .xsmall()
                        .ml(px(-4.))
                        .text_color(muted)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(message.clone()));
                            this.copied(at, cx);
                        })),
                )
                .children(by.map(|by| {
                    let name = match &by.model {
                        Some(model) => self.models.read(cx).name(by.agent, model),
                        None => by.agent.label().to_owned(),
                    };
                    h_flex()
                        .gap(px(6.))
                        .child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(ui::agent_color(by.agent)),
                        )
                        .child(name)
                }))
        });
        Some(
            v_flex()
                .w_full()
                .gap_2()
                .child(text)
                .children(foot)
                .into_any_element(),
        )
    }

    /// Shows for a moment that an answer was copied.
    fn copied(&mut self, turn: usize, cx: &mut Context<Self>) {
        self.motion.copied = Some(turn);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.motion.copied = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// The work of a turn, under a line that sums it up.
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
        if live && let Some(begun) = run.begun {
            time = begun.elapsed().as_secs();
        }
        let took = |word: &str, link: &str| match time {
            0 => word.to_owned(),
            time => format!("{word} {link} {}", duration(time)),
        };
        let (state, color) = match ended {
            _ if waiting => ("Waiting for you".into(), warning),
            _ if live => (took("Working", "for"), muted),
            None => ("Did not finish".into(), muted),
            Some(End::Failed) => (took("Failed", "after"), danger),
            Some(End::Stopped) => (took("Stopped", "after"), muted),
            Some(End::Finished) => (took("Worked", "for"), muted),
        };
        let mut about = turn.flow_name.to_owned();
        if tasks > 1 {
            about += &format!(", {tasks} steps");
        }

        // With one agent there is nobody to tell apart.
        let alone = tasks <= 1 && !(live && run.steps.is_some_and(|steps| steps > 1));
        let answer = turn.said().map(|said| said.key);
        let mut rows = vec![];
        let (mut runs, mut busy) = (HashMap::<&str, usize>::new(), false);
        let last = turn
            .entries
            .iter()
            .rposition(|entry| matches!(entry, Entry::Task { .. }));
        for (i, entry) in turn.entries.iter().enumerate() {
            match entry {
                Entry::Task { step, result, .. } => {
                    let run_number = runs.entry(step).or_default();
                    *run_number += 1;
                    busy |= result.is_none();
                    let look = Look {
                        tries: *run_number,
                        alone,
                        // What was found last is what the person has to decide about.
                        open: alone
                            || live
                            || (turn.last && run.begun.is_some())
                            || (waiting && last == Some(i)),
                        answer,
                    };
                    rows.extend(self.task(run, turn, entry, look, cx));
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
                            quiet(cx)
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
        if live && !waiting && !busy {
            let text = if tasks == 0 { "Starting" } else { "Going on" };
            rows.push(pulse("between", quiet(cx).child(text)));
        }
        if turn.entries.is_empty() && !live && turn.end.is_none() {
            rows.push(ui::note("Nothing was saved for this message.", cx).into_any_element());
        }

        let inside = h_flex()
            .min_w_0()
            .gap_2()
            .text_sm()
            .child(div().flex_shrink_0().text_color(color).child(state))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .opacity(0.7)
                    .child(about),
            );
        let some = !rows.is_empty();
        let head = fold_line(("turn", turn.at), some.then_some(open), inside)
            .text_color(muted)
            .accessibility_label(format!("Steps of {}", turn.flow_name))
            .when(some, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| this.fold(key, !open, cx)))
            });
        let rows = (some && self.draws(key, open)).then(|| {
            let inside = v_flex().w_full().pt_3().gap_3().children(rows);
            self.foldable(key, inside)
        });
        v_flex()
            .w_full()
            .child(h_flex().child(head))
            .children(rows)
            .into_any_element()
    }

    /// One agent's work: who, how it went, and what it is doing or has done.
    fn task(
        &self,
        run: &RunView,
        turn: &Turn,
        entry: &Entry,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Entry::Task {
            task,
            agent,
            model,
            step,
            work,
            saying,
            result,
            files,
            seconds,
            begun,
            ..
        } = entry
        else {
            return vec![];
        };
        let task = *task;
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let working = result.is_none() && turn.last && self.shown_state().is_some();
        let stopped = matches!(result, Some((false, text)) if text == engine::STOPPED);
        let key = Fold::Task(task);
        let open = look.alone || run.open.get(&key).copied().unwrap_or(look.open);

        // With nothing but the answer, which is shown under the work, there is no more to see.
        let more = work.len() > 1 || look.answer.is_none_or(|(by, _)| by != task);
        let mut rows = vec![];
        if !look.alone {
            let state = match result {
                None if working => None,
                None => Some(("did not finish", muted)),
                Some((true, _)) => None,
                Some(_) if stopped => Some(("stopped", muted)),
                Some(_) => Some(("failed", danger)),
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
            let mut about = vec![by.clone()];
            if look.tries > 1 {
                about.push(format!("try {}", look.tries));
            }
            about.extend(time.filter(|time| *time > 0).map(duration));
            let dot = div()
                .size(px(7.))
                .flex_shrink_0()
                .rounded_full()
                .bg(ui::agent_color(*agent));
            let dot = if working {
                pulse(format!("dot-{task}"), dot)
            } else {
                dot.into_any_element()
            };
            let inside = h_flex()
                .min_w_0()
                .gap_2()
                .text_sm()
                .child(dot)
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(about.join("  ·  ")),
                )
                .children(state.map(|(text, color)| div().text_color(color).child(text)));
            let said = state.map_or(if working { "working" } else { "done" }, |(text, _)| text);
            rows.push(
                h_flex()
                    .pt_1()
                    .child(
                        fold_line(("task", task), more.then_some(open), inside)
                            .accessibility_label(format!("{name}, {by}, {said}"))
                            .on_click(cx.listener(move |this, _, _, cx| this.fold(key, !open, cx))),
                    )
                    .into_any_element(),
            );
        }

        let text = result.as_ref().map_or("", |(_, text)| text.as_str());
        let failed = !stopped && matches!(result, Some((false, _)));
        // The answer of the turn is shown under all of the work.
        let below = look.answer.filter(|(by, _)| *by == task).map(|(_, at)| at);
        if self.draws(key, open) {
            let mut inside = vec![];
            let parts = parts(work);
            let many = parts.len();
            let mut last = "";
            let mut breathes = false;
            for (n, part) in parts.into_iter().enumerate() {
                match part {
                    Part::Said(at, _) if below == Some(at) => {}
                    Part::Said(at, text) => {
                        last = text;
                        inside.push(said(run, (task, at), plain::readable(text)));
                    }
                    Part::Did(at, group) => {
                        let now = working && saying.is_empty() && n + 1 == many;
                        breathes |= now;
                        inside.push(self.group(run, task, at, group, now, cx));
                    }
                }
            }
            if let Some(text) = plain::partial(saying) {
                inside.push(said(run, (task, work.len()), text.to_owned()));
            }
            if working && !breathes {
                let text = if saying.is_empty() {
                    "Thinking"
                } else {
                    "Writing"
                };
                inside.push(pulse(format!("now-{task}"), quiet(cx).child(text)));
            }
            // It may answer something else than what it said last.
            if !failed
                && !stopped
                && below.is_none()
                && !text.is_empty()
                && last.trim() != text.trim()
            {
                let id = SharedString::from(format!("answer-{task}"));
                inside.push(
                    TextView::markdown(id, plain::readable(text))
                        .selectable(true)
                        .into_any_element(),
                );
            }
            if !inside.is_empty() {
                let inside = v_flex().w_full().gap_3().children(inside);
                rows.push(self.foldable(key, inside));
            }
        } else if !failed {
            let line = if text.is_empty() {
                plain::summary(work)
            } else {
                plain::preview(text)
            };
            if !line.is_empty() && !stopped {
                let line = div().min_w_0().truncate().child(line);
                rows.push(quiet(cx).child(line).into_any_element());
            }
        }
        if failed {
            let text = div()
                .w_full()
                .text_sm()
                .text_color(danger)
                .child(text.to_owned());
            rows.push(text.into_any_element());
        }
        let images = ui::images(files, &format!("task-{task}"));
        if !images.is_empty() {
            rows.push(div().children(images).into_any_element());
        }
        rows
    }

    /// Things an agent did in a row, in one line. `now` says that it is at the last of them.
    fn group(
        &self,
        run: &RunView,
        task: usize,
        at: usize,
        group: &[Progress],
        now: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = |progress: &Progress, cx: &Context<Self>| match progress {
            Progress::Action { did, detail } => {
                let (verb, detail) = plain::action(*did, detail);
                deed(verb, detail, *did == Did::Run, cx)
            }
            _ => div(),
        };
        if now && let Some(Progress::Action { did, detail }) = group.last() {
            let (verb, detail) = plain::now(*did, detail);
            let line = deed(verb, detail, *did == Did::Run, cx);
            return pulse(format!("now-{task}"), line);
        }
        if let [one] = group {
            return line(one, cx).into_any_element();
        }
        let key = Fold::Group(task, at);
        let open = run.open.get(&key).copied().unwrap_or(false);
        let summary = plain::summary(group);
        let inside = h_flex()
            .min_w_0()
            .gap(px(6.))
            .text_sm()
            .child(div().min_w_0().truncate().child(summary.clone()));
        let head = fold_line(
            SharedString::from(format!("group-{task}-{at}")),
            Some(open),
            inside,
        )
        .text_color(cx.theme().muted_foreground)
        .accessibility_label(summary)
        .on_click(cx.listener(move |this, _, _, cx| this.fold(key, !open, cx)));
        let border = cx.theme().border;
        let items = self.draws(key, open).then(|| {
            let items = group.iter().map(|progress| line(progress, cx));
            let list = v_flex()
                .w_full()
                .pl_3()
                .border_l_1()
                .border_color(border)
                .children(items);
            self.foldable(key, div().w_full().pt_1().child(list))
        });
        v_flex()
            .w_full()
            .child(h_flex().child(head))
            .children(items)
            .into_any_element()
    }

    fn approval(&self, message: &str, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .p_4()
            .gap_3()
            .rounded(px(16.))
            .border_1()
            .border_color(cx.theme().border)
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
        let (border, box_color) = (theme.input, theme.popover);
        v_flex()
            .w_full()
            .when(!self.is_home(), |d| {
                d.max_w(px(COLUMN + 40.)).mx_auto().px_5().pb_3()
            })
            .gap_1()
            .children(self.place_bar(cx))
            .children(self.git_bar(cx))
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
                    .child(self.pick_button(cx))
                    .children(self.branch_button(cx))
                    .children(self.place_button(cx))
                    // The main page has no side panel to show it in.
                    .when(!self.is_home() && self.direct.is_none(), |d| {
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
