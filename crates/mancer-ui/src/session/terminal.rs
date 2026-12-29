use super::*;

impl Link {
    pub(crate) fn jobs(&self) {
        let _ = self.commands.send(Command::Jobs);
    }

    pub(crate) fn run_job(&self, id: String) {
        let _ = self.commands.send(Command::JobRun(id));
    }

    pub(crate) fn pause_job(&self, id: String) {
        let _ = self.commands.send(Command::JobPause(id));
    }

    pub(crate) fn resume_job(&self, id: String) {
        let _ = self.commands.send(Command::JobResume(id));
    }

    pub(crate) fn save_job(&self, draft: JobSave) {
        let _ = self.commands.send(Command::JobSave(draft));
    }

    pub(crate) fn remove_job(&self, id: String) {
        let _ = self.commands.send(Command::JobRemove(id));
    }

    pub(crate) fn fs_list(&self, folder: String, path: String) {
        let _ = self.commands.send(Command::FsList { folder, path });
    }

    pub(crate) fn fs_read(&self, folder: String, path: String) {
        let _ = self.commands.send(Command::FsRead { folder, path });
    }

    pub(crate) fn fs_write(
        &self,
        folder: String,
        path: String,
        text: String,
        version: Option<String>,
    ) {
        let _ = self.commands.send(Command::FsWrite {
            folder,
            path,
            text,
            version,
        });
    }

    pub(crate) fn terminal_open(&self, folder: String, cols: u16, rows: u16) {
        let _ = self
            .commands
            .send(Command::TerminalOpen { folder, cols, rows });
    }

    pub(crate) fn terminal_write(&self, terminal_id: String, data: Vec<u8>) {
        let _ = self
            .commands
            .send(Command::TerminalWrite { terminal_id, data });
    }

    pub(crate) fn terminal_resize(&self, terminal_id: String, cols: u16, rows: u16) {
        let _ = self.commands.send(Command::TerminalResize {
            terminal_id,
            cols,
            rows,
        });
    }

    pub(crate) fn terminal_close(&self, terminal_id: String) {
        let _ = self.commands.send(Command::TerminalClose(terminal_id));
    }
}

pub(crate) fn connect_loop(slot: Arc<Slot>, notes: Sender<Note>, path: PathBuf) {
    let mut reported_missing = false;
    loop {
        let connected = lock(&slot.client).is_some();
        if !connected {
            match Client::connect(&path).and_then(|client| {
                let started = client.session_start()?;
                Ok((client, started))
            }) {
                Ok((client, started)) => {
                    let client = Arc::new(client);
                    let session = started.session_id;
                    let default_project = started.project;
                    *lock(&slot.session) = Some(session.clone());
                    *lock(&slot.client) = Some(Arc::clone(&client));
                    reported_missing = false;
                    let _ = notes.send(Note::Status("Connected.".into()));
                    load_initial_session(&client, &session, default_project, &notes);
                }
                Err(error) => {
                    let missing = matches!(error, mancer_protocol::ProtocolError::Io { .. });
                    let text = if missing {
                        "The daemon socket is missing. Start mancerd.".to_string()
                    } else {
                        error.to_string()
                    };
                    if !reported_missing || !missing {
                        let _ = notes.send(Note::Status(text));
                    }
                    reported_missing = missing;
                    thread::sleep(Duration::from_millis(500));
                }
            }
        } else {
            let client = lock(&slot.client).clone();
            let Some(client) = client else {
                continue;
            };
            match client.wait_event(Duration::from_millis(200)) {
                Ok(Some(notice)) => {
                    let _ = notes.send(Note::Notice(notice));
                }
                Ok(None) => {}
                Err(_) => {
                    *lock(&slot.client) = None;
                    *lock(&slot.session) = None;
                    reported_missing = true;
                    let _ = notes.send(Note::Status(
                        "The daemon socket is missing. Start mancerd.".into(),
                    ));
                }
            }
        }
    }
}

pub(crate) fn load_initial_session(
    client: &Client,
    session: &SessionId,
    default_project: String,
    notes: &Sender<Note>,
) {
    let mut review_folder = valid_host_folder(&default_project).then(|| default_project.clone());
    match client.threads(session) {
        Ok(threads) => {
            let (opened, models) = if let Some(first) = threads.first() {
                let open_target = OpenTarget::from(first.target.clone());
                let opened = client
                    .open_thread(session, &open_target, first.folder.as_deref())
                    .map(|opened| fill_opened_log(client, session, opened))
                    .map_err(|error| error.to_string());
                if let Ok(opened_thread) = &opened
                    && let Some(folder) = opened_thread
                        .folder
                        .as_deref()
                        .filter(|folder| valid_host_folder(folder))
                {
                    review_folder = Some(folder.to_string());
                }
                let models = match &opened {
                    Ok(opened_thread) => Some(
                        client
                            .models(session, &opened_thread.target)
                            .map_err(|error| error.to_string()),
                    ),
                    Err(_) => None,
                };
                (Some(opened), models)
            } else {
                (None, None)
            };
            let _ = notes.send(Note::Loaded(Loaded {
                default_project,
                threads,
                opened,
                models,
            }));
        }
        Err(error) => {
            let _ = notes.send(Note::Status(error.to_string()));
        }
    }
    match client.bots(session) {
        Ok(bots) => {
            let _ = notes.send(Note::Bots(bots));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.approvals(session) {
        Ok(approvals) => {
            let _ = notes.send(Note::Approvals(approvals));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.questions(session) {
        Ok(questions) => {
            let _ = notes.send(Note::Questions(questions));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.config_get(session) {
        Ok(section) => {
            let _ = notes.send(Note::Agents(section));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.services(session) {
        Ok(services) => {
            let _ = notes.send(Note::Services(services));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.setup_status(session) {
        Ok(status) => {
            let _ = notes.send(Note::SetupStatus {
                key_present: status.key_present,
            });
        }
        Err(error) => {
            let _ = notes.send(Note::SetupFailed(error.to_string()));
        }
    }
    match client.features_get(session) {
        Ok(flags) => {
            let _ = notes.send(Note::Features(flags));
        }
        Err(error) => {
            let _ = notes.send(Note::FeaturesFailed(error.to_string()));
        }
    }
    match client.permissions_get(session) {
        Ok(mode) => {
            let _ = notes.send(Note::AskMode(mode));
        }
        Err(error) => {
            let _ = notes.send(Note::AskModeFailed(error.to_string()));
        }
    }
    match client.jobs(session) {
        Ok(jobs) => {
            let _ = notes.send(Note::Jobs(jobs));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    if let Some(folder) = review_folder {
        match client.reviews(session, &folder) {
            Ok(rows) => {
                let _ = notes.send(Note::Reviews(rows));
            }
            Err(error) => {
                let _ = notes.send(Note::ReviewFailed {
                    id: String::new(),
                    message: error.to_string(),
                });
            }
        }
    }
}

pub(super) fn ordered_terminal(command: &Command) -> bool {
    matches!(
        command,
        Command::TerminalOpen { .. }
            | Command::TerminalWrite { .. }
            | Command::TerminalResize { .. }
            | Command::TerminalClose(_)
    )
}
