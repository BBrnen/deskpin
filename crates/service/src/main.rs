//! `deskpin-service`: LocalSystem Windows Service + 1-second Lifeline watchdog + protected config/vault owner.
//! Subcommands:
//!   console (or double-click default)  run in terminal using `<exe_dir>\data\`
//!   service                            started by Windows SCM using `%ProgramData%\Deskpin\`
//!   install                            register auto-start service with 1s/2s/5s SCM failure recovery
//!   uninstall                          stop/remove service and restore Windows desktop icons
//!   set-pin <pin>                      set or reset the 4-12 digit Admin PIN

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use common::auth::{hash_pin, pin_ok};
use common::engine::Engine;
use common::pipe::UiMsg;
use common::store::DeskpinStore;
use tokio::sync::{mpsc, watch};
use tracing_appender::non_blocking::WorkerGuard;

mod desktop;
#[cfg(windows)]
mod lifeline;
mod watcher;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    Console,
    #[cfg(windows)]
    Service,
}

const USAGE: &str =
    "usage: deskpin-service [console | install | uninstall | service | set-pin <4-12 digits>]
  console         run in this terminal with portable data\\ folder (also default on double-click)
  install         register and start the Deskpin Windows service with SCM recovery (run as Admin)
  uninstall       stop and remove the service and restore Windows desktop icons (run as Admin)
  service         used by Windows SCM to run the LocalSystem service
  set-pin <pin>   set or reset the Admin PIN (4-12 digits)";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.as_slice() {
        [] => report(run_console()),
        [cmd] if cmd == "console" => report(run_console()),
        #[cfg(windows)]
        [cmd] if cmd == "service" => report(win::run_service()),
        #[cfg(windows)]
        [cmd] if cmd == "install" => report(win::install()),
        #[cfg(windows)]
        [cmd] if cmd == "uninstall" => report(win::uninstall()),
        [cmd, pin] if cmd == "set-pin" => report(run_set_pin(pin, false)),
        [cmd, pin, flag] if cmd == "set-pin" && flag == "--service" => {
            report(run_set_pin(pin, true))
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    };
    if code != 0 && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        eprintln!("\nPress Enter to close this window.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    std::process::exit(code);
}

fn report(result: Result<()>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e:#}");
            1
        }
    }
}

fn exe_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locating deskpin-service.exe")?;
    Ok(exe
        .parent()
        .context("deskpin-service.exe has no parent directory")?
        .to_path_buf())
}

fn program_data_dir() -> PathBuf {
    let base = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    PathBuf::from(base).join("Deskpin")
}

fn data_dir_for(exe_dir: &Path, mode: LaunchMode) -> PathBuf {
    match mode {
        LaunchMode::Console => exe_dir.join("data"),
        #[cfg(windows)]
        LaunchMode::Service => program_data_dir(),
    }
}

fn init_logs(log_root: &Path, to_terminal: bool) -> Result<WorkerGuard> {
    use tracing_subscriber::fmt::writer::{BoxMakeWriter, MakeWriterExt};
    let dir = log_root.join("logs");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let file = tracing_appender::rolling::daily(&dir, "deskpin-service.log");
    let (file, guard) = tracing_appender::non_blocking(file);
    let writer = if to_terminal {
        BoxMakeWriter::new(file.and(std::io::stdout))
    } else {
        BoxMakeWriter::new(file)
    };
    tracing_subscriber::fmt()
        .with_writer(writer)
        .try_init()
        .map_err(|e| anyhow!("starting service log: {e}"))?;
    Ok(guard)
}

fn run_set_pin(pin: &str, force_service_dir: bool) -> Result<()> {
    if !pin_ok(pin) {
        bail!("PIN must be 4 to 12 digits");
    }
    let service_dir = program_data_dir();
    let use_service_dir = force_service_dir || service_dir.join("deskpin.toml").is_file();
    let dir = if use_service_dir {
        service_dir
    } else {
        exe_dir()?.join("data")
    };
    let store = DeskpinStore::new(&dir);
    let mut cfg = store.load_or_init()?;
    cfg.admin_pin_hash = Some(hash_pin(pin)?);
    store.save(&cfg)?;
    println!("Admin PIN updated in {}", store.config_path().display());
    if use_service_dir {
        println!("If DeskpinService is currently running, restart it to apply the new PIN.");
    }
    Ok(())
}

fn run_console() -> Result<()> {
    let dir = exe_dir()?;
    let data = data_dir_for(&dir, LaunchMode::Console);
    let _logs = init_logs(&dir, true)?;
    tracing::info!(
        "Deskpin service starting in console mode (data: {})",
        data.display()
    );
    run_daemon(&dir, &data, LaunchMode::Console, async {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("Ctrl+C received: stopping Deskpin");
    })
}

fn run_daemon(
    exe_dir: &Path,
    data_dir: &Path,
    mode: LaunchMode,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    let store = DeskpinStore::new(data_dir);
    store.ensure_dirs()?;
    // Sweep any leftover volatile temp icon folder from an earlier crash/power-cut.
    let temp_icons_dir = data_dir.join("temp_icons");
    if temp_icons_dir.exists() {
        let _ = std::fs::remove_dir_all(&temp_icons_dir);
    }

    let mut engine = Engine::new(store)?;
    let (snap_tx, snap_rx) = watch::channel(engine.snapshot());
    #[cfg(windows)]
    let (req_tx, mut req_rx) = mpsc::channel::<lifeline::InboundRequest>(32);
    #[cfg(not(windows))]
    let (req_tx, mut req_rx) = mpsc::channel::<(UiMsg, Vec<PathBuf>)>(32);
    let (dirs_tx, mut dirs_rx) = watch::channel::<Vec<PathBuf>>(Vec::new());
    let (watch_tx, mut watch_rx) = mpsc::unbounded_channel::<()>();
    let mut active_watch: Option<watcher::SessionDesktopWatch> = None;

    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting async runtime")?
        .block_on(async {
            let state_loop = async {
                let mut debounce: Option<tokio::time::Instant> = None;
                loop {
                    let relock_wait = async {
                        match engine.admin_deadline() {
                            Some(deadline) => {
                                tokio::time::sleep_until(tokio::time::Instant::from_std(deadline))
                                    .await
                            }
                            None => std::future::pending().await,
                        }
                    };
                    let debounce_wait = async {
                        match debounce {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending().await,
                        }
                    };
                    tokio::select! {
                        Some(req) = req_rx.recv() => {
                            #[cfg(windows)]
                            let (msg, dirs) = (req.msg, req.desktop_dirs);
                            #[cfg(not(windows))]
                            let (msg, dirs) = req;
                            let was_unlocked = engine.snapshot().admin_unlocked;
                            let dismissed_path = match &msg {
                                UiMsg::DismissTempShortcut { temp_id, .. } if was_unlocked => {
                                    engine.take_temp_shortcut_path(temp_id)
                                }
                                _ => None,
                            };
                            let dismissed_all = matches!(&msg, UiMsg::DismissAllTempShortcuts { .. }) && was_unlocked;
                            let is_universal = matches!(&msg, UiMsg::UpdateUniversal { .. });
                            let is_import = matches!(&msg, UiMsg::ImportShortcut { .. });
                            engine.handle(msg, &dirs, Instant::now());
                            if let Some(w) = active_watch.as_mut() {
                                if let Some(p) = dismissed_path {
                                    w.dismiss_path(&p);
                                }
                                if dismissed_all {
                                    w.dismiss_all();
                                }
                                if is_universal || is_import {
                                    w.sync_into_engine(&mut engine);
                                }
                            }
                            let _ = snap_tx.send(engine.snapshot());
                        }
                        Ok(()) = dirs_rx.changed() => {
                            let new_dirs = dirs_rx.borrow_and_update().clone();
                            let same_dirs = active_watch
                                .as_ref()
                                .is_some_and(|w| w.dirs() == new_dirs.as_slice());
                            if !same_dirs {
                                if let Some(mut old) = active_watch.take() {
                                    old.shutdown_cleanup(engine.clean_temp_on_exit());
                                }
                                engine.clear_temp_shortcuts();
                                debounce = None;
                                if !new_dirs.is_empty() {
                                    active_watch = Some(watcher::SessionDesktopWatch::start(
                                        new_dirs,
                                        watch_tx.clone(),
                                    ));
                                }
                                let _ = snap_tx.send(engine.snapshot());
                            }
                        }
                        Some(()) = watch_rx.recv() => {
                            while watch_rx.try_recv().is_ok() {}
                            debounce = Some(tokio::time::Instant::now() + watcher::DEBOUNCE_DELAY);
                        }
                        _ = debounce_wait => {
                            debounce = None;
                            if let Some(w) = active_watch.as_mut()
                                && w.sync_into_engine(&mut engine)
                            {
                                let _ = snap_tx.send(engine.snapshot());
                            }
                        }
                        _ = relock_wait => {
                            if engine.check_idle_relock(Instant::now()) {
                                let _ = snap_tx.send(engine.snapshot());
                            }
                        }
                    }
                }
            };

            #[cfg(windows)]
            let lifeline_task = lifeline::run(exe_dir, mode, snap_rx, req_tx, dirs_tx);
            #[cfg(not(windows))]
            let lifeline_task = {
                let _ = (exe_dir, mode, snap_rx, req_tx, dirs_tx);
                std::future::pending::<Result<()>>()
            };

            tokio::select! {
                _ = state_loop => Ok(()),
                res = lifeline_task => res,
                _ = stop => Ok(()),
            }
        });

    if let Some(mut w) = active_watch.take() {
        w.shutdown_cleanup(engine.clean_temp_on_exit());
    }
    if temp_icons_dir.exists() {
        let _ = std::fs::remove_dir_all(&temp_icons_dir);
    }
    result
}

#[cfg(windows)]
mod win {
    use std::ffi::{OsStr, OsString};
    use std::time::Duration;

    use anyhow::{Context, Result};
    use windows_service::service::{
        ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
        ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
        ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    use windows_service::{define_windows_service, service_dispatcher};

    use super::{LaunchMode, data_dir_for, desktop, exe_dir, init_logs, lifeline, run_daemon};

    const SERVICE_NAME: &str = "DeskpinService";

    define_windows_service!(ffi_service_main, service_main);

    pub fn run_service() -> Result<()> {
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)
            .context("only Windows SCM can start `service`; use `console` in a terminal")
    }

    fn service_main(_args: Vec<OsString>) {
        let Ok(dir) = exe_dir() else { return };
        let data = data_dir_for(&dir, LaunchMode::Service);
        let Ok(_logs) = init_logs(&data, false) else {
            return;
        };
        if let Err(e) = run_as_service(&dir, &data) {
            tracing::error!("Deskpin service failed: {e:#}");
        }
    }

    fn run_as_service(exe_dir: &std::path::Path, data_dir: &std::path::Path) -> Result<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut tx = Some(tx);
        let status =
            service_control_handler::register(SERVICE_NAME, move |control| match control {
                ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
                    if let Some(tx) = tx.take() {
                        let _ = tx.send(());
                    }
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            })?;
        let report = |state: ServiceState, controls: ServiceControlAccept, exit: u32| {
            status.set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: controls,
                exit_code: ServiceExitCode::Win32(exit),
                checkpoint: 0,
                wait_hint: Duration::default(),
                process_id: None,
            })
        };
        let running = ServiceControlAccept::STOP
            | ServiceControlAccept::SHUTDOWN
            | ServiceControlAccept::PRESHUTDOWN;
        report(ServiceState::Running, running, 0)?;
        let result = run_daemon(exe_dir, data_dir, LaunchMode::Service, async {
            let _ = rx.await;
            tracing::info!("SCM asked DeskpinService to stop");
        });
        let exit = if result.is_ok() { 0 } else { 1 };
        report(ServiceState::Stopped, ServiceControlAccept::empty(), exit)?;
        result
    }

    pub fn install() -> Result<()> {
        let manager = ServiceManager::local_computer(
            None::<&str>,
            ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
        )
        .context("opening Windows Service Manager (run as Administrator)")?;
        let info = ServiceInfo {
            name: SERVICE_NAME.into(),
            display_name: "Deskpin Desktop Launcher Service".into(),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: std::env::current_exe()?,
            launch_arguments: vec!["service".into()],
            dependencies: vec![],
            account_name: None, // LocalSystem
            account_password: None,
        };
        let service = manager
            .create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::START)
            .context("creating DeskpinService (already installed? run `uninstall` first)")?;
        service.set_description(
            "Keeps Deskpin desktop launcher Bentos alive and protects café shortcut configuration.",
        )?;
        // SCM failure recovery: restart after 1s, 2s, 5s on crash or force-kill.
        service.update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 60 * 60)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![
                ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay: Duration::from_secs(1),
                },
                ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay: Duration::from_secs(2),
                },
                ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay: Duration::from_secs(5),
                },
            ]),
        })?;
        service.set_failure_actions_on_non_crash_failures(true)?;
        service
            .start(&[] as &[&OsStr])
            .context("starting DeskpinService")?;
        println!("Installed and started {SERVICE_NAME} with 1s/2s/5s SCM recovery.");
        Ok(())
    }

    pub fn uninstall() -> Result<()> {
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .context("opening Windows Service Manager (run as Administrator)")?;
        let service = manager
            .open_service(
                SERVICE_NAME,
                ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
            )
            .context("opening DeskpinService (not installed?)")?;
        if service.query_status()?.current_state != ServiceState::Stopped {
            let _ = service.stop();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if service.query_status()?.current_state == ServiceState::Stopped {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        }
        service.delete()?;
        // Always restore Windows desktop icons after stopping the service so the owner is never stranded.
        let console_sid = lifeline::target(LaunchMode::Service)
            .ok()
            .flatten()
            .map(|t| t.user_sid);
        desktop::restore_desktop_icons_now(console_sid.as_deref());
        println!("Stopped and removed {SERVICE_NAME}, and restored Windows desktop icons.");
        Ok(())
    }
}
