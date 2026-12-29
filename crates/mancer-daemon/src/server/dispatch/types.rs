use super::*;

pub(super) enum BotOp {
    List,
    Save(mancer_protocol::BotConfig),
    Delete(BotId),
    Wake {
        bot_id: BotId,
        prompt: Option<String>,
    },
    Pause(BotId),
    LiveView {
        bot_id: BotId,
        interactive: bool,
    },
    ReleaseTakeover(BotId),
}

pub(super) enum TerminalCall {
    Open {
        folder: String,
        cols: u16,
        rows: u16,
    },
    Write {
        terminal_id: String,
        data: Vec<u8>,
    },
    Resize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
    Close {
        terminal_id: String,
    },
}

pub(super) struct ThreadCall<'a> {
    pub(super) hub: &'a Arc<Hub>,
    pub(super) conn_id: ConnId,
    pub(super) id: u64,
    pub(super) session: &'a SessionId,
    pub(super) roster: &'a Arc<Mutex<crate::agents::Roster>>,
    pub(super) busy: bool,
}
