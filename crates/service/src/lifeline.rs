//! Session-0 -> active console user launcher, 1-second watchdog, and PID-authenticated Named Pipe.

use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::ptr::{null, null_mut};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use common::pipe::windows::{
    SecurityDescriptor, check, current_token, logon_sid, owned, pipe_key, pipe_name, session_id,
    user_sid, wide,
};
use common::pipe::{self, MAX_FRAME_BYTES, ServiceMsg, TempShortcut, UiMsg, VERSION};
use tokio::io::{AsyncRead, ReadHalf};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::{mpsc, watch};
use windows_sys::Win32::Foundation::{ERROR_NO_TOKEN, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows_sys::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, PROCESS_INFORMATION, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};

use crate::LaunchMode;
use crate::desktop;
use common::engine::Snapshot;

const EVERY: Duration = Duration::from_secs(1);
const HANDSHAKE: Duration = Duration::from_secs(5);
const PIPE_IO_TIMEOUT: Duration = Duration::from_secs(5);
const PIPE_BUFFER: u32 = MAX_FRAME_BYTES as u32 + 4;

/// Active interactive Windows user targeted by the Session-0 launcher.
pub struct Target {
    pub session: u32,
    pub logon: String,
    pub user_sid: String,
    pub desktop_dirs: Vec<PathBuf>,
    pub token: OwnedHandle,
}

pub fn target(mode: LaunchMode) -> Result<Option<Target>> {
    let (session, token) = match mode {
        LaunchMode::Console => (session_id(std::process::id())?, current_token()?),
        LaunchMode::Service => {
            // SAFETY: WTS returns a primary token owned by this caller.
            let session = unsafe { WTSGetActiveConsoleSessionId() };
            if session == u32::MAX || session == 0 {
                return Ok(None);
            }
            let mut raw = null_mut();
            if unsafe { WTSQueryUserToken(session, &mut raw) } == 0 {
                let e = std::io::Error::last_os_error();
                if e.raw_os_error() == Some(ERROR_NO_TOKEN as i32) {
                    return Ok(None);
                }
                return Err(e)
                    .context("querying active console user (service must run as LocalSystem)");
            }
            (session, unsafe { owned(raw)? })
        }
    };
    if session == 0 {
        bail!("console mode requires an interactive desktop session, not Session 0");
    }
    let logon = logon_sid(&token)?;
    let sid = user_sid(&token)?;
    let desktop_dirs = desktop::desktop_dirs_for_token(Some(&token));
    Ok(Some(Target {
        session,
        logon,
        user_sid: sid,
        desktop_dirs,
        token,
    }))
}

pub struct InboundRequest {
    pub msg: UiMsg,
    pub desktop_dirs: Vec<PathBuf>,
}

/// Runs the 1-second Lifeline watchdog and Named Pipe server until cancelled.
pub async fn run(
    exe_dir: &Path,
    mode: LaunchMode,
    feed: watch::Receiver<Snapshot>,
    to_service: mpsc::Sender<InboundRequest>,
    desktop_dirs_tx: watch::Sender<Vec<PathBuf>>,
) -> Result<()> {
    let ui_exe = exe_dir.join("deskpin-ui.exe");
    if !ui_exe.is_file() {
        bail!(
            "deskpin-ui.exe must sit beside deskpin-service.exe in {}",
            exe_dir.display()
        );
    }
    let mut active: Option<Active> = None;
    let mut last_reg_applied: Option<(String, bool)> = None;
    let mut last_watched_logon: Option<(u32, String)> = None;
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        every.tick().await;
        match target(mode) {
            Ok(wanted) => {
                // Keep registry HideIcons and the desktop watcher synchronized for the active user.
                if let Some(u) = &wanted {
                    let logon_key = (u.session, u.logon.clone());
                    if last_watched_logon.as_ref() != Some(&logon_key) {
                        last_watched_logon = Some(logon_key);
                        let _ = desktop_dirs_tx.send(u.desktop_dirs.clone());
                    }
                    let hide = feed.borrow().effective_hide_desktop_icons;
                    let key = (u.user_sid.clone(), hide);
                    if last_reg_applied.as_ref() != Some(&key) {
                        let sid_arg = match mode {
                            LaunchMode::Service => Some(u.user_sid.as_str()),
                            LaunchMode::Console => None,
                        };
                        if let Err(e) = desktop::set_hide_desktop_icons_registry(sid_arg, hide) {
                            tracing::warn!("updating HideIcons registry: {e}");
                        } else {
                            last_reg_applied = Some(key);
                        }
                    }
                } else if last_watched_logon.take().is_some() {
                    let _ = desktop_dirs_tx.send(Vec::new());
                }
                let keep = match (&mut active, &wanted) {
                    (Some(act), Some(w)) => {
                        same_logon(act.session, &act.logon, w.session, &w.logon)
                            && act.process.running()?
                            && !act.pipe.is_finished()
                    }
                    _ => false,
                };
                if !keep {
                    stop_active(&mut active).await;
                    if let Some(w) = wanted {
                        match Active::launch(
                            exe_dir,
                            &ui_exe,
                            mode,
                            w,
                            feed.clone(),
                            to_service.clone(),
                        ) {
                            Ok(child) => active = Some(child),
                            Err(e) => {
                                tracing::error!("Lifeline launch failed (retry in 1 s): {e:#}")
                            }
                        }
                    }
                }
            }
            Err(e) => {
                stop_active(&mut active).await;
                tracing::warn!("Lifeline waiting for interactive user: {e:#}");
            }
        }
    }
}

async fn stop_active(active: &mut Option<Active>) {
    if let Some(mut old) = active.take() {
        old.pipe.abort();
        let _ = (&mut old.pipe).await;
    }
}

fn same_logon(old_session: u32, old_logon: &str, session: u32, logon: &str) -> bool {
    old_session == session && old_logon == logon
}

struct Active {
    session: u32,
    logon: String,
    process: Process,
    pipe: tokio::task::JoinHandle<()>,
}

impl Active {
    fn launch(
        dir: &Path,
        exe: &Path,
        mode: LaunchMode,
        user: Target,
        feed: watch::Receiver<Snapshot>,
        to_service: mpsc::Sender<InboundRequest>,
    ) -> Result<Self> {
        let key = pipe_key();
        let name = pipe_name(user.session, key);
        let listener = create_pipe(&name, &user.logon, true);
        let process = Process::launch(dir, exe, mode, &user.token, key)?;
        let pid = process.id();
        tracing::info!(
            "Lifeline launched deskpin-ui PID {pid} in session {}",
            user.session
        );
        let pipe = tokio::spawn(serve(
            listener,
            name,
            user.logon.clone(),
            pid,
            user.desktop_dirs,
            feed,
            to_service,
        ));
        Ok(Self {
            session: user.session,
            logon: user.logon,
            process,
            pipe,
        })
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.pipe.abort();
    }
}

fn create_pipe(name: &str, logon: &str, first: bool) -> Result<NamedPipeServer> {
    let security = SecurityDescriptor::for_logon(logon, true)?;
    let mut attrs = security.attributes();
    // SAFETY: attrs and its descriptor remain alive through the Win32 call.
    Ok(unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .max_instances(2)
            .in_buffer_size(PIPE_BUFFER)
            .out_buffer_size(PIPE_BUFFER)
            .create_with_security_attributes_raw(
                name,
                (&mut attrs as *mut windows_sys::Win32::Security::SECURITY_ATTRIBUTES).cast(),
            )?
    })
}

enum Process {
    Console(Child),
    Service { handle: OwnedHandle, pid: u32 },
}

impl Process {
    fn launch(
        dir: &Path,
        exe: &Path,
        mode: LaunchMode,
        token: &OwnedHandle,
        key: u64,
    ) -> Result<Self> {
        let svc_pid = std::process::id().to_string();
        let key_hex = format!("{key:016x}");
        match mode {
            LaunchMode::Console => Ok(Self::Console(
                Command::new(exe)
                    .args(["--service-pid", &svc_pid, "--pipe-key", &key_hex])
                    .current_dir(dir)
                    .spawn()
                    .context("starting deskpin-ui.exe")?,
            )),
            LaunchMode::Service => {
                let cmd = format!(
                    "\"{}\" --service-pid {svc_pid} --pipe-key {key_hex}",
                    exe.display()
                );
                let (handle, pid) = spawn_as_user(token, exe, &cmd, dir)
                    .context("launching deskpin-ui.exe into winsta0\\default")?;
                Ok(Self::Service { handle, pid })
            }
        }
    }

    fn id(&self) -> u32 {
        match self {
            Self::Console(c) => c.id(),
            Self::Service { pid, .. } => *pid,
        }
    }

    fn running(&mut self) -> Result<bool> {
        match self {
            Self::Console(c) => Ok(c.try_wait()?.is_none()),
            Self::Service { handle, .. } => {
                match unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } {
                    WAIT_TIMEOUT => Ok(true),
                    WAIT_OBJECT_0 => Ok(false),
                    _ => Err(std::io::Error::last_os_error().into()),
                }
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        match self {
            Self::Console(c) => {
                if c.try_wait().ok().flatten().is_none() {
                    let _ = c.kill();
                }
                let _ = c.wait();
            }
            Self::Service { handle, .. } => {
                if unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } != WAIT_OBJECT_0 {
                    unsafe {
                        let _ = check(TerminateProcess(handle.as_raw_handle(), 0));
                        let _ = WaitForSingleObject(handle.as_raw_handle(), 2000);
                    }
                }
            }
        }
    }
}

fn spawn_as_user(
    token: &OwnedHandle,
    exe: &Path,
    command: &str,
    dir: &Path,
) -> std::io::Result<(OwnedHandle, u32)> {
    let application = wide(exe);
    let mut command = wide(command);
    let desktop = wide(r"winsta0\default");
    let directory = wide(dir);
    let mut env = Environment(null_mut());
    // SAFETY: token is WTS's logged-in primary token; buffers stay alive across CreateProcessAsUserW.
    unsafe {
        check(CreateEnvironmentBlock(&mut env.0, token.as_raw_handle(), 0))?;
        let mut startup: STARTUPINFOW = std::mem::zeroed();
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        startup.lpDesktop = desktop.as_ptr().cast_mut();
        let mut info: PROCESS_INFORMATION = std::mem::zeroed();
        check(CreateProcessAsUserW(
            token.as_raw_handle(),
            application.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_UNICODE_ENVIRONMENT,
            env.0,
            directory.as_ptr(),
            &startup,
            &mut info,
        ))?;
        let handle = owned(info.hProcess)?;
        drop(owned(info.hThread)?);
        Ok((handle, info.dwProcessId))
    }
}

struct Environment(*mut std::ffi::c_void);
impl Drop for Environment {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DestroyEnvironmentBlock(self.0);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Shown {
    notice: u64,
    pin_error: u64,
    clutter: u64,
}

impl Shown {
    fn of(s: &Snapshot) -> Self {
        Self {
            notice: s.notice.as_ref().map_or(0, |(id, _, _)| *id),
            pin_error: s.pin_error.as_ref().map_or(0, |(id, _)| *id),
            clutter: s.clutter_count.map_or(0, |(id, _)| id),
        }
    }
}

async fn serve(
    mut listener: Result<NamedPipeServer>,
    name: String,
    logon: String,
    launched_pid: u32,
    desktop_dirs: Vec<PathBuf>,
    mut feed: watch::Receiver<Snapshot>,
    to_service: mpsc::Sender<InboundRequest>,
) {
    let mut shown = Shown::of(&feed.borrow());
    loop {
        let mut connected = loop {
            match listener {
                Ok(p) => break p,
                Err(e) => tracing::error!("Lifeline pipe unavailable (retry in 1 s): {e:#}"),
            }
            tokio::time::sleep(EVERY).await;
            listener = create_pipe(&name, &logon, true);
        };
        if let Err(e) = connected.connect().await {
            tracing::warn!("Lifeline pipe accept failed: {e}");
            return;
        }
        if let Err(e) = conversation(
            &mut connected,
            launched_pid,
            &desktop_dirs,
            &mut feed,
            &mut shown,
            &to_service,
        )
        .await
        {
            tracing::warn!("Lifeline pipe closed: {e:#}");
        }
        // Open replacement instance before dropping old connection so the pipe name stays owned.
        listener = create_pipe(&name, &logon, false);
        drop(connected);
    }
}

async fn conversation(
    pipe_srv: &mut NamedPipeServer,
    launched_pid: u32,
    desktop_dirs: &[PathBuf],
    feed: &mut watch::Receiver<Snapshot>,
    shown: &mut Shown,
    to_service: &mpsc::Sender<InboundRequest>,
) -> Result<()> {
    let mut peer = 0;
    unsafe {
        check(GetNamedPipeClientProcessId(
            pipe_srv.as_raw_handle(),
            &mut peer,
        ))?
    };
    if !allowed_pid(launched_pid, peer) {
        bail!("pipe peer PID {peer} was not our launched deskpin-ui PID {launched_pid}");
    }
    let (mut reader, mut writer) = tokio::io::split(pipe_srv);
    let hello: UiMsg = tokio::time::timeout(HANDSHAKE, pipe::read(&mut reader)).await??;
    if !matches!(hello, UiMsg::Hello { .. }) {
        bail!("expected hello first from UI");
    }
    tracing::info!("Lifeline pipe handshake complete with deskpin-ui PID {peer}");
    let requests = forward(&mut reader, desktop_dirs, to_service);
    tokio::pin!(requests);
    let mut last_temps: Option<Vec<TempShortcut>> = None;
    loop {
        let snap = feed.borrow_and_update().clone();
        let state_msg = ServiceMsg::State {
            protocol: VERSION,
            config: snap.config,
            data_dir: snap.data_dir,
            has_pin: snap.has_pin,
            admin_unlocked: snap.admin_unlocked,
            effective_hide_desktop_icons: snap.effective_hide_desktop_icons,
        };
        tokio::time::timeout(PIPE_IO_TIMEOUT, pipe::write(&mut writer, &state_msg)).await??;
        let should_send_temps = match &last_temps {
            None => !snap.temp_shortcuts.is_empty(),
            Some(prev) => prev != &snap.temp_shortcuts,
        };
        if should_send_temps {
            let m = ServiceMsg::TempShortcuts {
                protocol: VERSION,
                shortcuts: snap.temp_shortcuts.clone(),
            };
            tokio::time::timeout(PIPE_IO_TIMEOUT, pipe::write(&mut writer, &m)).await??;
            last_temps = Some(snap.temp_shortcuts);
        } else if last_temps.is_none() {
            last_temps = Some(Vec::new());
        }
        if let Some((id, error, text)) = snap.notice
            && id > shown.notice
        {
            let m = ServiceMsg::Notice {
                protocol: VERSION,
                id,
                error,
                text,
            };
            tokio::time::timeout(PIPE_IO_TIMEOUT, pipe::write(&mut writer, &m)).await??;
            shown.notice = id;
        }
        if let Some((id, reason)) = snap.pin_error
            && id > shown.pin_error
        {
            let m = ServiceMsg::PinError {
                protocol: VERSION,
                id,
                reason,
            };
            tokio::time::timeout(PIPE_IO_TIMEOUT, pipe::write(&mut writer, &m)).await??;
            shown.pin_error = id;
        }
        if let Some((id, count)) = snap.clutter_count
            && id > shown.clutter
        {
            let m = ServiceMsg::DesktopClutterCount {
                protocol: VERSION,
                id,
                count,
            };
            tokio::time::timeout(PIPE_IO_TIMEOUT, pipe::write(&mut writer, &m)).await??;
            shown.clutter = id;
        }
        tokio::select! {
            changed = feed.changed() => { changed?; }
            res = &mut requests => return res,
        }
    }
}

async fn forward<R: AsyncRead>(
    reader: &mut ReadHalf<R>,
    desktop_dirs: &[PathBuf],
    to_service: &mpsc::Sender<InboundRequest>,
) -> Result<()> {
    loop {
        match pipe::read::<_, UiMsg>(reader).await? {
            UiMsg::Hello { .. } => bail!("duplicate hello from UI"),
            msg => to_service
                .send(InboundRequest {
                    msg,
                    desktop_dirs: desktop_dirs.to_vec(),
                })
                .await
                .map_err(|_| anyhow::anyhow!("service stopped"))?,
        }
    }
}

fn allowed_pid(launched: u32, peer: u32) -> bool {
    launched != 0 && launched == peer
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::config::DeskpinConfig;
    use common::pipe::windows::open_pipe;
    use std::os::windows::io::IntoRawHandle;
    use tokio::net::windows::named_pipe::NamedPipeClient;

    #[test]
    fn logon_and_pid_checks_are_strict() {
        assert!(same_logon(1, "a", 1, "a"));
        assert!(!same_logon(1, "a", 2, "a"));
        assert!(!same_logon(1, "a", 1, "b"));
        assert!(allowed_pid(42, 42));
        assert!(!allowed_pid(42, 46));
        assert!(!allowed_pid(0, 0));
    }

    #[tokio::test]
    async fn real_pipe_refuses_stranger_pid_and_completes_handshake_for_launched_pid() {
        let logon = logon_sid(&current_token().unwrap()).unwrap();
        let me = std::process::id();
        let snap = Snapshot {
            config: DeskpinConfig::default().to_public(),
            data_dir: r"C:\ProgramData\Deskpin".into(),
            has_pin: false,
            admin_unlocked: false,
            effective_hide_desktop_icons: true,
            temp_shortcuts: Vec::new(),
            notice: None,
            pin_error: None,
            clutter_count: None,
        };
        for (launched, expect_ok) in [(me + 4, false), (me, true)] {
            let name = pipe_name(session_id(me).unwrap(), pipe_key());
            let (_tx, feed) = watch::channel(snap.clone());
            let (req_tx, _req_rx) = mpsc::channel(4);
            let server = tokio::spawn(serve(
                create_pipe(&name, &logon, true),
                name.clone(),
                logon.clone(),
                launched,
                Vec::new(),
                feed,
                req_tx,
            ));
            let mut client = unsafe {
                NamedPipeClient::from_raw_handle(open_pipe(&name).unwrap().into_raw_handle())
            }
            .unwrap();
            let res = tokio::time::timeout(HANDSHAKE, async {
                pipe::write(&mut client, &UiMsg::Hello { protocol: VERSION }).await?;
                pipe::read::<_, ServiceMsg>(&mut client).await
            })
            .await
            .unwrap();
            assert_eq!(
                res.is_ok(),
                expect_ok,
                "launched={launched} me={me}: {res:?}"
            );
            server.abort();
        }
    }
}
