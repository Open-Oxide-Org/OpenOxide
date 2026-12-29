//! Host PTY bridge: spawn a program on a pseudo-terminal, stream its output, accept input/resize.

use agent_proto::rpc::TerminalEnv;
use os::env::locale::terminal_locale;
use os::env::prompt::color_fallback;
use os::env::terminal::ColorVar;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub enum PtyEvent {
    Output(Vec<u8>),
    Exit(i32),
}

/// Accepted by every shell the host allows (`sh`, `bash`, `ash`, `zsh`).
const LOGIN_FLAG: &str = "-l";

/// Writes waiting for the terminal; a program that stops reading fills this and then slows its sender.
const INPUT_QUEUE: usize = 8;

pub struct Pty {
    input: mpsc::Sender<Vec<u8>>,
    master: File,
    session: Arc<Mutex<Session>>,
}

/// The shell. Only the reading thread reaps it, and until then its pid cannot be anyone else's.
struct Session {
    child: Child,
    reaped: bool,
}

/// How often a quiet terminal is checked for a shell that has already exited.
const POLL_MS: i32 = 100;
/// How long output is still collected once the shell has exited, if something keeps writing.
const AFTER_EXIT: Duration = Duration::from_millis(500);

impl Pty {
    /// The session `sshd` would start: a login shell in the home directory, so the same profile
    /// and rc files set up its prompt and colours.
    pub fn login_shell(shell: &Path, cols: u16, rows: u16) -> std::io::Result<(Pty, mpsc::Receiver<PtyEvent>)> {
        Self::login_shell_with(shell, cols, rows, &TerminalEnv::default())
    }

    /// [`login_shell`](Self::login_shell) with the colour variables the caller's terminal asks for.
    /// The host's own UTF-8 locale wins over the caller's.
    pub fn login_shell_with(
        shell: &Path,
        cols: u16,
        rows: u16,
        env: &TerminalEnv,
    ) -> std::io::Result<(Pty, mpsc::Receiver<PtyEvent>)> {
        Self::login_shell_in(shell, Path::new(&home()), cols, rows, env)
    }

    /// [`login_shell_with`](Self::login_shell_with) for the dotfiles under `home`. A bash whose rc
    /// files set up no colours gets them for this session only.
    pub fn login_shell_in(
        shell: &Path,
        home: &Path,
        cols: u16,
        rows: u16,
        env: &TerminalEnv,
    ) -> std::io::Result<(Pty, mpsc::Receiver<PtyEvent>)> {
        let mut cmd = Command::new(shell);
        cmd.arg(LOGIN_FLAG);
        if home.is_dir() {
            cmd.current_dir(home);
        }
        cmd.env_clear().env("HOME", home);
        if shell.file_name().is_some_and(|name| name == "bash") {
            cmd.env("PROMPT_COMMAND", color_fallback());
        }
        Self::start(cmd, Some(shell), cols, rows, env)
    }

    pub fn spawn(
        program: &str,
        args: &[String],
        cols: u16,
        rows: u16,
    ) -> std::io::Result<(Pty, mpsc::Receiver<PtyEvent>)> {
        let mut cmd = Command::new(program);
        cmd.args(args).env_clear().env("HOME", home());
        Self::start(cmd, None, cols, rows, &TerminalEnv::default())
    }

    fn start(
        mut cmd: Command,
        shell: Option<&Path>,
        cols: u16,
        rows: u16,
        requested: &TerminalEnv,
    ) -> std::io::Result<(Pty, mpsc::Receiver<PtyEvent>)> {
        let (master, slave) = open_pair(cols, rows)?;
        cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        for var in ColorVar::ALL {
            cmd.env(var.name(), var.value());
        }
        // Plain `dircolors` in an rc file refuses to run without it.
        if let Some(shell) = shell {
            cmd.env("SHELL", shell);
        }
        for (var, value) in terminal_locale(|name| std::env::var(name).ok()) {
            cmd.env(var.name(), value);
        }
        for (name, value) in [
            ("TERM", &requested.term),
            ("COLORTERM", &requested.colorterm),
            ("CLICOLOR", &requested.clicolor),
        ] {
            if let Some(value) = value.as_deref().filter(|value| !value.is_empty()) {
                cmd.env(name, value);
            }
        }
        // SAFETY: only async-signal-safe libc calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let session = Arc::new(Mutex::new(Session {
            child: cmd.spawn()?,
            reaped: false,
        }));
        drop(cmd); // closes our copies of the slave fd
        match Self::bridge(master, session.clone()) {
            Ok(bridged) => Ok(bridged),
            Err(error) => {
                let mut session = session.lock().expect("lock");
                let _ = session.child.kill();
                let _ = session.child.wait();
                Err(error)
            }
        }
    }

    fn bridge(master: OwnedFd, session: Arc<Mutex<Session>>) -> std::io::Result<(Pty, mpsc::Receiver<PtyEvent>)> {
        // Non-blocking, so that neither thread can be held by a process that keeps the slave open.
        let flags = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let reader = File::from(master.try_clone()?);
        let master = File::from(master);
        let writer = master.try_clone()?;
        let (input, queued) = mpsc::channel::<Vec<u8>>(INPUT_QUEUE);
        let watched = session.clone();
        // A full terminal buffer stalls the write, so it has a thread of its own.
        std::thread::Builder::new().spawn(move || write_input(writer, queued, &watched))?;
        let (tx, rx) = mpsc::channel(64);
        let waited = session.clone();
        std::thread::Builder::new().spawn(move || read_output(reader, &tx, &waited))?;
        Ok((Pty { input, master, session }, rx))
    }

    pub async fn write(&self, data: Vec<u8>) -> std::io::Result<()> {
        self.input
            .send(data)
            .await
            .map_err(|_| std::io::ErrorKind::BrokenPipe.into())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        set_winsize(self.master.as_raw_fd(), cols, rows)
    }

    /// Kills the shell and everything still in its session, `nohup` jobs included.
    pub fn kill(&self) {
        let mut session = self.session.lock().expect("lock");
        if !session.reaped {
            kill_session(session.child.id() as i32);
            let _ = session.child.kill();
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.kill();
    }
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/root".into())
}

/// Waits for the descriptor to be ready; `false` when the time ran out.
fn ready(file: &File, events: i16) -> bool {
    let mut entry = libc::pollfd {
        fd: file.as_raw_fd(),
        events,
        revents: 0,
    };
    // SAFETY: one valid entry.
    unsafe { libc::poll(&mut entry, 1, POLL_MS) != 0 }
}

/// Whether the shell has exited, leaving it to be reaped.
fn exited(session: &Mutex<Session>) -> bool {
    let session = session.lock().expect("lock");
    if session.reaped {
        return true;
    }
    // SAFETY: a zeroed `siginfo_t` is valid, and `WNOWAIT` leaves the child as it was.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let options = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    let result = unsafe { libc::waitid(libc::P_PID, session.child.id(), &mut info, options) };
    result != 0 || unsafe { info.si_pid() } != 0
}

fn write_input(mut writer: File, mut queued: mpsc::Receiver<Vec<u8>>, session: &Mutex<Session>) {
    while let Some(data) = queued.blocking_recv() {
        let mut rest = data.as_slice();
        while !rest.is_empty() {
            match writer.write(rest) {
                Ok(n) => rest = &rest[n..],
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if !ready(&writer, libc::POLLOUT) && session.lock().expect("lock").reaped {
                        return;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    }
}

/// Forwards output until the terminal closes, then reaps the shell and reports its status.
fn read_output(mut reader: File, tx: &mpsc::Sender<PtyEvent>, session: &Mutex<Session>) {
    let mut buf = [0u8; 4096];
    let mut exited_at = None;
    loop {
        let readable = ready(&reader, libc::POLLIN);
        if readable {
            match reader.read(&mut buf) {
                // EIO once the slave side closes.
                Ok(0) => break,
                Ok(n) => {
                    if tx.blocking_send(PtyEvent::Output(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => break,
            }
        }
        // A process that left the session can hold the terminal open long after the shell is gone.
        if exited(session) {
            let since = *exited_at.get_or_insert_with(Instant::now);
            if !readable || since.elapsed() >= AFTER_EXIT {
                break;
            }
        }
    }
    while !exited(session) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let code = {
        let mut session = session.lock().expect("lock");
        // Before reaping: afterwards the pid, and with it the session id, may be reused.
        kill_session(session.child.id() as i32);
        let status = session.child.wait();
        session.reaped = true;
        status.ok().and_then(|status| status.code()).unwrap_or(-1)
    };
    let _ = tx.blocking_send(PtyEvent::Exit(code));
}

/// Job control gives background jobs their own process groups, so each member is signalled.
fn kill_session(leader: i32) {
    // SAFETY: plain signal delivery; `leader` is the session id created by `setsid` above.
    unsafe { libc::kill(-leader, libc::SIGKILL) };
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return;
    };
    for pid in processes
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
    {
        if unsafe { libc::getsid(pid) } == leader {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

fn set_winsize(fd: i32, cols: u16, rows: u16) -> std::io::Result<()> {
    let ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    if unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Like `openpty`, with close-on-exec from the start: a command spawned by another thread must not
/// inherit a terminal and keep it alive.
fn open_pair(cols: u16, rows: u16) -> std::io::Result<(OwnedFd, OwnedFd)> {
    const FLAGS: i32 = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    let owned = |fd: i32| {
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a fresh descriptor nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    };
    let master = owned(unsafe { libc::posix_openpt(FLAGS) })?;
    let mut name = [0 as libc::c_char; 64];
    // SAFETY: `master` is open and `name` is passed with its length.
    let named = unsafe {
        libc::grantpt(master.as_raw_fd()) == 0
            && libc::unlockpt(master.as_raw_fd()) == 0
            && libc::ptsname_r(master.as_raw_fd(), name.as_mut_ptr(), name.len()) == 0
    };
    if !named {
        return Err(std::io::Error::last_os_error());
    }
    let slave = owned(unsafe { libc::open(name.as_ptr(), FLAGS) })?;
    set_winsize(master.as_raw_fd(), cols.max(1), rows.max(1))?;
    Ok((master, slave))
}
