//! Socket link. The window sends commands and reads notes.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use mancer_protocol::{
    AgentConfig, AgentSection, Client, Decision, FsEntry, FsFile, FsWritten, JobList, JobSave,
    ModelList, OpenedThread, ReviewRow, ServerNotice, ServiceStatus, SessionId, ThreadRow,
};

pub(crate) struct Loaded {
    pub(super) threads: Vec<ThreadRow>,
    pub(super) opened: Option<Result<OpenedThread, String>>,
    pub(super) models: Option<Result<ModelList, String>>,
}

pub(crate) enum Note {
    Status(String),
    Notice(ServerNotice),
    Decided(Decision),
    PromptDone,
    PromptFailed(String),
    DecideFailed(String),
    Loaded(Loaded),
    Threads(Vec<ThreadRow>),
    Opened {
        opened: OpenedThread,
        ticket: u64,
    },
    OpenFailed {
        ticket: u64,
        message: String,
    },
    Models(ModelList),
    Thinking(String),
    Paths {
        query: String,
        paths: Vec<String>,
    },
    CallFailed(String),
    Deleted {
        agent: String,
        id: String,
        opened: Option<OpenedThread>,
    },
    Agents(AgentSection),
    Services(Vec<ServiceStatus>),
    ServiceLogs {
        id: String,
        text: String,
    },
    Reviews(Vec<ReviewRow>),
    Jobs(JobList),
    JobSaved(JobList),
    ReviewDiff {
        id: String,
        text: String,
    },
    ReviewFailed {
        id: String,
        message: String,
    },
    FsListed {
        root: String,
        path: String,
        entries: Vec<FsEntry>,
    },
    FsRead(FsFile),
    FsWritten(FsWritten),
    FsFailed {
        path: String,
        message: String,
    },
    TerminalOpened {
        terminal_id: String,
        cwd: String,
    },
    TerminalFailed(String),
}

#[derive(Clone)]
pub(crate) struct Link {
    pub(super) commands: Sender<Command>,
}

#[cfg(test)]
impl Link {
    pub(crate) fn pair() -> (Self, std::sync::mpsc::Receiver<Command>) {
        let (commands, rx) = std::sync::mpsc::channel();
        (Self { commands }, rx)
    }
}

pub(crate) enum Command {
    Prompt(String),
    Decide(mancer_protocol::RequestId, Decision),
    Open {
        agent: Option<String>,
        id: Option<String>,
        folder: String,
        ticket: u64,
    },
    Refresh,
    Model(String),
    Thinking(String),
    Models,
    Paths(String),
    Delete {
        agent: String,
        id: String,
    },
    ConfigGet,
    ConfigSet(Vec<AgentConfig>),
    Services,
    ServiceLogs(String),
    ServiceStop(String),
    ServiceRestart(String),
    ReviewDiff(String),
    ReviewAccept(String),
    ReviewToss(String),
    Reviews,
    Jobs,
    JobRun(String),
    JobPause(String),
    JobResume(String),
    JobSave(JobSave),
    JobRemove(String),
    FsList(String),
    FsRead(String),
    FsWrite {
        path: String,
        text: String,
        version: Option<String>,
    },
    TerminalOpen {
        cols: u16,
        rows: u16,
    },
    TerminalWrite {
        terminal_id: String,
        data: Vec<u8>,
    },
    TerminalResize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
    TerminalClose(String),
}

pub(crate) struct Slot {
    pub(super) client: Mutex<Option<Arc<Client>>>,
    pub(super) session: Mutex<Option<SessionId>>,
}

impl Link {
    pub(crate) fn start(path: PathBuf, notes: Sender<Note>) -> Self {
        let (commands_tx, commands_rx) = mpsc::channel();
        let slot = Arc::new(Slot {
            client: Mutex::new(None),
            session: Mutex::new(None),
        });
        let connect_slot = Arc::clone(&slot);
        let connect_notes = notes.clone();
        thread::spawn(move || connect_loop(connect_slot, connect_notes, path));
        thread::spawn(move || command_loop(slot, commands_rx, notes));
        Self {
            commands: commands_tx,
        }
    }

    pub(crate) fn prompt(&self, text: String) {
        let _ = self.commands.send(Command::Prompt(text));
    }

    pub(crate) fn decide(&self, id: mancer_protocol::RequestId, decision: Decision) {
        let _ = self.commands.send(Command::Decide(id, decision));
    }

    pub(crate) fn open(
        &self,
        agent: Option<String>,
        id: Option<String>,
        folder: String,
        ticket: u64,
    ) {
        let _ = self.commands.send(Command::Open {
            agent,
            id,
            folder,
            ticket,
        });
    }

    pub(crate) fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    pub(crate) fn set_model(&self, model: String) {
        let _ = self.commands.send(Command::Model(model));
    }

    pub(crate) fn set_thinking(&self, level: String) {
        let _ = self.commands.send(Command::Thinking(level));
    }

    pub(crate) fn models(&self) {
        let _ = self.commands.send(Command::Models);
    }

    pub(crate) fn paths(&self, query: String) {
        let _ = self.commands.send(Command::Paths(query));
    }

    pub(crate) fn delete(&self, agent: String, id: String) {
        let _ = self.commands.send(Command::Delete { agent, id });
    }

    pub(crate) fn config_get(&self) {
        let _ = self.commands.send(Command::ConfigGet);
    }

    pub(crate) fn config_set(&self, agents: Vec<AgentConfig>) {
        let _ = self.commands.send(Command::ConfigSet(agents));
    }

    pub(crate) fn services(&self) {
        let _ = self.commands.send(Command::Services);
    }

    pub(crate) fn service_logs(&self, id: String) {
        let _ = self.commands.send(Command::ServiceLogs(id));
    }

    pub(crate) fn service_stop(&self, id: String) {
        let _ = self.commands.send(Command::ServiceStop(id));
    }

    pub(crate) fn service_restart(&self, id: String) {
        let _ = self.commands.send(Command::ServiceRestart(id));
    }

    pub(crate) fn review_diff(&self, id: String) {
        let _ = self.commands.send(Command::ReviewDiff(id));
    }

    pub(crate) fn review_accept(&self, id: String) {
        let _ = self.commands.send(Command::ReviewAccept(id));
    }

    pub(crate) fn review_toss(&self, id: String) {
        let _ = self.commands.send(Command::ReviewToss(id));
    }

    pub(crate) fn reviews(&self) {
        let _ = self.commands.send(Command::Reviews);
    }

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

    pub(crate) fn fs_list(&self, path: String) {
        let _ = self.commands.send(Command::FsList(path));
    }

    pub(crate) fn fs_read(&self, path: String) {
        let _ = self.commands.send(Command::FsRead(path));
    }

    pub(crate) fn fs_write(&self, path: String, text: String, version: Option<String>) {
        let _ = self.commands.send(Command::FsWrite {
            path,
            text,
            version,
        });
    }

    pub(crate) fn terminal_open(&self, cols: u16, rows: u16) {
        let _ = self.commands.send(Command::TerminalOpen { cols, rows });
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
                let session = client.session_start()?;
                Ok((client, session))
            }) {
                Ok((client, session)) => {
                    let client = Arc::new(client);
                    *lock(&slot.session) = Some(session.clone());
                    *lock(&slot.client) = Some(Arc::clone(&client));
                    reported_missing = false;
                    let _ = notes.send(Note::Status("Connected.".into()));
                    match client.threads(&session) {
                        Ok(threads) => {
                            let (opened, models) = if threads.is_empty() {
                                (None, None)
                            } else {
                                let first = threads.first();
                                let open_agent = first.and_then(|row| {
                                    if row.agent.is_empty() {
                                        None
                                    } else {
                                        Some(row.agent.clone())
                                    }
                                });
                                let open_id = first.map(|row| row.id.clone());
                                let opened = client
                                    .open_thread(
                                        &session,
                                        open_agent.as_deref(),
                                        open_id.as_deref(),
                                        None,
                                    )
                                    .map_err(|error| error.to_string());
                                let models = if opened.is_ok() {
                                    Some(client.models(&session).map_err(|error| error.to_string()))
                                } else {
                                    None
                                };
                                (Some(opened), models)
                            };
                            let _ = notes.send(Note::Loaded(Loaded {
                                threads,
                                opened,
                                models,
                            }));
                            match client.config_get(&session) {
                                Ok(section) => {
                                    let _ = notes.send(Note::Agents(section));
                                }
                                Err(error) => {
                                    let _ = notes.send(Note::CallFailed(error.to_string()));
                                }
                            }
                            match client.services(&session) {
                                Ok(services) => {
                                    let _ = notes.send(Note::Services(services));
                                }
                                Err(error) => {
                                    let _ = notes.send(Note::CallFailed(error.to_string()));
                                }
                            }
                            match client.jobs(&session) {
                                Ok(jobs) => {
                                    let _ = notes.send(Note::Jobs(jobs));
                                }
                                Err(error) => {
                                    let _ = notes.send(Note::CallFailed(error.to_string()));
                                }
                            }
                            match client.reviews(&session) {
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
                        Err(error) => {
                            let _ = notes.send(Note::Status(error.to_string()));
                        }
                    }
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

pub(crate) fn command_loop(slot: Arc<Slot>, commands: Receiver<Command>, notes: Sender<Note>) {
    while let Ok(command) = commands.recv() {
        if ordered_terminal(&command) {
            run_command(&slot, command, &notes);
            continue;
        }
        let slot = Arc::clone(&slot);
        let notes = notes.clone();
        thread::spawn(move || run_command(&slot, command, &notes));
    }
}

fn ordered_terminal(command: &Command) -> bool {
    matches!(
        command,
        Command::TerminalOpen { .. }
            | Command::TerminalWrite { .. }
            | Command::TerminalResize { .. }
            | Command::TerminalClose(_)
    )
}

pub(crate) fn run_command(slot: &Slot, command: Command, notes: &Sender<Note>) {
    let client = lock(&slot.client).clone();
    let session = lock(&slot.session).clone();
    let (Some(client), Some(session)) = (client, session) else {
        let note = match command {
            Command::Prompt(_) => Note::PromptFailed("The daemon has no session yet.".into()),
            Command::Decide(_, _) => Note::DecideFailed("The daemon has no session yet.".into()),
            _ => Note::CallFailed("The daemon has no session yet.".into()),
        };
        let _ = notes.send(note);
        return;
    };
    let note = match command {
        Command::Prompt(text) => match client.prompt(&session, &text) {
            Ok(()) => Note::PromptDone,
            Err(error) => Note::PromptFailed(error.to_string()),
        },
        Command::Decide(id, decision) => match client.decide(&session, &id, decision) {
            Ok(()) => Note::Decided(decision),
            Err(error) => Note::DecideFailed(error.to_string()),
        },
        Command::Open {
            agent,
            id,
            folder,
            ticket,
        } => match client.open_thread(&session, agent.as_deref(), id.as_deref(), Some(&folder)) {
            Ok(opened) => Note::Opened { opened, ticket },
            Err(error) => Note::OpenFailed {
                ticket,
                message: error.to_string(),
            },
        },
        Command::Refresh => match client.threads(&session) {
            Ok(rows) => Note::Threads(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Model(model) => match client.set_model(&session, &model) {
            Ok(list) => Note::Models(list),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Thinking(level) => match client.set_thinking(&session, &level) {
            Ok(()) => Note::Thinking(level),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Models => match client.models(&session) {
            Ok(list) => Note::Models(list),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Paths(query) => match client.paths(&session, &query) {
            Ok(paths) => Note::Paths { query, paths },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Delete { agent, id } => {
            match client.delete_thread(&session, Some(agent.as_str()), &id) {
                Ok(opened) => Note::Deleted { agent, id, opened },
                Err(error) => Note::CallFailed(error.to_string()),
            }
        }
        Command::ConfigGet => match client.config_get(&session) {
            Ok(section) => Note::Agents(section),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ConfigSet(agents) => match client.config_set(&session, &agents) {
            Ok(section) => Note::Agents(section),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Services => match client.services(&session) {
            Ok(rows) => Note::Services(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceLogs(id) => match client.service_logs(&session, &id) {
            Ok(text) => Note::ServiceLogs { id, text },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceStop(id) => match client.service_stop(&session, &id) {
            Ok(()) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceRestart(id) => match client.service_restart(&session, &id) {
            Ok(()) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ReviewDiff(id) => match client.review_diff(&session, &id) {
            Ok(text) => Note::ReviewDiff { id, text },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
        Command::ReviewAccept(id) => match client.review_accept(&session, &id) {
            Ok(()) => match client.reviews(&session) {
                Ok(rows) => Note::Reviews(rows),
                Err(error) => Note::ReviewFailed {
                    id,
                    message: error.to_string(),
                },
            },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
        Command::Jobs => match client.jobs(&session) {
            Ok(rows) => Note::Jobs(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobRun(id) => match client.job_run(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobPause(id) => match client.job_pause(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobResume(id) => match client.job_resume(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobSave(draft) => match client.job_save(&session, &draft) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::JobSaved(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobRemove(id) => match client.job_remove(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::JobSaved(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Reviews => match client.reviews(&session) {
            Ok(rows) => Note::Reviews(rows),
            Err(error) => Note::ReviewFailed {
                id: String::new(),
                message: error.to_string(),
            },
        },
        Command::FsList(path) => match client.fs_list(&session, &path) {
            Ok(list) => Note::FsListed {
                root: list.root,
                path: list.path,
                entries: list.entries,
            },
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::FsRead(path) => match client.fs_read(&session, &path) {
            Ok(file) => Note::FsRead(file),
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::FsWrite {
            path,
            text,
            version,
        } => match client.fs_write(&session, &path, &text, version.as_deref()) {
            Ok(written) => Note::FsWritten(written),
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::TerminalOpen { cols, rows } => match client.terminal_open(&session, cols, rows) {
            Ok(opened) => Note::TerminalOpened {
                terminal_id: opened.terminal_id,
                cwd: opened.cwd,
            },
            Err(error) => Note::TerminalFailed(error.to_string()),
        },
        Command::TerminalWrite { terminal_id, data } => {
            match client.terminal_write(&session, &terminal_id, &data) {
                Ok(()) => return,
                Err(error) => Note::TerminalFailed(error.to_string()),
            }
        }
        Command::TerminalResize {
            terminal_id,
            cols,
            rows,
        } => match client.terminal_resize(&session, &terminal_id, cols, rows) {
            Ok(()) => return,
            Err(error) => Note::TerminalFailed(error.to_string()),
        },
        Command::TerminalClose(terminal_id) => {
            match client.terminal_close(&session, &terminal_id) {
                Ok(()) => return,
                Err(error) => Note::TerminalFailed(error.to_string()),
            }
        }
        Command::ReviewToss(id) => match client.review_toss(&session, &id) {
            Ok(()) => match client.reviews(&session) {
                Ok(rows) => Note::Reviews(rows),
                Err(error) => Note::ReviewFailed {
                    id,
                    message: error.to_string(),
                },
            },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
    };
    let _ = notes.send(note);
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}
