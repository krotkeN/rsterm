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

use gpui_kit::*;
use rsterm::{
    domain::{
        settings::{AppSettings, AppThemePreference},
        theme::DEFAULT_LIGHT_THEME_ID,
        window::{
            MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, Rect, WindowMode, WindowState,
            resolve_window_state,
        },
    },
    ssh::{runtime::SshRuntime, terminal::TerminalOptions},
    storage::vault::Vault,
};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt as _, util::SubscriberInitExt as _};
use ui::WorkspaceMain;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub(crate) fn logs_dir(vault_path: Option<&Path>) -> PathBuf {
    if let Some(path) = vault_path {
        let base = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        return base.join("logs");
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("rsterm")
        .join("logs")
}

fn init_logging(vault_path: Option<&Path>) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("rsterm=info,warn"));
    let dir = logs_dir(vault_path);
    let file_layer = std::fs::create_dir_all(&dir).ok().and_then(|()| {
        tracing_appender::rolling::Builder::new()
            .rotation(tracing_appender::rolling::Rotation::DAILY)
            .filename_prefix("rsterm")
            .filename_suffix("log")
            .max_log_files(7)
            .build(&dir)
            .ok()
    });

    if let Some(appender) = file_layer {
        let (non_blocking, guard) = tracing_appender::non_blocking(appender);
        let file_fmt = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(non_blocking);
        #[cfg(debug_assertions)]
        {
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(tracing_subscriber::fmt::layer())
                .with(file_fmt)
                .try_init();
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(file_fmt)
                .try_init();
        }
        return Some(guard);
    }

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .try_init();
    None
}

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
    let _log_guard = init_logging(vault_path.as_deref());
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting rsterm");
    let states_preview = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--preview-states");
    let (saved_window, mut settings, last_view_hosts_page) = if states_preview {
        (None, AppSettings::default(), None)
    } else {
        load_saved_startup_settings(vault_path.as_deref())
    };
    if std::env::args_os().skip(1).any(|arg| arg == "--light") {
        settings.theme = AppThemePreference::Light;
        settings.ui_theme_id = DEFAULT_LIGHT_THEME_ID.into();
    }
    let settings = settings.normalized();
    let keepalive = std::env::var("RSTERM_SSH_KEEPALIVE_SECONDS")
        .ok()
        .and_then(|seconds| seconds.parse::<u64>().ok())
        .map(|seconds| (seconds > 0).then(|| Duration::from_secs(seconds)))
        .unwrap_or_else(|| settings.keepalive_duration());
    let runtime = SshRuntime::new(keepalive)?;
    let ssh = runtime.client(vault_path.clone());
    ssh.set_terminal_options(TerminalOptions::from(&settings));

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            app::bind_keys(cx);
            load_fonts(cx).expect("failed to register bundled fonts");
            let installed_fonts = cx.text_system().all_font_names();
            theme::apply_settings(&settings, &installed_fonts, cx);

            let displays: Vec<Rect> = cx
                .displays()
                .into_iter()
                .map(|display| from_gpui_bounds(display.visible_bounds()))
                .collect();
            let primary = cx
                .primary_display()
                .map(|display| from_gpui_bounds(display.visible_bounds()));
            let initial_state = resolve_window_state(saved_window, &displays, primary);
            let integrated_titlebar = !states_preview;
            let macos_titlebar = integrated_titlebar && cfg!(target_os = "macos");
            let linux_csd = integrated_titlebar && cfg!(target_os = "linux");

            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(to_gpui_window_bounds(initial_state)),
                    window_min_size: Some(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("rsterm".into()),
                        appears_transparent: integrated_titlebar,
                        traffic_light_position: macos_titlebar.then(|| {
                            let button_height = px(14.0);
                            point(
                                px(12.0),
                                (theme::metrics::TITLE_TAB_BAR_HEIGHT - button_height) / 2.0,
                            )
                        }),
                    }),
                    app_owns_titlebar_drag: macos_titlebar,
                    window_decorations: linux_csd.then_some(WindowDecorations::Client),
                    window_background: if linux_csd {
                        WindowBackgroundAppearance::Transparent
                    } else {
                        WindowBackgroundAppearance::Opaque
                    },
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    cx.new(|cx| {
                        WorkspaceMain::new(
                            states_preview,
                            vault_path,
                            settings,
                            last_view_hosts_page,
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

fn load_saved_startup_settings(
    vault_path: Option<&Path>,
) -> (Option<WindowState>, AppSettings, Option<bool>) {
    let vault = match vault_path {
        Some(path) => {
            if !path.exists() {
                return (None, AppSettings::default(), None);
            }
            Vault::open_native_at(path).ok()
        }
        None => dirs::data_local_dir()
            .map(|dir| dir.join("rsterm").join("vault.sqlite3"))
            .filter(|path| path.exists())
            .and_then(|_| Vault::open_native().ok()),
    };
    let Some(vault) = vault else {
        return (None, AppSettings::default(), None);
    };
    let window = vault.window_state().ok().flatten();
    let settings = vault.app_settings().unwrap_or_default();
    let last_view_hosts_page = vault.last_active_view_hosts_page().ok().flatten();
    (window, settings, last_view_hosts_page)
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
        include_bytes!("../assets/fonts/jetbrains-mono/JetBrainsMono.ttf").as_slice(),
        include_bytes!("../assets/fonts/jetbrains-mono/JetBrainsMono-Italic.ttf").as_slice(),
    ];
    cx.text_system()
        .add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
}
