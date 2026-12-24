//! Around the message box: what is not committed, what to do with it, and the pull request.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::FluentBuilder,
    px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};

use super::changed::counts;
use super::{Flows, Tab};
use crate::ui;

impl Flows {
    pub fn show_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_home() {
            self.show_tab(Tab::Request, window, cx);
        }
    }

    /// Above the message box.
    pub(super) fn git_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = self.github.update(cx, |github, cx| github.line(cx));
        let act = self
            .github
            .update(cx, |github, cx| github.act_button("above", cx));
        let github = self.github.read(cx);
        // The main page has no side panel to show these in.
        let totals = github.totals().filter(|_| !self.is_home());
        let request = github.request().filter(|_| !self.is_home()).cloned();
        let (border, back) = (cx.theme().border, cx.theme().popover);
        let pill = |id: &'static str| {
            Button::new(id)
                .small()
                .ghost()
                .h(px(28.))
                .px_3()
                .rounded_full()
                .border_1()
                .border_color(border)
                .bg(back)
        };
        let changes = totals.map(|(files, added, removed)| {
            pill("git-changes")
                .accessibility_label(format!("Changes, {added} added, {removed} removed"))
                .tooltip(match files {
                    1 => "1 file is not committed".into(),
                    n => format!("{n} files are not committed"),
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_tab(Tab::Changes, window, cx);
                    this.uncommitted = true;
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .child("Changes")
                        .child(counts(added, removed, cx)),
                )
        });
        let request = request.map(|request| {
            let (word, color) = ui::request_state(&request, cx);
            let icon = match request.merged {
                true => "git-merge",
                false => "git-pull-request",
            };
            pill("git-request")
                .accessibility_label(format!("Pull request #{}, {word}", request.number))
                .tooltip(request.title.clone())
                .on_click(cx.listener(|this, _, window, cx| this.show_request(window, cx)))
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Icon::empty()
                                .path(format!("icons/{icon}.svg"))
                                .xsmall()
                                .text_color(color),
                        )
                        .child(format!("#{}", request.number))
                        .child(ui::note(word, cx).text_sm()),
                )
        });
        let any = changes.is_some() || act.is_some() || request.is_some();
        if line.is_none() && !any {
            return None;
        }
        Some(
            v_flex()
                .pb_1()
                .gap_2()
                .children(line.map(|line| div().px_3().child(line)))
                .when(any, |d| {
                    d.child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .text_sm()
                            .children(changes)
                            .children(act)
                            .children(request),
                    )
                })
                .into_any_element(),
        )
    }

    /// Below the message box: the branch, unless the chat has its own.
    pub(super) fn branch_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let below = self.is_home();
        self.github
            .update(cx, |github, cx| github.branch_button(below, cx))
    }
}
