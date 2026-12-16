//! Own only a process group we created; never kill by executable name or a stale stored PID.
use std::{
    io,
    ops::{Deref, DerefMut},
    process::ExitStatus,
};
use tokio::process::{Child, Command};

pub struct OwnedChild(Child);
impl OwnedChild {
    pub fn spawn(mut command: Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.as_std_mut().process_group(0);
        }
        command.kill_on_drop(true).spawn().map(Self)
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        #[cfg(unix)]
        if let Some(pid) = self.pid() {
            if !observe_exit(pid)? {
                return Ok(None);
            }
            // WNOWAIT reserves the original PID, even after the leader has exited.
            // Our spawn created this group with PGID=PID.
            kill_group(pid);
        }
        self.0.try_wait()
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        #[cfg(unix)]
        {
            drop(self.0.stdin.take());
            loop {
                if let Some(status) = self.try_wait()? {
                    return Ok(status);
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        #[cfg(not(unix))]
        self.0.wait().await
    }

    #[cfg(unix)]
    fn pid(&self) -> Option<libc::pid_t> {
        self.0
            .id()
            .and_then(|id| libc::pid_t::try_from(id).ok())
            .filter(|pid| *pid > 0)
    }
}

#[cfg(unix)]
fn observe_exit(pid: libc::pid_t) -> io::Result<bool> {
    loop {
        // WNOHANG avoids blocking the executor. WNOWAIT leaves reaping to Child.
        let mut status: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut status,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            return Ok(status.si_signo == libc::SIGCHLD);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(unix)]
fn kill_group(pid: libc::pid_t) {
    unsafe { libc::kill(-pid, libc::SIGKILL) };
}

impl Deref for OwnedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}
impl DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid() {
            // Successful observation proves the group leader is still our unreaped child.
            if observe_exit(pid).is_ok() {
                kill_group(pid);
            }
        }
        let _ = self.0.start_kill();
    }
}
