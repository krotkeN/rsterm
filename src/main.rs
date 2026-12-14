mod app;
pub mod theme;
mod ui;

use std::{borrow::Cow, io, path::PathBuf, time::Duration};

use gpui_kit::component::ThemeMode;
use gpui_kit::*;
use rsterm::ssh::runtime::SshRuntime;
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

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            app::bind_keys(cx);
            load_fonts(cx).expect("failed to register bundled fonts");
            theme::apply(mode, cx);

            gpui_kit::open_window(
                WindowOptions {
                    window_min_size: Some(size(px(680.0), px(420.0))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("rsterm".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    cx.new(|cx| WorkspaceMain::new(states_preview, vault_path, ssh, window, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });

    Ok(())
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
