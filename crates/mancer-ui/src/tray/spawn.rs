use super::*;

impl TrayState {
    pub(super) fn new() -> Self {
        Self {
            client: None,
            session: None,
            threads: Vec::new(),
            bots: Vec::new(),
            failed_turns: HashSet::new(),
        }
    }

    pub(super) fn disconnect(&mut self) {
        self.client = None;
        self.session = None;
        self.failed_turns.clear();
    }

    pub(super) fn poll(&mut self) -> Snapshot {
        if self.client.is_none() {
            self.client = Client::connect(&default_socket_path()).ok();
            self.session = None;
            self.failed_turns.clear();
        }
        let Some(connected) = self.client.as_ref() else {
            return Snapshot::down();
        };
        if self.session.is_none() {
            match connected.session_start() {
                Ok(started) => self.session = Some(started.session_id),
                Err(_) => {
                    self.disconnect();
                    return Snapshot::down();
                }
            }
        }
        let Some(current) = self.session.as_ref() else {
            return Snapshot::down();
        };
        let rows = match connected.threads(current) {
            Ok(rows) => rows,
            Err(_) => {
                self.disconnect();
                return Snapshot::down();
            }
        };
        self.threads = rows;
        if let Ok(bots) = connected.bots(current) {
            self.bots = bots;
        }
        let approvals = connected.approvals(current).unwrap_or_default();
        Snapshot::from_lists(&self.threads, &approvals)
    }

    pub(super) fn on_notice(&mut self, notice: ServerNotice) -> Option<SystemNotice> {
        match notice {
            ServerNotice::TurnStarted { source, .. }
            | ServerNotice::Assistant { source, .. }
            | ServerNotice::Thinking { source, .. }
            | ServerNotice::Tool { source, .. } => {
                self.failed_turns.remove(&source);
                None
            }
            ServerNotice::BotChanged { bot } => {
                if let Some(existing) = self
                    .bots
                    .iter_mut()
                    .find(|item| item.config.id == bot.config.id)
                {
                    *existing = bot;
                } else {
                    self.bots.push(bot);
                }
                None
            }
            ServerNotice::PermissionRequested { request } => {
                let title = request
                    .source
                    .as_turn_source()
                    .as_ref()
                    .and_then(|source| thread_title_from_rows(&self.threads, source));
                Some(build_permission_notice(&request, title, &self.bots))
            }
            ServerNotice::QuestionRequested { request } => {
                let title = request
                    .source
                    .as_turn_source()
                    .as_ref()
                    .and_then(|source| thread_title_from_rows(&self.threads, source));
                Some(build_question_notice(&request, title, &self.bots))
            }
            ServerNotice::TakeoverRequested {
                bot_id, thread_id, ..
            } => {
                let target = TurnSource::Bot {
                    bot_id,
                    thread_id: if thread_id.is_empty() {
                        "main".to_string()
                    } else {
                        thread_id
                    },
                };
                let title = thread_title_from_rows(&self.threads, &target);
                Some(build_thread_notice(
                    NoticeKind::Takeover,
                    &target,
                    title,
                    &self.bots,
                ))
            }
            ServerNotice::Error {
                source: Some(source),
                ..
            } => {
                self.failed_turns.insert(source.clone());
                let title = thread_title_from_rows(&self.threads, &source);
                Some(build_thread_notice(
                    NoticeKind::Failed,
                    &source,
                    title,
                    &self.bots,
                ))
            }
            ServerNotice::TurnEnded { source } => {
                if self.failed_turns.remove(&source) {
                    return None;
                }
                let title = thread_title_from_rows(&self.threads, &source);
                Some(build_thread_notice(
                    NoticeKind::Finished,
                    &source,
                    title,
                    &self.bots,
                ))
            }
            _ => None,
        }
    }
}

pub(super) fn post_if_window_closed_with(
    lock_path: &Path,
    notice: SystemNotice,
    poster: impl FnOnce(SystemNotice),
) -> bool {
    if !crate::instance::window_lock_is_free_at(lock_path) {
        return false;
    }
    poster(notice);
    true
}

pub(super) fn spawn_notification(notice: SystemNotice) {
    let mut builder = notify_rust::Notification::new();
    builder
        .appname("Mancer")
        .summary(&notice.title)
        .body(&notice.body)
        .icon("mancer")
        .action("default", "default");
    let built = builder.finalize();
    let result = thread::Builder::new()
        .name("tray-notification".to_string())
        .spawn(move || match built.show() {
            Ok(handle) => handle.wait_for_action(|action| {
                if action == "default" {
                    open_window();
                }
            }),
            Err(error) => eprintln!("mancer: failed to show tray notification: {error}"),
        });
    if let Err(error) = result {
        eprintln!("mancer: failed to spawn tray notification thread: {error}");
    }
}

pub(super) fn hold_lock() -> Option<File> {
    let dir = default_socket_dir();
    prepare_socket_dir(&dir).ok()?;
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("tray.lock"))
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(error)) => {
            eprintln!("mancer: the tray lock failed: {error}");
            None
        }
    }
}

pub(super) fn open_window() {
    let Some(exe) = current_bin() else {
        return;
    };
    spawn_detached(Command::new(exe));
}

/// Restart the user service. The next poll connects again.
pub(super) fn reset_daemon() {
    let mut command = Command::new("systemctl");
    command.args(["--user", "restart", "mancerd.service"]);
    spawn_detached(command);
}

/// The running program after `install` replaces the file.
/// Linux then reports the old path with a ` (deleted)` suffix.
pub(super) fn current_bin() -> Option<PathBuf> {
    restored_bin(&std::env::current_exe().ok()?)
}

pub(super) fn restored_bin(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let text = path.to_string_lossy();
    let trimmed = text.strip_suffix(" (deleted)")?;
    let restored = PathBuf::from(trimmed);
    restored.is_file().then_some(restored)
}

pub(super) fn spawn_detached(mut command: Command) {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    match child {
        Ok(mut child) => {
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => eprintln!("mancer: the program did not start: {error}"),
    }
}

pub(super) fn icon_theme_path() -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.map(|dir| dir.join(".local/share/icons").display().to_string())
        .unwrap_or_default()
}

pub(super) fn load_icons() -> Vec<Icon> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let path = PathBuf::from(home).join(".local/share/icons/hicolor/32x32/apps/mancer.png");
    load_png(&path).into_iter().collect()
}

pub(super) fn load_png(path: &Path) -> Option<Icon> {
    let file = File::open(path).ok()?;
    let decoder = png::Decoder::new(BufReader::new(file));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let data = match info.color_type {
        png::ColorType::Rgba => rgba_to_argb(bytes)?,
        png::ColorType::Rgb => rgb_to_argb(bytes)?,
        _ => return None,
    };
    Some(Icon {
        width: i32::try_from(info.width).ok()?,
        height: i32::try_from(info.height).ok()?,
        data,
    })
}

pub(super) fn rgba_to_argb(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut data = bytes.to_vec();
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    Some(data)
}

pub(super) fn rgb_to_argb(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.len().is_multiple_of(3) {
        return None;
    }
    let mut data = Vec::with_capacity(bytes.len() / 3 * 4);
    for pixel in bytes.as_chunks::<3>().0 {
        data.extend_from_slice(&[255, pixel[0], pixel[1], pixel[2]]);
    }
    Some(data)
}

pub(super) fn thread_label(row: &ThreadRow) -> String {
    let who = match &row.target {
        TurnSource::Agent { agent, .. } => agent.as_str(),
        TurnSource::Bot { bot_id, .. } => bot_id.as_str(),
        TurnSource::Chief { .. } => "Chief",
    };
    let title = row.title.trim();
    let title = if title.is_empty() {
        row.target.thread_id()
    } else {
        title
    };
    menu_text(&format!("{who}: {title}"))
}

pub(super) fn menu_text(text: &str) -> String {
    let clipped: String = text.trim().chars().take(80).collect();
    clipped.replace('_', "__")
}
