//! `deskpin-ui`: native Rust/Rune frosted-glass multi-Bento desktop shortcut launcher.
//!
//! Zero-waste window lifecycle:
//! - Live mode starts ONLY `bento-0` (anchor window) and lazily spawns `bento-1..7`, `bento-temp`,
//!   and `settings` on demand via `rune::open_window`, completely destroying them on close (0 MB idle!).
//! - Headless `--snap` mode registers `bento-0` + `settings` so every preview scene renders cleanly.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use common::store::DeskpinStore;
use rune::AnyWindowSpec;
use tokio::sync::mpsc;

mod bento;
mod hub;
mod settings_win;
mod shell_win;
mod theme;
mod wallpaper;
#[cfg(windows)]
mod win;

/// Builds minimal `[bento-0, settings]` window specs for headless `--snap` / `--tree` verification.
fn build_headless_windows() -> Vec<AnyWindowSpec> {
    let (b0_app, _) = bento::make_anchor_app();
    let (settings_app, _) = settings_win::make_headless_app();
    vec![
        bento::make_window_spec(0, false, b0_app, None, None, None).boxed(),
        settings_win::make_headless_window_spec(settings_app).boxed(),
    ]
}

fn main() {
    // Work around Rune 21e5342b partial-damage trail on transparent DirectComposition windows
    // (also avoids allocating a per-window `Retained` full-frame copy texture!).
    // SAFETY: called at process start before any background threads exist.
    unsafe {
        std::env::set_var("RUNE_WHOLE_FRAMES", "1");
    }

    // Headless preview / verification mode: never touches singleton, desktop icons, or config files.
    if std::env::args().any(|a| a == "--snap" || a == "--tree" || a == "--script") {
        rune::run_windows(|_displays| build_headless_windows());
        return;
    }

    #[cfg(windows)]
    if let Err(e) = run_live_windows() {
        tracing::error!("deskpin-ui failed: {e:#}");
        if std::env::args().len() == 1 {
            win::show_error(&format!("{e:#}"));
        }
        std::process::exit(1);
    }

    #[cfg(not(windows))]
    {
        rune::run_windows(|_displays| build_headless_windows());
    }
}

#[cfg(windows)]
fn run_live_windows() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let service_link = win::service_arg(&args)?;
    let session = common::pipe::windows::session_id(std::process::id())?;
    let Some(instance) = win::Instance::acquire(session, service_link.is_some())? else {
        return Ok(());
    };
    let _logs = win::init_logs(session)?;

    // Only allocate the anchor `bento-0` at startup; `bento-1..7`, `bento-temp`, and `settings`
    // are opened lazily on demand and destroyed completely when closed!
    let (bento_0_app, bento_0_handle) = bento::make_anchor_app();

    let (pipe_outbox, pipe_requests) = mpsc::unbounded_channel();
    let (backend, local_store_dir) = if service_link.is_some() {
        (Some(hub::Backend::Pipe(pipe_outbox)), None)
    } else {
        let exe_dir = std::env::current_exe()
            .context("locating deskpin-ui.exe")?
            .parent()
            .context("deskpin-ui.exe has no parent")?
            .to_path_buf();
        let data_dir = exe_dir.join("data");
        (None, Some(data_dir))
    };

    let ui_hub = if let Some(data_dir) = local_store_dir {
        let store = DeskpinStore::new(&data_dir);
        let engine = common::engine::Engine::new(store)?;
        let snap = engine.snapshot();
        let local = Arc::new(std::sync::Mutex::new(hub::LocalState::from_engine(engine)));
        let h = hub::UiHub::new(Some(hub::Backend::Local(local.clone())), bento_0_handle);
        h.apply_service_msg(common::pipe::ServiceMsg::State {
            protocol: common::pipe::VERSION,
            config: snap.config,
            data_dir: snap.data_dir,
            has_pin: snap.has_pin,
            admin_unlocked: snap.admin_unlocked,
            effective_hide_desktop_icons: snap.effective_hide_desktop_icons,
        });
        hub::spawn_local_relock_watcher(&h, &local);
        h
    } else {
        hub::UiHub::new(backend, bento_0_handle)
    };

    bento::bind_hub(ui_hub.clone());
    settings_win::bind_hub(ui_hub.clone());

    let wp_hub = ui_hub.clone();
    win::set_wallpaper_notify(Arc::new(move || wp_hub.on_system_wallpaper_changed()));
    let tb_hub = ui_hub.clone();
    win::set_taskbar_created_notify(Arc::new(move || tb_hub.on_explorer_restarted()));
    let (sw, sh) = hub::screen_size();
    ui_hub.request_wallpaper_load(sw, sh, false);

    let hk_hub = ui_hub.clone();
    win::set_hotkey_notify(Arc::new(move || hk_hub.toggle_admin_from_hotkey()));

    let quit_hub = ui_hub.clone();
    let takeover = instance.listen(move || quit_hub.quit_all())?;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let pipe_worker = service_link
        .map(|(service_pid, pipe_key)| {
            let rx_hub = ui_hub.clone();
            std::thread::Builder::new()
                .name("deskpin-pipe".into())
                .spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build();
                    if let Ok(rt) = rt {
                        rt.block_on(win::run_pipe_client(
                            service_pid,
                            session,
                            pipe_key,
                            pipe_requests,
                            Arc::new(move |msg| rx_hub.apply_service_msg(msg)),
                            stop_rx,
                        ));
                    }
                })
                .context("starting Lifeline pipe thread")
        })
        .transpose()?;

    let specs = vec![
        bento::make_window_spec(0, false, bento_0_app, Some(ui_hub.clone()), None, None).boxed(),
    ];

    let run_res =
        rune::try_run_windows_with_args(rune::RunOptions::default(), Vec::new(), move |_| specs)
            .map_err(|e| anyhow!("opening Deskpin Rune windows: {e}"));

    win::uninstall_desktop_hooks();
    let _ = stop_tx.send(());
    instance.signal_exit();
    let _ = takeover.join();
    if let Some(worker) = pipe_worker {
        let _ = worker.join();
    }
    run_res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_windows_expose_bento_0_and_settings() {
        let specs = build_headless_windows();
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].key(), "bento-0");
        assert_eq!(specs[1].key(), "settings");
    }
}
