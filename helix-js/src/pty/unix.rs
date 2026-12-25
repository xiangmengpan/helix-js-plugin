use std::fs::File;
use std::os::fd::{FromRawFd, RawFd};
use std::sync::Arc;

use anyhow::{anyhow, Result};

use super::{PtyChild, PtyChildStdio, PtyMaster, PtyResize, TermSize};

/// `ptsname(3)` returns a pointer to a process-global static buffer, so
/// concurrent PTY creation needs serialization from naming through the copy.
static PTSNAME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `std::process::Child` 的 pty 适配：把「杀整组 / 等退出码」翻译成 trait 方法。
pub(crate) struct UnixChild {
    child: std::process::Child,
    /// `try_wait` 会**收割**子进程（之后再 `wait` 拿不到状态）⇒ 就地缓存。
    status: Option<Option<i32>>,
}

impl UnixChild {
    pub(crate) fn new(child: std::process::Child) -> Self {
        Self {
            child,
            status: None,
        }
    }
}

impl PtyChild for UnixChild {
    fn id(&self) -> u32 {
        self.child.id()
    }

    fn kill_tree(&mut self) {
        // 杀整个进程组（-pgid）：sh 未 exec 时孙进程（如 cat）也一并杀，
        // 否则孤儿进程持住 slave fd → master 读永不 EIO → worker 挂死
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
    }

    fn exited(&mut self) -> bool {
        if self.status.is_some() {
            return true;
        }
        match self.child.try_wait() {
            Ok(Some(status)) => {
                self.status = Some(status.code());
                true
            }
            // 出错也当作“没退”：worker 靠 `Kill`/读端 EOF 收尾，不因一次探测失败就误判
            Ok(None) | Err(_) => false,
        }
    }

    fn wait(&mut self) -> Option<i32> {
        if let Some(code) = self.status {
            return code;
        }
        let code = self.child.wait().ok().and_then(|status| status.code());
        self.status = Some(code);
        code
    }
}

/// master fd 包装：Drop 时 close（worker 线程持有时保证 fd 生命周期）
pub(crate) struct Master(RawFd);

impl Master {
    pub(crate) fn fd(&self) -> RawFd {
        self.0
    }

    /// 注册进 `TERM_MASTERS` 的 resize 句柄。
    ///
    /// 只持**裸 fd**（Copy，不 own）：注册表不拥有 fd，因此没有生命周期问题；
    /// worker 先退出、清理后发生 resize → fd 陈旧 → EBADF → Err，良性（见 `state.rs` 注释）。
    pub(crate) fn resize_handle(&self) -> Arc<dyn PtyResize> {
        Arc::new(UnixResize { fd: self.0 })
    }
}

/// `TERM_MASTERS` 里存的句柄：把「调整尺寸」这件事与平台类型（`RawFd`/`HPCON`）解耦。
struct UnixResize {
    fd: RawFd,
}

impl PtyResize for UnixResize {
    fn resize(&self, size: TermSize) -> Result<()> {
        set_winsize(self.fd, size.rows, size.cols)
    }
}

impl PtyMaster for Master {
    fn reader(&self) -> Result<Box<dyn std::io::Read + Send>> {
        // 用 `File::try_clone`（而不是裸 `dup`）：它带 CLOEXEC，语义与改动前一致
        let file = unsafe {
            let fd = libc::fcntl(self.0, libc::F_DUPFD_CLOEXEC, 0);
            if fd < 0 {
                return Err(anyhow!("dup(master): {}", std::io::Error::last_os_error()));
            }
            File::from_raw_fd(fd)
        };
        Ok(Box::new(file))
    }

    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        use std::io::Write;
        // ManuallyDrop：fd 的所有权仍归 `Master`（Drop 时统一 close）
        let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(self.0) });
        file.write_all(buf)?;
        Ok(())
    }

    fn is_writable(&self) -> bool {
        let mut pfd = libc::pollfd {
            fd: self.0,
            events: libc::POLLOUT,
            revents: 0,
        };
        unsafe { libc::poll(&mut pfd, 1, 0) > 0 && (pfd.revents & libc::POLLOUT) != 0 }
    }

    fn resize_handle(&self) -> Arc<dyn PtyResize> {
        Master::resize_handle(self)
    }

    fn set_foreground(&self, child_pid: u32) {
        // 子进程进程组设为 pty 前台组（交互 bash 的 job control 正常；失败静默）
        unsafe {
            libc::tcsetpgrp(self.0, child_pid as libc::pid_t);
        }
    }

    fn close(&mut self) {
        // 空操作：Unix 下 slave 全关后 master 读自然 EIO。
        // 提前关 master 反而会让读线程的 dup 读不到尾巴（见 `PtyMaster::close` 的说明）。
    }
}

/// 平台入口：`size` 若不是缺省 24×80 就按它设一次 winsize
pub(crate) fn open(size: TermSize) -> Result<(Box<dyn PtyMaster>, PtyChildStdio)> {
    let (master, slave) = open_pty()?;
    if size != (TermSize { rows: 24, cols: 80 }) {
        set_winsize(master.fd(), size.rows, size.cols)?;
    }
    // slave 原样交出去：三份 dup 由 worker 线程里的 `PtyChildStdio::into_stdio()` 做
    Ok((Box::new(master), PtyChildStdio::Slave(slave)))
}

impl Drop for Master {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.0);
        }
    }
}

/// 打开新 PTY（默认 24×80），返回 (master, slave File)
pub(crate) fn open_pty() -> Result<(Master, File)> {
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if master < 0 {
            return Err(anyhow!("posix_openpt: {}", std::io::Error::last_os_error()));
        }
        let master = Master(master); // 尽早包进 RAII 包装，后续 `?` 错误路径不再泄漏 fd
        if libc::grantpt(master.fd()) != 0 {
            return Err(anyhow!("grantpt: {}", std::io::Error::last_os_error()));
        }
        if libc::unlockpt(master.fd()) != 0 {
            return Err(anyhow!("unlockpt: {}", std::io::Error::last_os_error()));
        }
        let name = {
            let _guard = PTSNAME_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let name = libc::ptsname(master.fd());
            if name.is_null() {
                return Err(anyhow!("ptsname: {}", std::io::Error::last_os_error()));
            }
            std::ffi::CStr::from_ptr(name)
                .to_string_lossy()
                .into_owned()
        };
        let slave = libc::open(
            std::ffi::CString::new(name)?.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        );
        if slave < 0 {
            return Err(anyhow!("open slave: {}", std::io::Error::last_os_error()));
        }
        let slave = File::from_raw_fd(slave);
        // 默认尺寸：内核新建 pty 的 winsize 是 0×0，stty size 会读成 "0 0"；
        // 简报期望缺省 "24 80"。在子进程启动前设好（master ioctl 作用于同一 tty）。
        set_winsize(master.fd(), 24, 80)?; // 失败时 master/slave 由 Drop 兜底关闭
                                           // termios 保持内核默认（ICANON|ECHO|ISIG|OPOST|ONLCR），与真实终端模拟器一致：
                                           // 不设 raw——raw 关掉内核 ECHO 后，cat 等依赖内核回显的程序输入无显示；
                                           // bash/readline 会自己切 raw 并回显，主控端无需代劳。
        Ok((master, slave))
    }
}

/// TIOCSWINSZ 设置 pty 窗口尺寸（master/slave fd 均可，作用于同一 tty 设备）。
/// 在 spawn 后立即调用也能在子进程启动前生效——winsize 是 tty 设备属性，
/// 不依赖子进程是否存在，因此无消息时序竞态。
pub(crate) fn set_winsize(fd: RawFd, rows: u16, cols: u16) -> Result<()> {
    unsafe {
        let ws = libc::winsize {
            ws_row: rows as libc::c_ushort,
            ws_col: cols as libc::c_ushort,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        if libc::ioctl(fd, libc::TIOCSWINSZ, &ws) != 0 {
            return Err(anyhow!("TIOCSWINSZ: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pty_output_nl_maps_to_crlf() {
        // termios 保持内核默认（含 OPOST|ONLCR）：子进程输出里的 \n 翻译成 \r\n，
        // 否则终端网格的 linefeed 只下移不归列 → ls 等输出逐行递增缩进错位。
        let (master, _slave) = open_pty().unwrap();
        let mut termios: libc::termios = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(master.fd(), &mut termios) }, 0);
        assert_eq!(
            termios.c_oflag & (libc::OPOST | libc::ONLCR),
            libc::OPOST | libc::ONLCR,
            "PTY 输出必须保持 OPOST|ONLCR（\\n → \\r\\n）"
        );
    }

    #[test]
    fn pty_default_termios_has_echo_and_canonical() {
        // 保持内核默认 termios：cat 等依赖内核 ECHO 回显的程序输入可见；
        // 若设 raw（关 ECHO/ICANON），终端里输入字符无显示。
        let (master, _slave) = open_pty().unwrap();
        let mut termios: libc::termios = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(master.fd(), &mut termios) }, 0);
        assert_ne!(
            termios.c_lflag & libc::ECHO,
            0,
            "内核回显必须开启（cat 等程序输入可见）"
        );
        assert_ne!(
            termios.c_lflag & libc::ICANON,
            0,
            "canonical 行缓冲应开启（程序按需自行关闭）"
        );
    }
}
