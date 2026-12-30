use super::*;

pub(super) fn signal_ready(
    ready: &mut Option<Sender<Result<(), DaemonError>>>,
) -> Result<(), DaemonError> {
    if let Some(sender) = ready.take() {
        sender
            .send(Ok(()))
            .map_err(|_| DaemonError::Message("the ready channel closed".to_string()))?;
    }
    Ok(())
}

pub(super) fn watch_stop_signals(stop: Arc<AtomicBool>, cancel: CancellationToken) {
    let stop_ctrlc = Arc::clone(&stop);
    let cancel_ctrlc = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            stop_ctrlc.store(true, Ordering::Relaxed);
            cancel_ctrlc.cancel();
        }
    });

    // `kill` and systemd send SIGTERM. Without a handler the daemon dies at once
    // and leaves each service running in its own process group.
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        let stop = Arc::clone(&stop);
        let cancel = cancel.clone();
        tokio::spawn(async move {
            if term.recv().await.is_some() {
                stop.store(true, Ordering::Relaxed);
                cancel.cancel();
            }
        });
    }

    tokio::spawn(async move {
        while !stop.load(Ordering::Relaxed) {
            tokio::select! {
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(Duration::from_millis(40)) => {}
            }
        }
        cancel.cancel();
    });
}

pub(super) fn bind_ready(path: &Path) -> Result<UnixListener, DaemonError> {
    let std_listener = bind_socket(path)?;
    std_listener.set_nonblocking(true).map_err(|source| {
        let _ = std::fs::remove_file(path);
        DaemonError::Io {
            path: path.to_path_buf(),
            source,
        }
    })?;
    UnixListener::from_std(std_listener).map_err(|source| {
        let _ = std::fs::remove_file(path);
        DaemonError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

/// A live listener answers `connect`.
/// A missing path and a stale socket do not.
pub(super) fn socket_is_listening(path: &Path) -> Result<bool, DaemonError> {
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_stream) => Ok(true),
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.kind() == std::io::ErrorKind::ConnectionRefused =>
        {
            Ok(false)
        }
        Err(source) => Err(DaemonError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

pub(super) fn bind_socket(path: &Path) -> Result<StdUnixListener, DaemonError> {
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        prepare_socket_dir(parent)?;
    }
    if socket_is_listening(path)? {
        return Err(DaemonError::Message(format!(
            "mancerd is already listening on {}",
            path.display()
        )));
    }
    replace_socket(path)?;
    let listener = StdUnixListener::bind(path).map_err(|source| DaemonError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    chmod_socket(path)?;
    Ok(listener)
}

pub(super) async fn accept_loop(
    listener: UnixListener,
    stop: &AtomicBool,
    cancel: &CancellationToken,
    parts: &SharedParts,
) {
    let mut conns = JoinSet::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            accepted = listener.accept() => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok((stream, _)) = accepted else {
                    break;
                };
                let conn_parts = parts.clone();
                let conn_cancel = cancel.child_token();
                conns.spawn(async move {
                    serve_connection(stream, conn_cancel, conn_parts).await;
                });
            }
        }
    }
    conns.abort_all();
    while conns.join_next().await.is_some() {}
}

pub(super) async fn serve_connection(
    stream: UnixStream,
    conn_cancel: CancellationToken,
    parts: SharedParts,
) {
    let (read_half, mut write_half) = stream.into_split();
    let (tx, mut rx) = mpsc::channel::<Arc<[u8]>>(CONN_QUEUE_CAP);
    let conn_id = parts.hub.attach_conn(tx, conn_cancel.clone());

    let writer_cancel = conn_cancel.clone();
    let writer = tokio::spawn(async move {
        loop {
            let frame = tokio::select! {
                biased;
                () = writer_cancel.cancelled() => break,
                next = rx.recv() => match next {
                    Some(frame) => frame,
                    None => break,
                },
            };
            let timed = tokio::time::timeout(WRITE_TIMEOUT, async {
                write_half.write_all(&frame).await?;
                write_half.flush().await
            })
            .await;
            if !matches!(timed, Ok(Ok(()))) {
                writer_cancel.cancel();
                break;
            }
        }
    });

    let mut reader = BufReader::new(read_half);
    loop {
        let read_res = tokio::select! {
            biased;
            () = conn_cancel.cancelled() => break,
            res = read_frame_async(&mut reader) => res,
        };
        match read_res {
            Ok(bytes) => dispatch(conn_id, &bytes, &parts),
            Err(ProtocolError::Disconnected) => break,
            Err(ProtocolError::FrameTooLarge) => {
                parts.hub.send_event(ServerNotice::Error {
                    source: None,
                    message: cap("the socket frame is larger than 1 MiB"),
                });
            }
            Err(error) => {
                parts.hub.send_event(ServerNotice::Error {
                    source: None,
                    message: cap(&error.to_string()),
                });
                break;
            }
        }
    }

    conn_cancel.cancel();
    let _ = writer.await;
    if let Some(session_id) = parts.hub.detach_conn(conn_id) {
        parts.terminals.shutdown_session(&session_id);
        parts.services.stop_session(&session_id);
    }
}

pub(super) async fn read_frame_async<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, ProtocolError> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|source| ProtocolError::Io {
                path: PathBuf::from("socket"),
                source,
            })?;
        if available.is_empty() {
            if buf.is_empty() {
                return Err(ProtocolError::Disconnected);
            }
            return Err(ProtocolError::Message(
                "the frame has no newline".to_string(),
            ));
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            if buf.len().saturating_add(pos) > MAX_FRAME_BYTES {
                reader.consume(pos.saturating_add(1));
                return Err(ProtocolError::FrameTooLarge);
            }
            buf.extend_from_slice(&available[..=pos]);
            reader.consume(pos.saturating_add(1));
            pop_newline(&mut buf);
            return Ok(buf);
        }
        if buf.len().saturating_add(available.len()) > MAX_FRAME_BYTES {
            drain_until_newline_async(reader).await?;
            return Err(ProtocolError::FrameTooLarge);
        }
        let count = available.len();
        buf.extend_from_slice(available);
        reader.consume(count);
    }
}

pub(super) async fn drain_until_newline_async<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<(), ProtocolError> {
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|source| ProtocolError::Io {
                path: PathBuf::from("socket"),
                source,
            })?;
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            reader.consume(pos.saturating_add(1));
            return Ok(());
        }
        let count = available.len();
        reader.consume(count);
    }
}

pub(super) fn pop_newline(buf: &mut Vec<u8>) {
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
}
