//! Copy stdio to the daemon MCP socket.
//!
//! Pass the session socket path as the first argument when `mancerd` does not use the default path.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;

use mancer_protocol::{default_socket_path, mcp_socket_path};

fn main() -> ExitCode {
    let session = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(default_socket_path);
    let path = mcp_socket_path(&session);
    let stream = match UnixStream::connect(&path) {
        Ok(stream) => stream,
        Err(_) => {
            eprintln!("mancer-mcp: the daemon is not running");
            return ExitCode::from(1);
        }
    };
    let mut outbound = match stream.try_clone() {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("mancer-mcp: {error}");
            return ExitCode::from(1);
        }
    };
    let writer = thread::spawn(move || {
        let mut input = io::stdin().lock();
        let mut buffer = [0_u8; 8192];
        loop {
            let count = match input.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => count,
            };
            if outbound.write_all(&buffer[..count]).is_err() {
                break;
            }
        }
        let _ = outbound.shutdown(std::net::Shutdown::Write);
    });
    let mut output = io::stdout().lock();
    let mut inbound = stream;
    let mut buffer = [0_u8; 8192];
    loop {
        let count = match inbound.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => count,
        };
        if output.write_all(&buffer[..count]).is_err() {
            break;
        }
    }
    let _ = writer.join();
    ExitCode::SUCCESS
}
