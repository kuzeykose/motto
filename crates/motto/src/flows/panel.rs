//! The side panel: the picked flow as a diagram, its file, and its context.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use gpui_component::input::Editor;
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};

use super::{Flows, Tab};
use crate::diagram::Trail;
use crate::ui;

impl Flows {
    pub(super) fn side_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        // One model has no diagram to show, edit or tell something.
        let direct = self.direct.is_some();
        let has_request = self.github.read(cx).request().is_some();
        let shown = match self.tab {
            Tab::Request if !has_request => Tab::Changes,
            Tab::Diagram | Tab::Build | Tab::Edit | Tab::Context if direct => Tab::Changes,
            tab => tab,
        };
        let body = match shown {
            Tab::Diagram => self.diagram_tab(cx),
            Tab::Build => self.sheet.update(cx, |sheet, cx| sheet.build(cx)),
            Tab::Changes => self.changes_tab(cx),
            Tab::Request => self.github.update(cx, |github, cx| github.request_tab(cx)),
            Tab::History => self.history_tab(cx),
            Tab::Edit => self.sheet.read(cx).source(),
            Tab::Context => v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    ui::note(
                        "Only this flow's agents read this, after the project's shared context. \
                         Saved as you type.",
                        cx,
                    )
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(cx.theme().border),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(Editor::new(&self.context).h_full().bordered(false)),
                )
                .into_any_element(),
        };
        let problem = self
            .save_error
            .clone()
            .or_else(|| self.sheet.read(cx).problem())
            .filter(|_| !direct);
        v_flex()
            .size_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h(px(44.))
                    .px_3()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .children(
                        [
                            ("Diagram", Tab::Diagram),
                            ("Build", Tab::Build),
                            ("Changes", Tab::Changes),
                            ("Pull request", Tab::Request),
                            ("History", Tab::History),
                            ("Edit", Tab::Edit),
                            ("Context", Tab::Context),
                        ]
                        .into_iter()
                        .filter(|(_, tab)| match tab {
                            Tab::Request => has_request,
                            Tab::Changes | Tab::History => true,
                            _ => !direct,
                        })
                        .map(|(label, tab)| {
                            ui::tab(label, shown == tab).small().on_click(cx.listener(
                                move |this, _, window, cx| this.show_tab(tab, window, cx),
                            ))
                        }),
                    )
                    .child(div().flex_1())
                    .child(ui::note(self.target_name(cx), cx).truncate()),
            )
            .children(problem.map(|problem| ui::problem(problem, cx)))
            .child(body)
            .into_any_element()
    }

    fn diagram_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let idle = Trail::default();
        // Another flow may be picked while a run is shown.
        let trail = self
            .shown()
            .filter(|run| run.flow.as_ref() == Some(&self.selected))
            .map_or(&idle, |run| &run.trail);
        self.sheet.update(cx, |sheet, cx| sheet.picture(trail, cx))
    }
}
