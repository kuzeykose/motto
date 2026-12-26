mod app;
mod diagram;
mod flows;
mod github;
mod library;
mod models;
mod settings;
mod sheet;
mod theme;
mod ui;
mod usage;
mod worktrees;

use gpui::{
    App, AppContext, Bounds, KeyBinding, Menu, MenuItem, TaskExt, TitlebarOptions, WindowBounds,
    WindowOptions, actions, point, px, size,
};
use gpui_component::{Root, TitleBar};

actions!(
    motto,
    [
        Quit,
        OpenFolder,
        NewChat,
        ToggleSidebar,
        NewTab,
        CloseTab,
        ReopenTab,
        NextTab,
        PreviousTab
    ]
);

fn main() {
    let app = gpui_platform::application().with_assets(gpui_kit_assets::AllAssets);
    app.run(|cx: &mut App| {
        gpui_component::init(cx);
        theme::init(cx);
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-o", OpenFolder, None),
            KeyBinding::new("cmd-n", NewChat, None),
            KeyBinding::new("cmd-b", ToggleSidebar, None),
        ]);
        app::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.set_menus([
            Menu::new("Motto").items([MenuItem::action("Quit Motto", Quit)]),
            Menu::new("File").items([
                MenuItem::action("New Chat", NewChat),
                MenuItem::action("New Tab", NewTab),
                MenuItem::action("Open Folder…", OpenFolder),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
                MenuItem::action("Reopen Closed Tab", ReopenTab),
            ]),
            Menu::new("View").items([
                MenuItem::action("Show or Hide Sidebar", ToggleSidebar),
                MenuItem::separator(),
                MenuItem::action("Next Tab", NextTab),
                MenuItem::action("Previous Tab", PreviousTab),
            ]),
        ]);
        // Agents run in their own process groups, so they would outlive the app.
        cx.on_app_quit(|_| {
            motto_core::agents::stop_all();
            async {}
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(980.), px(600.))),
            titlebar: Some(TitlebarOptions {
                traffic_light_position: Some(point(px(16.), px(15.))),
                ..TitleBar::title_bar_options()
            }),
            ..TitleBar::window_options()
        };
        cx.open_window(options, |window, cx| {
            theme::follow_system(window, cx);
            let view = cx.new(|cx| app::Motto::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
