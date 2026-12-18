use crate::{
    Backend, cli::Args, http, owner::Owner, schedule::Agent, selection::Selection,
    settings::Settings, watcher::SessionWatch,
};
use anyhow::{Context, Result, ensure};
use mio::{Events, Interest, Poll, Token, net::TcpListener};
use std::{
    io::ErrorKind,
    net::{Ipv4Addr, Shutdown, TcpStream},
    path::PathBuf,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) fn start(
    backend: impl Backend,
    args: Args,
    settings: Settings,
    path: PathBuf,
    selection: Selection,
) -> Result<i32> {
    let home = &settings.codex_home;
    let Some(mut owner) = Owner::acquire(home)? else {
        eprintln!(
            "Codex Usage agent is already running for {}",
            home.display()
        );
        return Ok(if args.background { 0 } else { 2 });
    };
    let parent = args.parent_pid.map(Parent::open).transpose()?;
    if parent.as_ref().is_some_and(|p| !p.alive()) {
        return Ok(0);
    }
    owner.check_files()?;
    let selection_guard = selection.startup(&backend, &path, &settings)?;
    crate::private::protect_settings(&path)?;
    let mut listener = TcpListener::bind((Ipv4Addr::LOCALHOST, args.port.unwrap_or(0)).into())?;
    let mut poll = Poll::new()?;
    poll.registry()
        .register(&mut listener, Token(0), Interest::READABLE)?;
    let port = listener.local_addr()?.port();
    let (agent, startup) = Agent::new(
        Arc::new(backend),
        settings,
        path,
        args.capture_audit.clone(),
        owner.lock.clone(),
    );
    let agent = Arc::new(agent);
    let _signals = Signals::attach(&agent)?;
    let mut watcher = SessionWatch::start(&agent.home, agent.dirty.clone())?;
    {
        let (db, _refresh) = if agent.backend.managed_rollout() {
            owner.lock.startup_managed().context(
                "Cannot verify the Codex Usage upgrade. Keep the ledger and recovery snapshot; do not downgrade or reset.",
            )?
        } else {
            owner.lock.startup()?
        };
        if agent.stopped() || parent.as_ref().is_some_and(|p| !p.alive()) {
            return Ok(0);
        }
        db.execute(
            "UPDATE capture_runs SET completed_at=?1, outcome='interrupted',
            error='agent stopped before capture completed' WHERE outcome='running'",
            [chrono::Utc::now().to_rfc3339()],
        )?;
    }
    let token = Arc::new(owner.publish(&agent.home, &args, port)?);
    drop(selection_guard);
    let worker = {
        let agent = agent.clone();
        thread::Builder::new()
            .name("usage-capture".into())
            .spawn(move || agent.worker(args.capture_once))?
    };

    let mut clients = Vec::new();
    let result = (|| -> Result<i32> {
        let mut events = Events::with_capacity(4);
        let mut tick = Instant::now();
        while !agent.stopped() {
            if worker.is_finished() {
                if agent.stopped() {
                    break;
                }
                ensure!(
                    args.capture_once && startup.finished(),
                    "capture worker unexpectedly stopped"
                );
                return Ok(if startup.wait().0 == 200 { 0 } else { 2 });
            }
            if tick.elapsed() >= Duration::from_secs(1) {
                if parent.as_ref().is_some_and(|p| !p.alive()) {
                    break;
                }
                let event = watcher.poll(&agent.home, &agent.dirty);
                if !args.capture_once {
                    agent.tick(event)
                }
                tick = Instant::now();
            }
            if let Err(err) = poll.poll(&mut events, Some(Duration::from_millis(100))) {
                if err.kind() == ErrorKind::Interrupted {
                    continue;
                }
                return Err(err.into());
            }
            clients.retain(|client: &Client| !client.thread.is_finished());
            // Drain until WouldBlock; also check stop under a connection flood.
            if !events.is_empty() {
                while !agent.stopped() {
                    let stream = match listener.accept() {
                        Ok((stream, _)) => TcpStream::from(stream),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::ConnectionAborted | ErrorKind::Interrupted
                            ) =>
                        {
                            continue;
                        }
                        Err(e) => return Err(e.into()),
                    };
                    if clients.len() < 32 {
                        clients.push(Client::start(stream, agent.clone(), token.clone())?);
                    }
                }
            }
        }
        Ok(if args.capture_once { 2 } else { 0 })
    })();

    agent.shutdown();
    drop(listener);
    drop(watcher);
    agent.maintenance.drain();
    // Wake idle keep-alive readers. Do not tear down a socket that still
    // needs to deliver an already committed POST result.
    for client in &clients {
        let _ = client.socket.shutdown(Shutdown::Read);
    }
    agent.backend.stop();
    for client in clients {
        let _ = client.thread.join();
    }
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("capture worker failed"))?;
    owner.unpublish()?;
    result
}

struct Client {
    socket: TcpStream,
    thread: JoinHandle<()>,
}
impl Client {
    fn start(socket: TcpStream, agent: Arc<Agent>, token: Arc<String>) -> Result<Self> {
        socket.set_nonblocking(false)?;
        socket.set_nodelay(true)?;
        let stream = socket.try_clone()?;
        let thread = thread::Builder::new()
            .name("usage-api".into())
            .spawn(move || {
                let _ = http::serve(&agent, stream, &token);
            })?;
        Ok(Self { socket, thread })
    }
}

struct Signals(Vec<signal_hook::SigId>);

impl Signals {
    fn attach(agent: &Agent) -> Result<Self> {
        use signal_hook::consts::{SIGINT, SIGTERM};
        let mut signals = Self(Vec::new());
        for sig in [SIGINT, SIGTERM] {
            signals
                .0
                .push(signal_hook::flag::register(sig, agent.stopping.clone())?);
        }
        Ok(signals)
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        for id in self.0.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

#[cfg(unix)]
struct Parent {
    pid: i32,
    direct: bool,
}
#[cfg(unix)]
impl Parent {
    fn open(pid: i32) -> Result<Self> {
        ensure!(pid > 0, "invalid parent pid");
        // SAFETY: getppid reads kernel process metadata without pointers.
        Ok(Self {
            pid,
            direct: unsafe { libc::getppid() } == pid,
        })
    }
    fn alive(&self) -> bool {
        // SAFETY: signal 0 only probes existence; pid was validated positive.
        unsafe {
            if self.direct {
                libc::getppid() == self.pid
            } else {
                libc::kill(self.pid, 0) == 0
                    || std::io::Error::last_os_error().kind() == ErrorKind::PermissionDenied
            }
        }
    }
}

#[cfg(windows)]
struct Parent(std::os::windows::io::OwnedHandle);
#[cfg(windows)]
impl Parent {
    fn open(pid: i32) -> Result<Self> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
        // SAFETY: positive PID, no inherited handle; transfer unique ownership.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid as u32) };
        ensure!(!handle.is_null(), "unable to monitor owner process");
        Ok(Self(unsafe {
            std::os::windows::io::OwnedHandle::from_raw_handle(handle)
        }))
    }
    fn alive(&self) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::WAIT_TIMEOUT, System::Threading::WaitForSingleObject,
        };
        // SAFETY: self retains a valid handle with SYNCHRONIZE access.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}
