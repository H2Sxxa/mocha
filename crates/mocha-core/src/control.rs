use std::{
    io::{self, BufReader},
    net::{TcpListener, TcpStream},
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::model::PatchFile;

mod version;
pub mod versions;

pub use version::*;

pub struct ControlServer {
    option: String,
    handle: Option<thread::JoinHandle<io::Result<ControlResult>>>,
}

impl ControlServer {
    pub fn start(files: Arc<[PatchFile]>, timeout: Duration) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let token = token();
        let option = format!("tcp://127.0.0.1:{port}/{token}");
        let expected = token;
        let handle = thread::spawn(move || serve(listener, expected, files, timeout));
        Ok(Self {
            option,
            handle: Some(handle),
        })
    }

    pub fn option(&self) -> &str {
        &self.option
    }

    pub fn wait(mut self) -> io::Result<ControlResult> {
        let handle = self.handle.take().ok_or_else(|| {
            io::Error::new(io::ErrorKind::Other, "control server was already joined")
        })?;
        handle
            .join()
            .map_err(|_| io::Error::new(io::ErrorKind::Other, "control server panicked"))?
    }
}

fn serve(
    listener: TcpListener,
    expected_token: String,
    files: Arc<[PatchFile]>,
    timeout: Duration,
) -> io::Result<ControlResult> {
    let (stream, _) = accept_with_timeout(&listener, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;

    let reader_stream = stream.try_clone()?;
    let mut reader = BufReader::new(reader_stream);
    let token = read_handshake(&mut reader)?;
    if token != expected_token {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "control handshake token did not match",
        ));
    }

    let mut writer = stream;
    write_package(&mut writer, &files)?;
    read_result(&mut reader)
}

fn accept_with_timeout(
    listener: &TcpListener,
    timeout: Duration,
) -> io::Result<(TcpStream, std::net::SocketAddr)> {
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((connection, address)) => {
                connection.set_nonblocking(false)?;
                return Ok((connection, address));
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "timed out waiting for the agent control connection",
                    ));
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

fn token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{:x}{:x}", std::process::id(), nanos)
}
