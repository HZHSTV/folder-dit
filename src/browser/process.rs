//! Own the backend's process tree independently of its stdin and exit status.
//! The host first requests graceful shutdown, then uses this owner to remove
//! remaining media workers even when the backend has crashed or already exited.
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

pub(super) struct ProcessTree {
    #[cfg(unix)]
    group: libc::pid_t,
    #[cfg(windows)]
    job: OwnedHandle,
    terminated: AtomicBool,
}

impl ProcessTree {
    /// Attach immediately after spawning, before sending the backend commands
    /// that could create descendants. On Unix the caller must use process_group(0).
    pub(super) fn attach(child: &Child) -> Result<Self, String> {
        #[cfg(unix)]
        {
            let group = libc::pid_t::try_from(child.id())
                .map_err(|_| "Rust 后端进程 ID 无效".to_string())?;
            // Never accept the host's process group: termination must only touch
            // the isolated backend and the media children it created.
            let actual = unsafe { libc::getpgid(group) };
            if actual != group || group <= 0 {
                return Err("Rust 后端未处于独立进程组".into());
            }
            Ok(Self {
                group,
                terminated: AtomicBool::new(false),
            })
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            };

            // The unnamed handle is not inheritable. Only this owner can keep
            // the job alive, so an unexpected host exit also removes workers.
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                return Err(format!(
                    "无法创建 Rust 后端作业：{}",
                    std::io::Error::last_os_error()
                ));
            }
            let job = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let configured = unsafe {
                SetInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of_val(&limits) as u32,
                )
            };
            if configured == 0 {
                return Err(format!(
                    "无法配置 Rust 后端作业：{}",
                    std::io::Error::last_os_error()
                ));
            }
            if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0
            {
                return Err(format!(
                    "无法隔离 Rust 后端作业：{}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(Self {
                job,
                terminated: AtomicBool::new(false),
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = child;
            Err("当前平台不支持 Rust 后端进程清理".into())
        }
    }

    /// Terminate all remaining members, including descendants whose direct
    /// parent has exited. Calling this repeatedly is harmless.
    pub(super) fn terminate(&self) {
        if self.terminated.swap(true, Ordering::AcqRel) {
            return;
        }
        #[cfg(unix)]
        unsafe {
            // ESRCH simply means the entire group has already exited.
            libc::kill(-self.group, libc::SIGKILL);
        }
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::JobObjects::TerminateJobObject;
            TerminateJobObject(self.job.as_raw_handle(), 1);
        }
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        self.terminate();
        // OwnedHandle closes the Windows job even if explicit termination fails.
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    struct ChildGuard(Child);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn refuses_to_own_the_hosts_process_group() {
        let child = ChildGuard(
            Command::new("sh")
                .args(["-c", "read -r finish"])
                .stdin(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert!(ProcessTree::attach(&child.0).is_err());
    }

    fn group_fixture() -> (ChildGuard, ProcessTree, mpsc::Receiver<()>) {
        let mut child = ChildGuard(
            Command::new("sh")
                .args(["-c", "sleep 60 &\necho $!\nread -r finish\nexit 0"])
                .process_group(0)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let tree = ProcessTree::attach(&child.0).unwrap();
        let mut output = BufReader::new(child.0.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let descendant: libc::pid_t = line.trim().parse().unwrap();
        assert_eq!(unsafe { libc::getpgid(descendant) }, child.0.id() as i32);
        let (done, exited) = mpsc::channel();
        std::thread::spawn(move || {
            // The sleep process inherits stdout. EOF proves that the remaining
            // descendant has exited as well as the direct shell child.
            output.read_to_end(&mut Vec::new()).unwrap();
            let _ = done.send(());
        });
        (child, tree, exited)
    }

    #[test]
    fn terminates_descendants_after_the_backend_exits() {
        let (mut child, tree, exited) = group_fixture();
        child
            .0
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"exit\n")
            .unwrap();
        assert!(child.0.wait().unwrap().success());
        assert!(matches!(exited.try_recv(), Err(mpsc::TryRecvError::Empty)));
        tree.terminate();
        tree.terminate();
        exited.recv_timeout(Duration::from_secs(3)).unwrap();
    }

    #[test]
    fn dropping_owner_stops_the_live_backend_and_descendants() {
        let (mut child, tree, exited) = group_fixture();
        drop(tree);
        assert!(!child.0.wait().unwrap().success());
        exited.recv_timeout(Duration::from_secs(3)).unwrap();
    }
}
