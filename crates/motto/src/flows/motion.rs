//! What moves in the conversation: it follows its end, new text flows in, and parts fold away.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Window, div, point, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon};

use super::{Entry, Flows, Fold, RunView, plain};

/// How long a part takes to fold.
const FOLD: Duration = Duration::from_millis(180);
/// How often new text gets longer. The text view fades in what is added.
const REVEAL: Duration = Duration::from_millis(33);
/// How long a chat that was just opened jumps to its end instead of gliding there.
const SETTLE: Duration = Duration::from_millis(900);

/// The texts that are still flowing in, by task and place in its work, with how many letters
/// are on screen.
pub(super) type Reveal = HashMap<(usize, usize), usize>;

/// A part that is folding or unfolding.
struct Folding {
    key: Fold,
    open: bool,
    /// How high the part is, once it was laid out.
    height: Rc<Cell<Option<f32>>>,
    begun: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Motion {
    /// The conversation stays at its end when it grows.
    follow: bool,
    /// Until then it jumps there.
    settle: Option<Instant>,
    /// Where it was scrolled to, and how far it could be, the last time it was looked at.
    last: Option<(f32, f32)>,
    /// When it last moved.
    moved: Option<Instant>,
    revealed: Option<Instant>,
    folding: Option<Folding>,
    waits: bool,
    /// The answer that was just copied, by its place in the chat.
    pub(super) copied: Option<usize>,
}

/// How far to go in `seconds` when `left` is still to go: fast at first, then slower.
fn glide(left: f32, seconds: f32) -> f32 {
    let step = left * (1. - (-14. * seconds).exp());
    step.max(0.5).min(left)
}

/// How many letters to add when `left` are waiting. A whole message takes about a second, and
/// text that comes in pieces keeps up with them.
fn more(left: usize) -> usize {
    left.div_ceil(8).max(3).min(left)
}

/// The start of a text: `letters` of it, and the rest of the word they end in.
fn cut(text: &str, letters: usize) -> &str {
    let Some((at, _)) = text.char_indices().nth(letters) else {
        return text;
    };
    let rest = &text[at..];
    &text[..at + rest.find(char::is_whitespace).unwrap_or(rest.len())]
}

impl RunView {
    /// What an agent said, or is saying, at a place in its work.
    fn text_at(&self, (number, at): (usize, usize)) -> Option<(String, bool)> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Task {
                task, work, saying, ..
            } if *task == number => match work.get(at) {
                Some(motto_core::agents::Progress::Text(text)) => {
                    Some((plain::readable(text), true))
                }
                Some(_) => None,
                None => Some((plain::partial(saying).unwrap_or_default().into(), false)),
            },
            _ => None,
        })
    }

    /// The part of `text` that is on screen by now.
    pub(super) fn visible(&self, key: (usize, usize), text: String) -> String {
        match self.reveal.get(&key) {
            Some(&letters) => cut(&text, letters).to_owned(),
            None => text,
        }
    }

    /// Lets more of the new texts show. Says whether there was any.
    fn show_more(&mut self, all: bool) -> bool {
        let keys: Vec<_> = self.reveal.keys().copied().collect();
        let mut grew = false;
        for key in keys {
            let Some((text, whole)) = self.text_at(key) else {
                self.reveal.remove(&key);
                continue;
            };
            let length = text.chars().count();
            let shown = self.reveal.get_mut(&key).expect("it is one of the keys");
            let left = length.saturating_sub(*shown);
            *shown += if all { left } else { more(left) };
            grew |= left > 0;
            if whole && *shown >= length {
                self.reveal.remove(&key);
                grew = true;
            }
        }
        grew
    }
}

impl Flows {
    /// Shows the end of the conversation from now on. `jump` goes there at once, for a chat that
    /// was just opened.
    pub(super) fn follow(&mut self, jump: bool) {
        self.motion.follow = true;
        self.motion.last = None;
        if jump {
            self.motion.settle = Some(Instant::now() + SETTLE);
            self.scroll.scroll_to_bottom();
        }
    }

    /// Forgets what moved in the chat that was on screen before.
    pub(super) fn rest(&mut self) {
        self.motion = Motion {
            waits: self.motion.waits,
            ..Motion::default()
        };
        if let Some(run) = self.shown_mut() {
            run.reveal.clear();
        }
    }

    /// Looks at what moves once the frame that is being drawn is on screen.
    pub(super) fn keep_moving(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.motion.waits && self.shown().is_some() {
            self.motion.waits = true;
            cx.on_next_frame(window, |this, _, cx| {
                this.motion.waits = false;
                this.step(cx);
            });
        }
    }

    fn step(&mut self, cx: &mut Context<Self>) {
        let (now, still) = (Instant::now(), cx.reduce_motion());
        let mut busy = false;

        let due = |last: Option<Instant>| last.is_none_or(|last| now - last >= REVEAL);
        if self.shown().is_some_and(|run| !run.reveal.is_empty()) {
            if due(self.motion.revealed) {
                self.motion.revealed = Some(now);
                busy |= self.shown_mut().is_some_and(|run| run.show_more(still));
            } else {
                busy = true;
            }
        }

        if let Some(folding) = &mut self.motion.folding {
            let over = match folding.begun {
                None if folding.height.get().is_some() => {
                    folding.begun = Some(now);
                    false
                }
                None => true,
                Some(begun) => now - begun >= FOLD,
            };
            if over {
                self.motion.folding = None;
            }
            busy = true;
        }

        let max = self.scroll.max_offset().y.as_f32();
        let offset = self.scroll.offset().y.as_f32();
        let left = (max + offset).max(0.);
        if let Some((before, room)) = self.motion.last {
            if offset > before + 1. && max >= room - 1. {
                // The person scrolled up to read, and is left there.
                self.motion.follow = false;
                self.motion.settle = None;
                busy = true;
            } else if offset < before - 0.5 && left < 4. {
                self.motion.follow = true;
                busy = true;
            }
        }
        let mut to = offset;
        if self.motion.follow && left > 0.5 {
            let jump = still || self.motion.settle.is_some_and(|until| now < until);
            let passed = self.motion.moved.map_or(1. / 60., |moved| {
                (now - moved).as_secs_f32().clamp(0.004, 0.05)
            });
            to -= if jump { left } else { glide(left, passed) };
            let x = self.scroll.offset().x;
            self.scroll.set_offset(point(x, px(to)));
            self.motion.moved = Some(now);
            busy = true;
        } else {
            self.motion.moved = None;
        }
        self.motion.last = Some((to, max));
        if busy {
            cx.notify();
        }
    }

    pub(super) fn fold(&mut self, key: Fold, open: bool, cx: &mut Context<Self>) {
        // What was pressed stays where it is.
        self.motion.follow = false;
        self.motion.settle = None;
        self.fold_softly(key, open, cx);
    }

    pub(super) fn fold_softly(&mut self, key: Fold, open: bool, cx: &mut Context<Self>) {
        if let Some(run) = self.shown_mut() {
            run.open.insert(key, open);
        }
        if !cx.reduce_motion() {
            self.motion.folding = Some(Folding {
                key,
                open,
                height: Rc::default(),
                begun: None,
            });
        }
        cx.notify();
    }

    /// Whether a part has to be drawn: it is open, or still closing.
    pub(super) fn draws(&self, key: Fold, open: bool) -> bool {
        open || self.motion.folding.as_ref().is_some_and(|f| f.key == key)
    }

    /// Draws the inside of a part, as high as it is by now.
    pub(super) fn foldable(&self, key: Fold, inside: gpui::Div) -> AnyElement {
        let Some(folding) = self.motion.folding.as_ref().filter(|f| f.key == key) else {
            return inside.into_any_element();
        };
        let passed = folding.begun.map_or(0., |begun| {
            (begun.elapsed().as_secs_f32() / FOLD.as_secs_f32()).min(1.)
        });
        let eased = 1. - (1. - passed).powi(3);
        let part = if folding.open { eased } else { 1. - eased };
        let height = folding.height.clone();
        let known = height.get();
        div()
            .w_full()
            .overflow_hidden()
            .opacity(part)
            // What closes is measured at its full height first.
            .when(folding.open || known.is_some(), |d| {
                d.h(px(known.unwrap_or(0.) * part))
            })
            .on_children_prepainted(move |bounds, _, _| {
                height.set(bounds.first().map(|b| b.size.height.as_f32()));
            })
            .child(inside)
            .into_any_element()
    }

    /// Goes to the end of the conversation, when that is out of sight.
    pub(super) fn latest_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let left = (self.scroll.max_offset().y + self.scroll.offset().y).as_f32();
        let settles = self.motion.settle.is_some_and(|t| Instant::now() < t);
        if self.motion.follow || settles || left < 120. {
            return None;
        }
        let theme = cx.theme();
        let (border, back) = (theme.border, theme.popover);
        Some(
            div()
                .absolute()
                .bottom(px(10.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("latest")
                        .rounded_full()
                        .border_1()
                        .border_color(border)
                        .bg(back)
                        .shadow_sm()
                        .child(
                            Button::new("to-latest")
                                .icon(Icon::empty().path("icons/arrow-down.svg"))
                                .accessibility_label("Go to the latest message")
                                .tooltip("Latest")
                                .ghost()
                                .rounded(px(15.))
                                .size(px(30.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.follow(false);
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// Something that is going on right now. It breathes slowly.
pub(super) fn pulse(id: impl Into<SharedString>, inside: gpui::Div) -> AnyElement {
    let breath = gpui::pulsating_between(0.45, 1.);
    let animation = Animation::new(Duration::from_millis(1800))
        .repeat_synced()
        .with_max_fps(30.)
        .with_easing(breath);
    inside
        .with_animation(id.into(), animation, |d, part| d.opacity(part))
        .into_any_element()
}

/// Something that was just added. It fades in once.
pub(super) fn arrive(id: impl Into<SharedString>, inside: gpui::Div) -> AnyElement {
    let animation = Animation::new(Duration::from_millis(220)).with_easing(gpui::ease_out_quint());
    inside
        .with_animation(id.into(), animation, |d, part| d.opacity(part))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gliding_arrives_and_never_goes_too_far() {
        let mut left = 400.;
        let mut frames = 0;
        while left > 0. {
            let step = glide(left, 1. / 60.);
            assert!(step > 0. && step <= left);
            left -= step;
            frames += 1;
        }
        assert!((10..60).contains(&frames), "{frames}");
    }

    #[test]
    fn a_whole_message_shows_within_two_seconds() {
        let (mut left, mut steps) = (4000, 0);
        while left > 0 {
            left -= more(left);
            steps += 1;
        }
        assert!(REVEAL * steps < Duration::from_secs(2), "{steps}");
        assert_eq!(more(0), 0);
    }

    #[test]
    fn text_is_cut_between_words() {
        assert_eq!(cut("one two three", 5), "one two");
        assert_eq!(cut("one two", 3), "one");
        assert_eq!(cut("çok güzel şey", 6), "çok güzel");
        assert_eq!(cut("short", 50), "short");
        assert_eq!(cut("", 0), "");
    }
}
