//! Motto's own colors: Paper when the system is light, Graphite when it is dark.

use std::rc::Rc;

use gpui::{App, Window};
use gpui_component::{Theme, ThemeConfig, ThemeConfigColors, ThemeMode};
use serde_json::{Map, Value, json};

/// Both themes, by what each color is for.
const THEMES: &str = include_str!("../../../assets/themes.json");

/// What the interface library calls each color.
fn colors(theme: &Map<String, Value>) -> Result<ThemeConfigColors, serde_json::Error> {
    let color = |name: &str| theme.get(name).cloned().unwrap_or_default();
    serde_json::from_value(json!({
        "background": color("canvas"),
        "foreground": color("text"),
        "border": color("line"),
        // A little stronger than a line. The theme's "control" was too harsh on the page.
        "input.border": color("box"),
        "ring": color("focus"),
        "muted.background": color("inset"),
        "muted.foreground": color("muted"),
        "popover.background": color("panel"),
        "secondary.background": color("inset"),
        "secondary.hover.background": color("under-pointer"),
        "secondary.active.background": color("line"),
        // It shows on the page as well as on the sidebar.
        "accent.background": color("under-pointer"),
        "sidebar.background": color("inset"),
        "sidebar.accent.background": color("current-row"),
        // Small orange text and lines. The brand color itself is too bright for those.
        "primary.background": color("accent"),
        "primary.foreground": color("canvas"),
        // A soft orange. The full brand color was the loudest thing on every page.
        "button.primary.background": color("selected"),
        "button.primary.foreground": color("accent"),
        "button.primary.hover.background": color("button-hover"),
        "button.primary.active.background": color("button-pressed"),
        "button.background": color("panel"),
        "button.hover.background": color("inset"),
        "button.active.background": color("line"),
        "success.background": color("success"),
        "warning.background": color("warning"),
        "danger.background": color("error"),
        "info.background": color("build"),
        "base.red": color("error"),
        "base.green": color("success"),
        "base.yellow": color("warning"),
        "base.blue": color("build"),
        "base.magenta": color("review"),
        "base.cyan": color("analyze"),
    }))
}

fn config(name: &str, mode: ThemeMode, base: &ThemeConfig) -> Rc<ThemeConfig> {
    let themes: Map<String, Value> = serde_json::from_str(THEMES).expect("a tested file");
    let theme = themes[name].as_object().expect("a tested file");
    // Code keeps the colors it had.
    let mut config = base.clone();
    config.name = name.to_owned().into();
    config.mode = mode;
    config.colors = colors(theme).expect("a tested file");
    Rc::new(config)
}

/// Has to run before the first window opens.
pub fn init(cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.light_theme = config("paper", ThemeMode::Light, &theme.light_theme);
        theme.dark_theme = config("graphite", ThemeMode::Dark, &theme.dark_theme);
    });
}

/// Follows the system's light or dark mode.
pub fn follow_system(window: &mut Window, cx: &mut App) {
    Theme::change(window.appearance(), Some(window), cx);
    Theme::update(cx, |theme| {
        // The text editors have a background of their own. They look the same as the page.
        let (background, line) = (theme.background, theme.muted);
        let editors = std::sync::Arc::make_mut(&mut theme.highlight_theme);
        editors.style.editor_background = Some(background);
        editors.style.editor_active_line = Some(line);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_color_is_there() {
        let themes: Map<String, Value> = serde_json::from_str(THEMES).unwrap();
        for name in ["paper", "graphite"] {
            let theme = themes[name].as_object().unwrap();
            for (key, color) in theme {
                let hex = color.as_str().unwrap().strip_prefix('#').unwrap();
                assert!(
                    u32::from_str_radix(hex, 16).is_ok() && hex.len() == 6,
                    "{key}"
                );
            }
            // A name that is missing or misspelled, here or there, would leave a color out.
            let used = serde_json::to_value(colors(theme).unwrap()).unwrap();
            let used = used.as_object().unwrap().values();
            assert_eq!(used.filter(|color| color.is_string()).count(), 33, "{name}");
        }
    }
}
