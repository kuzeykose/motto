//! Picking a diagram by typing `@` or `#` in the message box.

use std::ops::Range;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, deferred, div, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{InlineToken, InputContent};
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::flow::Flow;
use motto_core::project::Project;

use super::Flows;
use crate::ui;

/// A diagram that can be picked.
pub(super) struct Choice {
    /// The file's name, which is what a mention says.
    pub name: String,
    pub title: String,
    about: String,
    /// `None` when the file has an error.
    pub flow: Option<Flow>,
}

impl Choice {
    pub fn all(project: &Project) -> Vec<Self> {
        let names = project.flow_names().into_iter();
        names
            .map(|name| {
                let source = std::fs::read_to_string(project.flow_path(&name));
                let flow = source.ok().and_then(|source| Flow::parse(&source).ok());
                let (title, about) = match &flow {
                    Some(flow) => (flow.name.clone(), flow.description.clone()),
                    None => (name.clone(), "This file has an error.".into()),
                };
                Self {
                    name,
                    title,
                    about,
                    flow,
                }
            })
            .collect()
    }
}

/// The list while a mention is being typed.
pub(super) struct Mention {
    /// The `@` or `#` and what follows it, in the message.
    range: Range<usize>,
    /// Which choices fit, best first.
    hits: Vec<usize>,
    /// The highlighted one.
    at: usize,
}

/// The mention that ends at the cursor. The sign must start a word, so an address such as
/// `me@example.com` is not one.
fn typed(text: &str, cursor: usize) -> Option<Range<usize>> {
    let before = text.get(..cursor)?;
    let start = before.rfind(char::is_whitespace).map_or(0, |i| {
        i + before[i..].chars().next().map_or(1, char::len_utf8)
    });
    before[start..]
        .starts_with(['@', '#'])
        .then_some(start..cursor)
}

/// The mention that is the first word of a message, sign included.
fn first_word(text: &str) -> Option<Range<usize>> {
    let start = text.len() - text.trim_start().len();
    let end = text[start..]
        .find(char::is_whitespace)
        .map_or(text.len(), |i| start + i);
    typed(text, end)
}

/// The choices that fit what was typed. A name that starts with it comes first.
fn fitting(choices: &[Choice], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let rank = |choice: &Choice| {
        let (name, title) = (choice.name.to_lowercase(), choice.title.to_lowercase());
        if name.starts_with(&query) {
            Some(0)
        } else if title.starts_with(&query) {
            Some(1)
        } else {
            (name.contains(&query) || title.contains(&query)).then_some(2)
        }
    };
    let mut hits: Vec<_> = choices
        .iter()
        .enumerate()
        .filter_map(|(i, choice)| Some((rank(choice)?, i)))
        .collect();
    hits.sort();
    hits.into_iter().map(|(_, i)| i).collect()
}

/// The message without its mentions, which say who gets it and not what to do.
fn without(text: &str, chips: &[Range<usize>]) -> String {
    let mut left = String::new();
    let mut from = 0;
    for chip in chips {
        left.push_str(&text[from..chip.start]);
        from = chip.end;
        if text[from..].starts_with(' ') {
            from += 1;
        }
    }
    left.push_str(&text[from..]);
    left
}

/// Puts `chip` where `range` was, as the only mention. Returns the text, and where the chip
/// starts in it.
fn place(text: &str, chips: &[Range<usize>], range: &Range<usize>, chip: &str) -> (String, usize) {
    let within = |part: Range<usize>| {
        let chips: Vec<_> = chips
            .iter()
            .filter(|c| c.start >= part.start && c.end <= part.end)
            .map(|c| c.start - part.start..c.end - part.start)
            .collect();
        without(&text[part], &chips)
    };
    let before = within(0..range.start);
    let after = within(range.end..text.len());
    let start = before.len();
    let after = after.strip_prefix(' ').unwrap_or(&after);
    (format!("{before}{chip} {after}"), start)
}

impl Flows {
    fn chips(&self, cx: &Context<Self>) -> Vec<Range<usize>> {
        let input = self.input.read(cx);
        input.tokens().iter().map(|chip| chip.range()).collect()
    }

    /// What the person asks for.
    pub(super) fn message(&self, cx: &Context<Self>) -> String {
        let text = self.input.read(cx).value();
        without(&text, &self.chips(cx)).trim().to_owned()
    }

    /// Follows the typing: opens, narrows or closes the list.
    pub(super) fn follow_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let (text, cursor) = (input.value().to_string(), input.cursor());
        if self.typed == (text.clone(), cursor) {
            return;
        }
        self.typed = (text.clone(), cursor);
        let chips = self.chips(cx);
        let plain = |range: &Range<usize>| {
            chips
                .iter()
                .all(|c| c.end <= range.start || c.start >= range.end)
        };
        // A whole name and a space is a pick too, for whoever types on.
        if text[..cursor].ends_with(' ')
            && let Some(range) = typed(&text, cursor - 1).filter(plain)
            && let Some(choice) = self
                .choices
                .iter()
                .find(|c| c.name == text[range.start + 1..range.end])
        {
            let name = choice.name.clone();
            return self.assign(name, range, window, cx);
        }
        let range = typed(&text, cursor).filter(plain);
        // Escape closes the list for this word only.
        if range.as_ref().map(|r| r.start) != self.dismissed {
            self.dismissed = None;
        }
        self.mention = range
            .filter(|_| self.dismissed.is_none())
            .and_then(|range| {
                let hits = fitting(&self.choices, &text[range.start + 1..range.end]);
                (!hits.is_empty()).then_some(Mention { range, hits, at: 0 })
            });
        self.mention_scroll.scroll_to_item(0);
        cx.notify();
    }

    /// Gives the message to a diagram, and shows that in the text.
    fn assign(
        &mut self,
        name: String,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.input.read(cx).value();
        let chip = format!("@{name}");
        let (text, start) = place(&text, &self.chips(cx), &range, &chip);
        let end = start + chip.len();
        self.mention = None;
        self.aim(name.clone(), window, cx);
        self.typed = (text.clone(), end + 1);
        self.input.update(cx, |input, cx| {
            let content = InputContent::new(text.clone())
                .with_token(start..end, InlineToken::new(name, chip))
                .unwrap_or_else(|_| InputContent::new(text));
            input.set_value(content, window, cx);
            input.set_selected_range(end + 1..end + 1, cx);
        });
        self.focus(window, cx);
        cx.notify();
    }

    /// Takes the mention out of an unsent message, when another diagram was picked elsewhere.
    pub(super) fn drop_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chips = self.chips(cx);
        if !chips.is_empty() {
            let text = without(&self.input.read(cx).value(), &chips);
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    /// Takes a diagram's name at the start of a message for a mention, also when it was pasted.
    pub(super) fn read_call(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        if self.chips(cx).is_empty()
            && let Some(range) = first_word(&text)
            && let Some(choice) = self
                .choices
                .iter()
                .find(|c| c.name == text[range.start + 1..range.end])
        {
            self.assign(choice.name.clone(), range, window, cx);
        }
    }

    /// Moves the highlight. Returns whether the list is open.
    pub(super) fn move_mention(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        let Some(mention) = &mut self.mention else {
            return false;
        };
        let count = mention.hits.len() as isize;
        mention.at = (mention.at as isize + by).rem_euclid(count) as usize;
        self.mention_scroll.scroll_to_item(mention.at);
        cx.notify();
        true
    }

    /// Picks the highlighted diagram. Returns whether the list was open.
    pub(super) fn accept_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mention) = self.mention.take() else {
            return false;
        };
        let name = self.choices[mention.hits[mention.at]].name.clone();
        self.assign(name, mention.range, window, cx);
        true
    }

    /// Closes the list and leaves the text as it is. Returns whether it was open.
    pub(super) fn dismiss_mention(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mention) = self.mention.take() else {
            return false;
        };
        self.dismissed = Some(mention.range.start);
        cx.notify();
        true
    }

    pub(super) fn mention_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mention = self.mention.as_ref()?;
        let theme = cx.theme();
        let accent = theme.sidebar_accent;
        let rows = mention.hits.iter().enumerate().map(|(row, &hit)| {
            let choice = &self.choices[hit];
            let on = row == mention.at;
            Button::new(SharedString::from(format!("mention-{}", choice.name)))
                .accessibility_label(choice.title.clone())
                .toggled(on)
                .ghost()
                .w_full()
                .h(px(34.))
                .px_2()
                .rounded(px(8.))
                .when(on, |button| button.bg(accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(mention) = &mut this.mention {
                        mention.at = row;
                    }
                    this.accept_mention(window, cx);
                }))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .text_sm()
                        .child(Icon::empty().path("icons/workflow.svg").small())
                        .child(div().flex_shrink_0().child(format!("@{}", choice.name)))
                        .child(
                            ui::note(
                                if choice.about.is_empty() {
                                    choice.title.clone()
                                } else {
                                    choice.about.clone()
                                },
                                cx,
                            )
                            .min_w_0()
                            .truncate(),
                        ),
                )
        });
        // The main page has the message box near its top, so there the list opens downwards.
        let below = self.is_home();
        Some(
            deferred(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .map(|d| {
                        if below {
                            d.top(gpui::relative(1.)).pt_2()
                        } else {
                            d.bottom(gpui::relative(1.)).pb_2()
                        }
                    })
                    .child(
                        v_flex()
                            .id("mentions")
                            .occlude()
                            .w_full()
                            .max_h(px(300.))
                            .p_1()
                            .gap(px(2.))
                            .rounded(px(14.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.popover)
                            .shadow_md()
                            .overflow_y_scroll()
                            .track_scroll(&self.mention_scroll)
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.dismiss_mention(cx);
                            }))
                            .children(rows),
                    ),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sign_that_starts_a_word_is_a_mention() {
        assert_eq!(typed("@", 1), Some(0..1));
        assert_eq!(typed("fix it #rou", 11), Some(7..11));
        assert_eq!(typed("é\n@a b", 5), Some(3..5));
        assert_eq!(typed("é\u{3000}@a", 7), Some(5..7));
        assert_eq!(typed("me@example.com", 14), None);
        assert_eq!(typed("@router then", 12), None);
        assert_eq!(typed("", 0), None);
    }

    #[test]
    fn a_message_can_start_with_a_mention() {
        assert_eq!(first_word("@compare these"), Some(0..8));
        assert_eq!(first_word("\n#compare"), Some(1..9));
        assert_eq!(first_word("ask @compare"), None);
        assert_eq!(first_word("  "), None);
    }

    #[test]
    fn a_name_that_starts_with_the_query_comes_first() {
        let choice = |name: &str, title: &str| Choice {
            name: name.into(),
            title: title.into(),
            about: String::new(),
            flow: None,
        };
        let choices = [
            choice("compare", "Compare"),
            choice("feature", "Build a feature"),
            choice("my-compare", "Mine"),
            choice("build", "Other"),
        ];
        assert_eq!(fitting(&choices, ""), [0, 1, 2, 3]);
        assert_eq!(fitting(&choices, "Com"), [0, 2]);
        assert_eq!(fitting(&choices, "build"), [3, 1]);
        assert!(fitting(&choices, "12").is_empty());
    }

    #[test]
    fn the_newest_mention_replaces_the_one_before() {
        assert_eq!(
            place("@ro", &[], &(0..3), "@router"),
            ("@router ".into(), 0)
        );
        assert_eq!(
            place("ask #co what is best", &[], &(4..7), "@compare"),
            ("ask @compare what is best".into(), 4)
        );
        let text = "@router do é it @man";
        let (text, start) = place(text, &[0..7], &(17..21), "@manager");
        assert_eq!((&*text, start), ("do é it @manager ", 9));
        assert_eq!(without(&text, &[9..17]), "do é it ");
        assert_eq!(without("ask @compare what", &[4..12]), "ask what");
    }
}
