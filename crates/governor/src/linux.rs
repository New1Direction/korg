//! Bootstrap runs before Tokio creates threads. Only the listening socket crosses
//! the network namespace. Upstream sockets are opened by the outer governor.
use anyhow::{ensure, Context, Result};
use nix::{
    mount::{mount, MsFlags},
    sched::{unshare, CloneFlags},
    sys::{
        socket::{recvmsg, sendmsg, ControlMessage, ControlMessageOwned, MsgFlags},
        wait::{waitpid, WaitStatus},
    },
    unistd::{fork, getgid, getuid, ForkResult},
};
use std::{
    ffi::OsString,
    fs,
    io::{IoSlice, IoSliceMut},
    net::TcpListener,
    os::fd::{AsRawFd, FromRawFd},
    os::unix::net::UnixStream,
    path::Path,
    process::Command,
};

pub fn receive(socket: UnixStream) -> Result<TcpListener> {
    let mut byte = [0u8];
    let mut slices = [IoSliceMut::new(&mut byte)];
    let mut buffer = nix::cmsg_space!([i32; 1]);
    let msg = recvmsg::<()>(
        socket.as_raw_fd(),
        &mut slices,
        Some(&mut buffer),
        MsgFlags::MSG_CMSG_CLOEXEC,
    )?;
    for control in msg.cmsgs()? {
        if let ControlMessageOwned::ScmRights(fds) = control {
            ensure!(fds.len() == 1, "expected one proxy listener");
            return Ok(unsafe { TcpListener::from_raw_fd(fds[0]) });
        }
    }
    anyhow::bail!("Linux sandbox exited before binding its private proxy")
}

pub fn bootstrap(args: &[OsString]) -> Result<i32> {
    ensure!(
        args.len() >= 4,
        "internal sandbox requires fd, audit directory, port and command"
    );
    let fd = args[0].to_str().unwrap_or("").parse::<i32>()?;
    ensure!(fd >= 3, "invalid control descriptor");
    let control = unsafe { UnixStream::from_raw_fd(fd) };
    let root = Path::new(&args[1]);
    let port = args[2].to_str().unwrap_or("").parse::<u16>()?;
    let uid = getuid();
    let gid = getgid();
    unshare(CloneFlags::CLONE_NEWUSER).context(
        "creating a user namespace (the kernel must permit unprivileged user namespaces)",
    )?;
    fs::write("/proc/self/uid_map", format!("{uid} {uid} 1"))?;
    fs::write("/proc/self/setgroups", "deny")?;
    fs::write("/proc/self/gid_map", format!("{gid} {gid} 1"))?;
    unshare(CloneFlags::CLONE_NEWNET | CloneFlags::CLONE_NEWNS | CloneFlags::CLONE_NEWPID)?;
    mount(
        None::<&str>,
        "/",
        None::<&str>,
        MsFlags::MS_REC | MsFlags::MS_PRIVATE,
        None::<&str>,
    )?;
    mount(
        Some(root),
        root,
        None::<&str>,
        MsFlags::MS_BIND,
        None::<&str>,
    )?;
    mount(
        None::<&str>,
        root,
        None::<&str>,
        MsFlags::MS_REMOUNT | MsFlags::MS_BIND | MsFlags::MS_RDONLY,
        None::<&str>,
    )?;
    match unsafe { fork() }? {
        ForkResult::Parent { child } => {
            drop(control);
            loop {
                match waitpid(child, None) {
                    Ok(WaitStatus::Exited(_, code)) => return Ok(code),
                    Ok(WaitStatus::Signaled(_, sig, _)) => return Ok(128 + sig as i32),
                    Err(nix::errno::Errno::EINTR) => continue,
                    Err(e) => return Err(e.into()),
                    _ => continue,
                }
            }
        }
        ForkResult::Child => {}
    }
    mount(
        Some("proc"),
        "/proc",
        Some("proc"),
        MsFlags::MS_NOSUID | MsFlags::MS_NODEV | MsFlags::MS_NOEXEC,
        None::<&str>,
    )?;
    let socket = std::net::UdpSocket::bind(("0.0.0.0", 0))?;
    let mut interface: libc::ifreq = unsafe { std::mem::zeroed() };
    interface.ifr_name[0] = b'l' as _;
    interface.ifr_name[1] = b'o' as _;
    unsafe {
        syscall(libc::ioctl(
            socket.as_raw_fd(),
            libc::SIOCGIFFLAGS as _,
            &mut interface,
        ))?;
        interface.ifr_ifru.ifru_flags |= libc::IFF_UP as libc::c_short;
        syscall(libc::ioctl(
            socket.as_raw_fd(),
            libc::SIOCSIFFLAGS as _,
            &interface,
        ))?;
    }
    drop(socket);
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    listener.set_nonblocking(true)?;
    sendmsg::<()>(
        control.as_raw_fd(),
        &[IoSlice::new(b"L")],
        &[ControlMessage::ScmRights(&[listener.as_raw_fd()])],
        MsgFlags::empty(),
        None,
    )?;
    drop(listener);
    drop(control);
    // Only PID 1 sets up the mount and network. Clear its capabilities before
    // launching any user code, including when the invoking UID was zero.
    let last: u32 = fs::read_to_string("/proc/sys/kernel/cap_last_cap")?
        .trim()
        .parse()?;
    unsafe {
        syscall(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
        syscall(libc::prctl(libc::PR_SET_SECUREBITS, 3, 0, 0, 0))?; // NOROOT and lock
        for cap in 0..=last {
            syscall(libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0))?;
        }
        let header = [0x20080522u32, 0];
        let data = [0u32; 6];
        syscall(libc::syscall(libc::SYS_capset, header.as_ptr(), data.as_ptr()) as i32)?;
    }
    // The kernel tears down every remaining process when this namespace init exits.
    let mut child = Command::new(&args[3]).args(&args[4..]).spawn()?;
    let pid = nix::unistd::Pid::from_raw(child.id() as i32);
    loop {
        match waitpid(None, None) {
            Ok(WaitStatus::Exited(id, code)) if id == pid => return Ok(code),
            Ok(WaitStatus::Signaled(id, sig, _)) if id == pid => return Ok(128 + sig as i32),
            Err(nix::errno::Errno::EINTR) => continue,
            Err(e) => {
                let _ = child.kill();
                return Err(e.into());
            }
            _ => {}
        }
    }
}
fn syscall(result: i32) -> Result<()> {
    if result < 0 {
        Err(std::io::Error::last_os_error().into())
    } else {
        Ok(())
    }
}
