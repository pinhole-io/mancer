use super::*;

impl Desk {
    pub(in super::super) fn fill_drafts(
        &mut self,
        agents: &[AgentConfig],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut drafts = Vec::new();
        for agent in agents {
            let program = agent.argv.first().map(String::as_str).unwrap_or("");
            let args = agent
                .argv
                .iter()
                .skip(1)
                .map(String::as_str)
                .collect::<Vec<_>>();
            drafts.push(self.make_draft(
                &agent.name,
                program,
                args,
                &agent.state,
                &agent.error,
                window,
                cx,
            ));
        }
        self.drafts = drafts;
    }

    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn make_draft<'a>(
        &mut self,
        name: &str,
        program: &str,
        args: impl IntoIterator<Item = &'a str>,
        state: &str,
        error: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AgentDraft {
        let name_val = name.to_string();
        let program_val = program.to_string();
        let name_state = cx.new(|cx| InputState::new(window, cx).placeholder("name"));
        name_state.update(cx, |s, cx| s.set_value(name_val, window, cx));

        let program_state = cx.new(|cx| InputState::new(window, cx).placeholder("program"));
        program_state.update(cx, |s, cx| s.set_value(program_val, window, cx));

        let mut arg_states = Vec::new();
        for arg in args {
            let val = arg.to_string();
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("argument"));
            field.update(cx, |s, cx| s.set_value(val, window, cx));
            arg_states.push(field);
        }
        self.draft_seq = self.draft_seq.saturating_add(1);
        AgentDraft {
            name: name_state,
            program: program_state,
            args: arg_states,
            state: state.to_string(),
            error: error.to_string(),
        }
    }

    pub(in super::super) fn add_preset(
        &mut self,
        name: &str,
        program: &str,
        args: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_from_cli || self.drafts.len() >= MAX_AGENTS {
            return;
        }
        if self
            .drafts
            .iter()
            .any(|draft| draft.name.read(cx).value().trim() == name)
        {
            return;
        }
        let draft = self.make_draft(name, program, args.iter().copied(), "", "", window, cx);
        self.drafts.push(draft);
    }

    pub(in super::super) fn remove_draft(&mut self, index: usize) {
        if self.settings_from_cli {
            return;
        }
        if index < self.drafts.len() {
            self.drafts.remove(index);
        }
    }

    pub(in super::super) fn add_argument(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self
            .drafts
            .get(index)
            .is_some_and(|draft| draft.args.len() + 1 >= MAX_AGENT_ARGS);
        if full {
            self.settings_error = "too many arguments".to_string();
            return;
        }
        if self.drafts.get(index).is_none() {
            return;
        }
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("argument"));
        if let Some(draft) = self.drafts.get_mut(index) {
            draft.args.push(field);
        }
    }

    pub(in super::super) fn remove_argument(&mut self, index: usize, arg: usize) {
        let Some(draft) = self.drafts.get_mut(index) else {
            return;
        };
        if arg < draft.args.len() {
            draft.args.remove(arg);
        }
    }
}
