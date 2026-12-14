#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
pub mod theme;
mod ui;

use std::{
    borrow::Cow,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui_kit::component::ThemeMode;
use gpui_kit::*;
use rsterm::{
    domain::window::{
        DEFAULT_TERMINAL_FONT_SIZE, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, Rect, WindowMode,
        WindowState, clamp_terminal_font_size, resolve_window_state,
    },
    ssh::runtime::SshRuntime,
    storage::vault::Vault,
};
use ui::WorkspaceMain;

fn main() -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let vault_path = std::env::var_os("RSTERM_VAULT_PATH").map(PathBuf::from);
    if vault_path
        .as_ref()
        .is_some_and(|path| path.as_os_str().is_empty())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "RSTERM_VAULT_PATH must name a SQLite file.",
        )
        .into());
    }
    tracing_subscriber::fmt().try_init()?;
    let keepalive = std::env::var("RSTERM_SSH_KEEPALIVE_SECONDS")
        .ok()
        .and_then(|seconds| seconds.parse::<u64>().ok())
        .unwrap_or(15);
    let runtime = SshRuntime::new((keepalive > 0).then(|| Duration::from_secs(keepalive)))?;
    let ssh = runtime.client(vault_path.clone());

    let mode = if std::env::args_os().skip(1).any(|arg| arg == "--light") {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    let states_preview = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--preview-states");
    let (saved_window, terminal_font_size) = if states_preview {
        (None, DEFAULT_TERMINAL_FONT_SIZE)
    } else {
        load_saved_startup_settings(vault_path.as_deref())
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            app::bind_keys(cx);
            load_fonts(cx).expect("failed to register bundled fonts");
            theme::apply(mode, cx);

            let displays: Vec<Rect> = cx
                .displays()
                .into_iter()
                .map(|display| from_gpui_bounds(display.visible_bounds()))
                .collect();
            let primary = cx
                .primary_display()
                .map(|display| from_gpui_bounds(display.visible_bounds()));
            let initial_state = resolve_window_state(saved_window, &displays, primary);

            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(to_gpui_window_bounds(initial_state)),
                    window_min_size: Some(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("rsterm".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    cx.new(|cx| {
                        WorkspaceMain::new(
                            states_preview,
                            vault_path,
                            terminal_font_size,
                            ssh,
                            window,
                            cx,
                        )
                    })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });

    Ok(())
}

fn load_saved_startup_settings(vault_path: Option<&Path>) -> (Option<WindowState>, f32) {
    let vault = match vault_path {
        Some(path) => {
            if !path.exists() {
                return (None, DEFAULT_TERMINAL_FONT_SIZE);
            }
            Vault::open_native_at(path).ok()
        }
        None => dirs::data_local_dir()
            .map(|dir| dir.join("rsterm").join("vault.sqlite3"))
            .filter(|path| path.exists())
            .and_then(|_| Vault::open_native().ok()),
    };
    let Some(vault) = vault else {
        return (None, DEFAULT_TERMINAL_FONT_SIZE);
    };
    let window = vault.window_state().ok().flatten();
    let font_size = vault
        .terminal_font_size()
        .ok()
        .flatten()
        .map_or(DEFAULT_TERMINAL_FONT_SIZE, clamp_terminal_font_size);
    (window, font_size)
}

fn from_gpui_bounds(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    }
}

fn to_gpui_window_bounds(state: WindowState) -> WindowBounds {
    let bounds = Bounds::new(
        point(px(state.bounds.x), px(state.bounds.y)),
        size(px(state.bounds.width), px(state.bounds.height)),
    );
    match state.mode {
        WindowMode::Windowed => WindowBounds::Windowed(bounds),
        WindowMode::Maximized => WindowBounds::Maximized(bounds),
        WindowMode::Fullscreen => WindowBounds::Fullscreen(bounds),
    }
}

fn load_fonts(cx: &App) -> Result<()> {
    let fonts = [
        include_bytes!("../assets/fonts/inter/Inter.ttf").as_slice(),
        include_bytes!("../assets/fonts/inter/Inter-Italic.ttf").as_slice(),
        include_bytes!("../assets/fonts/jetbrains-mono/JetBrainsMono.ttf").as_slice(),
        include_bytes!("../assets/fonts/jetbrains-mono/JetBrainsMono-Italic.ttf").as_slice(),
    ];
    cx.text_system()
        .add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
}
