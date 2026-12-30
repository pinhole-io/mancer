use super::child::{prepared, stop_child};
use super::*;

pub(super) async fn http_ok(url: &str) -> bool {
    let Some((port, path)) = http_request(url) else {
        return false;
    };
    let connect = tokio::time::timeout(
        HEALTH_TIMEOUT,
        TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))),
    )
    .await;
    let Ok(Ok(mut stream)) = connect else {
        return false;
    };
    let request = format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    if tokio::time::timeout(
        HEALTH_TIMEOUT,
        tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes()),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .is_none()
    {
        return false;
    }
    let mut buf = [0u8; 64];
    let Ok(Ok(count)) = tokio::time::timeout(HEALTH_TIMEOUT, stream.read(&mut buf)).await else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..count]);
    head.split_whitespace()
        .nth(1)
        .is_some_and(|code| code.starts_with('2'))
}

pub(super) fn http_request(url: &str) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (tail, path_at) = if let Some(rest) = rest.strip_prefix('[') {
        let end = rest.find(']')?;
        (
            &rest[end + 1..],
            rest[end + 1..].find('/').map(|index| end + 1 + index),
        )
    } else {
        (rest, rest.find('/'))
    };
    let _ = tail;
    let path = path_at
        .map(|index| rest[index..].to_string())
        .unwrap_or_else(|| "/".to_string());
    let authority = match path_at {
        Some(index) => &rest[..index],
        None => rest,
    };
    let authority = authority.strip_prefix('[').unwrap_or(authority);
    let authority = authority.strip_suffix(']').unwrap_or(authority);
    let port = authority.rsplit_once(':')?.1.parse().ok()?;
    Some((port, path))
}

pub(super) async fn command_ok(spec: &Spec, port: u16, run: &str) -> bool {
    let mut command = prepared(spec, run, port);
    command.stdout(Stdio::null());
    command.stderr(Stdio::null());
    command.kill_on_drop(true);
    command.process_group(0);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(status)) => status.success(),
        _ => {
            stop_child(&mut child).await;
            false
        }
    }
}
