#![forbid(unsafe_code)]

mod app;
mod config;
mod context_menu;
mod editor;
mod format;
mod i18n;
mod keymap;
mod palette;
mod pdf_view;
mod preview;
mod search_ui;
mod tabs;
mod theme;
mod tree;
mod watcher;

use gpui::{
    App, AppContext, Bounds, QuitMode, SharedString, TaskExt, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use gpui_platform::application;

use crate::app::AppShell;
use crate::config::Config;
use crate::i18n::{TextKey, tr};

fn main() {
    let language = Config::load().language;
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            keymap::bind_keys(cx);
            let title = SharedString::from(tr(language, TextKey::AppTitle));
            let bounds = Bounds::centered(None, size(px(1100.0), px(720.0)), cx);
            cx.open_window(
                WindowOptions {
                    titlebar: Some(TitlebarOptions {
                        title: Some(title),
                        appears_transparent: false,
                        ..Default::default()
                    }),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    app_id: Some("notes".to_string()),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| AppShell::new(window, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
