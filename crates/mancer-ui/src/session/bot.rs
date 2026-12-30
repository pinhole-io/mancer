use super::*;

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

    pub(crate) fn prompt(&self, target: TurnSource, text: String) {
        self.prompt_from(target, text, None);
    }

    pub(crate) fn prompt_from(&self, target: TurnSource, text: String, resume_user: Option<u32>) {
        let _ = self.commands.send(Command::Prompt {
            target,
            text,
            resume_user,
        });
    }

    pub(crate) fn cancel(&self, target: TurnSource) {
        let _ = self.commands.send(Command::Cancel { target });
    }

    pub(crate) fn decide(&self, id: RequestId, decision: Decision) {
        let _ = self.commands.send(Command::Decide(id, decision));
    }

    pub(crate) fn answer(&self, id: RequestId, answer: QuestionAnswer) {
        let _ = self.commands.send(Command::Answer(id, answer));
    }

    #[allow(dead_code)]
    pub(crate) fn approvals(&self) {
        let _ = self.commands.send(Command::Approvals);
    }

    #[allow(dead_code)]
    pub(crate) fn questions(&self) {
        let _ = self.commands.send(Command::Questions);
    }

    pub(crate) fn open(&self, target: OpenTarget, folder: Option<String>, ticket: u64) {
        self.open_plan(target, folder, None, ticket);
    }

    pub(crate) fn open_plan(
        &self,
        target: OpenTarget,
        folder: Option<String>,
        workspace: Option<WorkspacePlan>,
        ticket: u64,
    ) {
        let _ = self.commands.send(Command::Open {
            target,
            folder,
            workspace,
            ticket,
        });
    }

    pub(crate) fn worktree_get(&self) {
        let _ = self.commands.send(Command::WorktreeGet);
    }

    pub(crate) fn worktree_cleanup(&self) {
        let _ = self.commands.send(Command::WorktreeCleanup);
    }

    pub(crate) fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    pub(crate) fn set_model(&self, target: TurnSource, model: String) {
        let _ = self.commands.send(Command::Model { target, model });
    }

    pub(crate) fn build(&self, target: TurnSource, model: String, text: String) {
        let _ = self.commands.send(Command::Build {
            target,
            model,
            text,
        });
    }

    pub(crate) fn set_thinking(&self, target: TurnSource, level: String) {
        let _ = self.commands.send(Command::Thinking { target, level });
    }

    pub(crate) fn models(&self, target: TurnSource) {
        let _ = self.commands.send(Command::Models { target });
    }

    pub(crate) fn paths(&self, folder: String, query: String) {
        let _ = self.commands.send(Command::Paths { folder, query });
    }

    pub(crate) fn delete(&self, target: TurnSource) {
        let _ = self.commands.send(Command::Delete { target });
    }

    pub(crate) fn clear(&self, target: TurnSource) {
        let _ = self.commands.send(Command::Clear { target });
    }

    pub(crate) fn config_get(&self) {
        let _ = self.commands.send(Command::ConfigGet);
    }

    pub(crate) fn features(&self) {
        let _ = self.commands.send(Command::FeaturesGet);
    }

    pub(crate) fn features_set(&self, flags: FeatureFlags) {
        let _ = self.commands.send(Command::FeaturesSet(flags));
    }

    pub(crate) fn permissions(&self) {
        let _ = self.commands.send(Command::PermissionsGet);
    }

    pub(crate) fn permissions_set(&self, mode: AskMode) {
        let _ = self.commands.send(Command::PermissionsSet(mode));
    }

    pub(crate) fn rules(&self) {
        let _ = self.commands.send(Command::RulesList);
    }

    pub(crate) fn rules_put(&self, rule: PromptRule, previous_id: Option<String>) {
        let _ = self.commands.send(Command::RulesPut { rule, previous_id });
    }

    pub(crate) fn rules_delete(&self, id: String) {
        let _ = self.commands.send(Command::RulesDelete(id));
    }

    pub(crate) fn setup_save(&self, key: SetupKey) {
        let _ = self.commands.send(Command::SetupSave(key));
    }

    pub(crate) fn config_set(&self, agents: Vec<AgentConfig>) {
        let _ = self.commands.send(Command::ConfigSet(agents));
    }

    pub(crate) fn bots(&self) {
        let _ = self.commands.send(Command::BotList);
    }

    pub(crate) fn bot_save(&self, bot: BotConfig) {
        let _ = self.commands.send(Command::BotSave(bot));
    }

    pub(crate) fn bot_delete(&self, bot_id: BotId) {
        let _ = self.commands.send(Command::BotDelete(bot_id));
    }

    pub(crate) fn bot_wake(&self, bot_id: BotId, prompt: Option<String>) {
        let _ = self.commands.send(Command::BotWake { bot_id, prompt });
    }

    pub(crate) fn bot_pause(&self, bot_id: BotId) {
        let _ = self.commands.send(Command::BotPause(bot_id));
    }

    pub(crate) fn bot_live_view(&self, bot_id: BotId, interactive: bool) {
        let _ = self.commands.send(Command::BotLiveView {
            bot_id,
            interactive,
        });
    }

    pub(crate) fn bot_release_takeover(&self, bot_id: BotId) {
        let _ = self.commands.send(Command::BotReleaseTakeover(bot_id));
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

    pub(crate) fn service_set(&self, id: String, restart: ServiceRestart) {
        let _ = self.commands.send(Command::ServiceSet { id, restart });
    }

    pub(crate) fn review_diff(&self, folder: String, id: String) {
        let _ = self.commands.send(Command::ReviewDiff { folder, id });
    }

    pub(crate) fn review_accept(&self, folder: String, id: String) {
        let _ = self.commands.send(Command::ReviewAccept { folder, id });
    }

    pub(crate) fn review_toss(&self, folder: String, id: String) {
        let _ = self.commands.send(Command::ReviewToss { folder, id });
    }

    pub(crate) fn reviews(&self, folder: String) {
        let _ = self.commands.send(Command::Reviews { folder });
    }
}
