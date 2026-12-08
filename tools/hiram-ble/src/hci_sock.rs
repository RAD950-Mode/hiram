//! Raw Linux `AF_BLUETOOTH` / `HCI_CHANNEL_USER` socket — zero BlueZ, zero D-Bus, zero external crates.

use std::io;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod sys {
    use std::ffi::{c_int, c_short, c_ulong, c_void};

    pub const AF_BLUETOOTH: c_int = 31;
    pub const SOCK_RAW: c_int = 3;
    pub const SOCK_CLOEXEC: c_int = 0x80000;
    pub const BTPROTO_HCI: c_int = 1;
    pub const HCI_CHANNEL_USER: u16 = 1;
    pub const POLLIN: c_short = 0x0001;
    /// `_IOW('H', 202, int)` = bring HCI device DOWN so `HCI_CHANNEL_USER` can bind exclusively.
    pub const HCIDEVDOWN: c_ulong = 0x4004_48CA;

    #[repr(C)]
    pub struct SockAddrHci {
        pub hci_family: u16,
        pub hci_dev: u16,
        pub hci_channel: u16,
    }

    #[repr(C)]
    pub struct PollFd {
        pub fd: c_int,
        pub events: c_short,
        pub revents: c_short,
    }

    extern "C" {
        pub fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int;
        pub fn bind(sockfd: c_int, addr: *const c_void, addrlen: u32) -> c_int;
        pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        pub fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
        pub fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        pub fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
        pub fn close(fd: c_int) -> c_int;
    }
}

pub struct HciUserSocket {
    #[cfg(target_os = "linux")]
    fd: i32,
    dev_id: u16,
}

impl HciUserSocket {
    /// Open `hci<dev_id>` in exclusive `HCI_CHANNEL_USER` mode (automatically brings it DOWN first
    /// so the Linux kernel / BlueZ hands 100% of raw HCI frames directly to this process).
    #[cfg(target_os = "linux")]
    pub fn open(dev_id: u16) -> io::Result<Self> {
        use sys::*;
        unsafe {
            // 1. Bring the kernel interface DOWN first (required by Linux before binding HCI_CHANNEL_USER).
            let ctl = socket(AF_BLUETOOTH, SOCK_RAW | SOCK_CLOEXEC, BTPROTO_HCI);
            if ctl < 0 {
                return Err(io::Error::last_os_error());
            }
            let r = ioctl(ctl, HCIDEVDOWN, dev_id as std::ffi::c_ulong);
            let err = io::Error::last_os_error();
            close(ctl);
            if r < 0 && err.raw_os_error() != Some(100) /* ENETDOWN */ && err.raw_os_error() != Some(114) /* EALREADY */ {
                // EPERM/EACCES -> report clearly; ignore if already down.
                if err.raw_os_error() == Some(1) || err.raw_os_error() == Some(13) {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("HCIDEVDOWN hci{dev_id} failed ({err}): run with sudo or CAP_NET_ADMIN"),
                    ));
                }
            }
            // Brief settle for kernel to finish tearing down hci_dev before user-channel bind.
            std::thread::sleep(Duration::from_millis(60));

            // 2. Open & bind exclusive HCI_CHANNEL_USER socket.
            let fd = socket(AF_BLUETOOTH, SOCK_RAW | SOCK_CLOEXEC, BTPROTO_HCI);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let addr = SockAddrHci {
                hci_family: AF_BLUETOOTH as u16,
                hci_dev: dev_id,
                hci_channel: HCI_CHANNEL_USER,
            };
            let mut last_err = None;
            for _ in 0..10 {
                if bind(
                    fd,
                    (&addr as *const SockAddrHci).cast(),
                    std::mem::size_of::<SockAddrHci>() as u32,
                ) == 0
                {
                    last_err = None;
                    break;
                }
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(16) /* EBUSY while kernel finishes hci_dev_close */ {
                    last_err = Some(e);
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                close(fd);
                return Err(io::Error::new(
                    e.kind(),
                    format!("bind HCI_CHANNEL_USER hci{dev_id} failed: {e}"),
                ));
            }
            if let Some(e) = last_err {
                close(fd);
                return Err(io::Error::new(
                    e.kind(),
                    format!("hci{dev_id} stayed EBUSY for HCI_CHANNEL_USER: {e}"),
                ));
            }
            Ok(Self { fd, dev_id })
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn open(dev_id: u16) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("HCI_CHANNEL_USER (hci{dev_id}) is Linux-only"),
        ))
    }

    pub fn dev_id(&self) -> u16 {
        self.dev_id
    }

    /// Write one complete H4 packet (`[0x01|0x02, ...]`).
    #[cfg(target_os = "linux")]
    pub fn write_packet(&self, pkt: &[u8]) -> io::Result<()> {
        let n = unsafe { sys::write(self.fd, pkt.as_ptr().cast(), pkt.len()) };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else if (n as usize) != pkt.len() {
            Err(io::Error::new(
                io::ErrorKind::WriteZero,
                format!("short HCI write: {n}/{}", pkt.len()),
            ))
        } else {
            Ok(())
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn write_packet(&self, _pkt: &[u8]) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Linux-only"))
    }

    /// Read one complete H4 packet with timeout, returning `(packet, arrival_instant)`.
    #[cfg(target_os = "linux")]
    pub fn read_packet(&self, timeout: Duration) -> io::Result<Option<(Vec<u8>, Instant)>> {
        let mut pfd = sys::PollFd {
            fd: self.fd,
            events: sys::POLLIN,
            revents: 0,
        };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        let r = unsafe { sys::poll(&mut pfd, 1, ms) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                return Ok(None);
            }
            return Err(e);
        }
        if r == 0 {
            return Ok(None);
        }
        let mut buf = vec![0u8; 2048];
        let n = unsafe { sys::read(self.fd, buf.as_mut_ptr().cast(), buf.len()) };
        let ts = Instant::now();
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted || e.kind() == io::ErrorKind::WouldBlock {
                return Ok(None);
            }
            return Err(e);
        }
        buf.truncate(n as usize);
        Ok(Some((buf, ts)))
    }

    #[cfg(not(target_os = "linux"))]
    pub fn read_packet(&self, _timeout: Duration) -> io::Result<Option<(Vec<u8>, Instant)>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Linux-only"))
    }
}

impl Drop for HciUserSocket {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            sys::close(self.fd);
        }
    }
}
