use super::*;

impl TerminalView {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let grid = GridSize { cols: 80, rows: 24 };
        Self {
            focus: cx.focus_handle(),
            term: Term::new(Config::default(), &grid, VoidListener),
            parser: Processor::new(),
            id: None,
            cwd: String::new(),
            error: String::new(),
            exited: None,
            opening: false,
            cols: 80,
            rows: 24,
            selection: None,
            selecting: false,
            origin: None,
            cell: size(px(8.), px(16.)),
        }
    }

    pub(crate) fn session_id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// Label for the panel header: the error, the exit code, the cwd, or `shell`.
    pub(crate) fn chrome_label(&self) -> SharedString {
        if !self.error.is_empty() {
            self.error.clone().into()
        } else if let Some(code) = self.exited {
            format!("exited {code}").into()
        } else if self.cwd.is_empty() {
            "shell".into()
        } else {
            self.cwd.clone().into()
        }
    }

    pub(crate) fn is_live(&self) -> bool {
        self.id.is_some() && self.exited.is_none()
    }

    pub(crate) fn open_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.id.is_some() || self.opening {
            return;
        }
        self.opening = true;
        self.exited = None;
        self.error.clear();
        cx.emit(TerminalEvent::Open {
            cols: self.cols,
            rows: self.rows,
        });
    }

    pub(crate) fn mark_open(&mut self, id: String, cwd: String, cx: &mut Context<Self>) {
        self.id = Some(id);
        self.cwd = cwd;
        self.error.clear();
        self.exited = None;
        self.opening = false;
        cx.notify();
    }

    pub(crate) fn mark_failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.opening = false;
        self.error = message;
        cx.notify();
    }

    pub(crate) fn push_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.parser.advance(&mut self.term, bytes);
        cx.notify();
    }

    pub(crate) fn mark_exit(&mut self, code: i32, cx: &mut Context<Self>) {
        self.exited = Some(code);
        self.id = None;
        self.opening = false;
        cx.notify();
    }

    pub(crate) fn close_session(&mut self, cx: &mut Context<Self>) {
        if self.id.is_some() {
            cx.emit(TerminalEvent::Close);
        }
        self.id = None;
        self.opening = false;
    }

    pub(crate) fn restart(&mut self, cx: &mut Context<Self>) {
        cx.emit(TerminalEvent::Restart {
            cols: self.cols,
            rows: self.rows,
        });
        self.id = None;
        self.exited = None;
        self.error.clear();
        self.opening = true;
    }

    pub(super) fn apply_grid(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if self.cols == cols && self.rows == rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.term.resize(GridSize {
            cols: usize::from(cols),
            rows: usize::from(rows),
        });
        if self.id.is_some() {
            cx.emit(TerminalEvent::Resize { cols, rows });
        }
    }
}
