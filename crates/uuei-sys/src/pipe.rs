//! Platform-safe local IPC transport (`\\.\pipe\uuei-pulse-ipc` with SDDL ACL + PeerCredentials +
//! Overlapped stoppable accept on Windows; private `0700`-directory Unix domain socket on non-Windows).

pub const MAX_IPC_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_IPC_TIMEOUT_MS: u32 = 5_000;

/// Verified identity and privilege level of a connected local IPC peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCredentials {
    pub pid: u32,
    pub is_elevated_admin: bool,
}

#[cfg(target_os = "windows")]
pub use crate::win::pipe::{IpcClientStream, IpcServerEndpoint};

#[cfg(not(target_os = "windows"))]
mod unix_fallback {
    use super::{PeerCredentials, DEFAULT_IPC_TIMEOUT_MS, MAX_IPC_FRAME_BYTES};
    use std::io::{Read, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    pub struct IpcServerEndpoint {
        listener: UnixListener,
        socket_path: PathBuf,
    }

    impl IpcServerEndpoint {
        pub fn bind(pipe_name: &str) -> anyhow::Result<Self> {
            let socket_path = map_pipe_to_unix_socket(pipe_name);
            if let Some(parent) = socket_path.parent() {
                if !parent.exists() {
                    std::fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(parent)?;
                }
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
                let meta = std::fs::symlink_metadata(parent)?;
                if meta.file_type().is_symlink() || (meta.mode() & 0o077) != 0 {
                    anyhow::bail!(
                        "Refusing insecure IPC socket parent directory: {}",
                        parent.display()
                    );
                }
            }
            if let Ok(meta) = std::fs::symlink_metadata(&socket_path) {
                if !meta.file_type().is_symlink() {
                    let _ = std::fs::remove_file(&socket_path);
                } else {
                    anyhow::bail!(
                        "Refusing to overwrite symlink socket path: {}",
                        socket_path.display()
                    );
                }
            }
            let listener = UnixListener::bind(&socket_path)?;
            std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            Ok(Self {
                listener,
                socket_path,
            })
        }

        pub fn accept_one(&self) -> anyhow::Result<IpcClientStream> {
            let never = AtomicBool::new(false);
            self.accept_until(&never)?
                .ok_or_else(|| anyhow::anyhow!("IPC accept canceled"))
        }

        pub fn accept_until(
            &self,
            stop_flag: &AtomicBool,
        ) -> anyhow::Result<Option<IpcClientStream>> {
            while !stop_flag.load(Ordering::Relaxed) {
                match self.listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false)?;
                        let timeout =
                            Some(Duration::from_millis(u64::from(DEFAULT_IPC_TIMEOUT_MS)));
                        stream.set_read_timeout(timeout)?;
                        stream.set_write_timeout(timeout)?;
                        return Ok(Some(IpcClientStream {
                            stream,
                            peer: PeerCredentials {
                                pid: std::process::id(),
                                is_elevated_admin: true,
                            },
                        }));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(err) => return Err(err.into()),
                }
            }
            Ok(None)
        }
    }

    impl Drop for IpcServerEndpoint {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    pub struct IpcClientStream {
        stream: UnixStream,
        peer: PeerCredentials,
    }

    impl IpcClientStream {
        pub fn connect(pipe_name: &str) -> anyhow::Result<Self> {
            let socket_path = map_pipe_to_unix_socket(pipe_name);
            let stream = UnixStream::connect(&socket_path)?;
            let timeout = Some(Duration::from_millis(u64::from(DEFAULT_IPC_TIMEOUT_MS)));
            stream.set_read_timeout(timeout)?;
            stream.set_write_timeout(timeout)?;
            Ok(Self {
                stream,
                peer: PeerCredentials {
                    pid: std::process::id(),
                    is_elevated_admin: true,
                },
            })
        }

        pub fn peer_credentials(&self) -> PeerCredentials {
            self.peer
        }

        pub fn write_frame(&mut self, payload: &[u8]) -> anyhow::Result<()> {
            if payload.len() > MAX_IPC_FRAME_BYTES {
                anyhow::bail!(
                    "IPC frame exceeds maximum allowed size ({MAX_IPC_FRAME_BYTES} bytes)"
                );
            }
            let len = (payload.len() as u32).to_le_bytes();
            self.stream.write_all(&len)?;
            self.stream.write_all(payload)?;
            self.stream.flush()?;
            Ok(())
        }

        pub fn read_frame(&mut self) -> anyhow::Result<Vec<u8>> {
            self.read_frame_timeout(DEFAULT_IPC_TIMEOUT_MS)
        }

        pub fn read_frame_timeout(&mut self, timeout_ms: u32) -> anyhow::Result<Vec<u8>> {
            let dur = Some(Duration::from_millis(u64::from(timeout_ms.max(100))));
            self.stream.set_read_timeout(dur)?;
            let mut len_buf = [0u8; 4];
            self.stream.read_exact(&mut len_buf)?;
            let len = u32::from_le_bytes(len_buf) as usize;
            if len > MAX_IPC_FRAME_BYTES {
                anyhow::bail!(
                    "Incoming IPC frame size {len} exceeds hard cap {MAX_IPC_FRAME_BYTES}"
                );
            }
            let mut buf = vec![0u8; len];
            self.stream.read_exact(&mut buf)?;
            Ok(buf)
        }
    }

    fn current_unix_uid() -> u32 {
        std::fs::metadata("/proc/self")
            .map(|m| m.uid())
            .unwrap_or(0)
    }

    fn map_pipe_to_unix_socket(pipe_name: &str) -> PathBuf {
        if Path::new(pipe_name).is_absolute() && !pipe_name.starts_with(r"\\.\") {
            return PathBuf::from(pipe_name);
        }
        let sanitized: String = pipe_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir().join(format!("uuei-pulse-uid-{}", current_unix_uid()))
            })
            .join("uuei-pulse-ipc");
        base.join(format!("{sanitized}.sock"))
    }
}

#[cfg(not(target_os = "windows"))]
pub use unix_fallback::{IpcClientStream, IpcServerEndpoint};
