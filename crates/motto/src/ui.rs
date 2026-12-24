//! Small pieces shared by the views.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, img, px, rgb,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, Sizable, Theme, h_flex};
use motto_core::agents::AgentKind;

pub fn agent_color(agent: AgentKind) -> Hsla {
    match agent {
        AgentKind::Claude => rgb(0xd97757),
        AgentKind::ChatGpt => rgb(0x10a37f),
        AgentKind::Grok => rgb(0x5b7fe0),
    }
    .into()
}

pub fn agent_name(agent: AgentKind) -> impl IntoElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(div().size(px(8.)).rounded_full().bg(agent_color(agent)))
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(agent.label()),
        )
}

pub fn note(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A line that says what went wrong.
pub fn problem(text: String, cx: &App) -> gpui::Div {
    div()
        .px_4()
        .py_2()
        .text_sm()
        .border_b_1()
        .border_color(cx.theme().border)
        .text_color(cx.theme().danger)
        .child(text)
}

/// Images an agent made. Clicking one opens it.
pub fn images(files: &[PathBuf], id: &str) -> Vec<AnyElement> {
    files
        .iter()
        .enumerate()
        .map(|(i, file)| {
            let path = file.clone();
            div()
                .id(SharedString::from(format!("{id}-image-{i}")))
                .cursor_pointer()
                .on_click(move |_, _, cx| cx.open_with_system(&path))
                // A set height, because GPUI keeps the image's own shape over a height limit
                // and would draw it over whatever comes next.
                .overflow_hidden()
                .child(img(file.clone()).h(px(260.)).max_w_full().rounded(px(6.)))
                .into_any_element()
        })
        .collect()
}

/// One of a few choices, where exactly one is selected.
pub fn tab(label: &'static str, selected: bool) -> Button {
    let button = Button::new(label).label(label).toggled(selected);
    if selected {
        button.secondary()
    } else {
        button.ghost()
    }
}

/// Sidebar measures, so rows line up without trial and error.
pub const ROW_HEIGHT: f32 = 32.;
/// How far a project's own rows (chats, shared context) sit in from its name.
pub const NEST: f32 = 24.;
/// Where a chat title starts inside its row.
pub const LABEL: f32 = 34.;
/// The room at the end of a row, for a status dot or a button.
pub const SLOT: f32 = 24.;

/// The end of a sidebar row. Always `SLOT` wide, so titles never move.
pub fn slot() -> gpui::Div {
    h_flex()
        .w(px(SLOT))
        .flex_shrink_0()
        .justify_center()
        .items_center()
}

/// One row of the sidebar. `icon` is a name from <https://lucide.dev>.
pub fn row(id: impl Into<SharedString>, icon: &str, label: impl Into<SharedString>) -> Button {
    row_with_hint(id, icon, label, None)
}

/// A row with a small muted `hint` after the label, such as the parent folder.
pub fn row_with_hint(
    id: impl Into<SharedString>,
    icon: &str,
    label: impl Into<SharedString>,
    hint: Option<(String, Hsla)>,
) -> Button {
    let label = label.into();
    // VoiceOver gets the whole hint, which the row may have to cut short.
    let spoken = match &hint {
        Some((hint, _)) => SharedString::from(format!("{label}, {hint}")),
        None => label.clone(),
    };
    Button::new(id.into())
        .accessibility_label(spoken)
        .ghost()
        .w_full()
        .h(px(ROW_HEIGHT))
        .px_2()
        .rounded(px(8.))
        // A button centers its own icon and label, so fill it with a row instead.
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(10.))
                .text_size(px(14.))
                .child(Icon::empty().path(format!("icons/{icon}.svg")).small())
                .child(div().min_w_0().truncate().child(label))
                .children(hint.map(|(hint, color)| {
                    // Cut short with "…" when the row is narrow. The tooltip has the full path.
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(color)
                        .child(hint)
                })),
        )
}

/// A sidebar row without an icon, lined up with the labels of rows that have one.
pub fn text_row(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    Button::new(id.into())
        .accessibility_label(label.clone())
        .ghost()
        .w_full()
        .h(px(ROW_HEIGHT))
        .rounded(px(8.))
        .child(
            div()
                .w_full()
                .min_w_0()
                .pl(px(NEST))
                .text_size(px(14.))
                .truncate()
                .child(label),
        )
}

/// A quiet row for an action, such as "Show more". It does not look like a chat.
pub fn action_row(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    Button::new(id.into())
        .accessibility_label(label.clone())
        .ghost()
        .w_full()
        .h(px(28.))
        .rounded(px(8.))
        .child(
            div()
                .w_full()
                .min_w_0()
                .pl(px(NEST))
                .text_size(px(12.))
                .truncate()
                .child(label),
        )
}

/// A small button that is only an icon. `about` says what it does.
pub fn icon_button(id: impl Into<SharedString>, icon: &str, about: &'static str) -> Button {
    Button::new(id.into())
        .icon(Icon::empty().path(format!("icons/{icon}.svg")))
        .accessibility_label(about)
        .tooltip(about)
        .xsmall()
        .ghost()
}

/// Clear until the row `group` is hovered or the button has the keyboard focus. Clear rather
/// than hidden, so VoiceOver can still press it.
pub fn hidden_until(button: Button, group: SharedString) -> Button {
    button
        .opacity(0.)
        .group_hover(group, |style| style.opacity(1.))
        .in_focus(|style| style.opacity(1.))
}

/// Lets a header move the window, as a title bar would.
pub fn moves_window(header: gpui::Div) -> gpui::Div {
    header.on_mouse_down(MouseButton::Left, |event, window, _| {
        if event.click_count == 2 {
            window.titlebar_double_click();
        } else {
            window.start_window_move();
        }
    })
}

/// Follows the system's light or dark mode, with a sidebar darker than the page.
pub fn set_theme(window: &mut Window, cx: &mut App) {
    Theme::change(window.appearance(), Some(window), cx);
    Theme::update(cx, |theme| {
        if theme.is_dark() {
            // Not quite black, so the parts and the lines between them can be told apart.
            theme.background = rgb(0x161616).into();
            theme.sidebar = rgb(0x1e1e1e).into();
            theme.popover = rgb(0x202020).into();
            theme.border = rgb(0x3a3a3a).into();
            theme.sidebar_accent = rgb(0x303030).into();
            theme.secondary = rgb(0x2b2b2b).into();
            theme.secondary_hover = rgb(0x353535).into();
            theme.accent = rgb(0x303030).into();
        } else {
            theme.background = rgb(0xf8f8f8).into();
            theme.sidebar = rgb(0xe9e9e9).into();
            // Dark enough to show next to the sidebar too.
            theme.border = rgb(0xd4d4d4).into();
            theme.sidebar_accent = rgb(0xd9d9d9).into();
            theme.secondary = rgb(0xebebeb).into();
            theme.secondary_hover = rgb(0xe0e0e0).into();
            theme.accent = rgb(0xe0e0e0).into();
        }
        // The text editors have a background of their own. They look the same as the page.
        let background = theme.background;
        let editors = std::sync::Arc::make_mut(&mut theme.highlight_theme);
        editors.style.editor_background = Some(background);
        // Buttons read these copies.
        theme.tokens.secondary = theme.secondary.into();
        theme.tokens.secondary_hover = theme.secondary_hover.into();
        theme.tokens.accent = theme.accent.into();
    });
}
