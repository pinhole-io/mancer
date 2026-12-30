use super::tool::{apply_service, refresh_reviews};
use super::*;

impl Desk {
    pub(in super::super) fn notice(&mut self, notice: ServerNotice, cx: &mut Context<Self>) {
        match notice {
            ServerNotice::LuaConfig { issues } => {
                self.lua_issues = issues;
                cx.notify();
            }
            ServerNotice::TurnStarted { source, text } => {
                self.turn_outcomes.remove(&source);
                self.on_turn_started(source, &text);
            }
            ServerNotice::Assistant { source, text } => {
                self.turn_outcomes.remove(&source);
                self.on_assistant_chunk(source, &text);
            }
            ServerNotice::Thinking { source, text } => {
                self.turn_outcomes.remove(&source);
                self.on_thinking_chunk(source, &text);
            }
            ServerNotice::Tool {
                source,
                id,
                text,
                input,
                output,
                changes,
            } => {
                self.turn_outcomes.remove(&source);
                self.on_tool_chunk(source, id, text, input, output, changes);
            }
            ServerNotice::Memory { source, marker, .. } => self.on_memory_chunk(source, marker),
            ServerNotice::TurnEnded { source } => self.on_turn_ended(source, cx),
            ServerNotice::Error { source, message } => {
                if let Some(source) = source {
                    let message = SharedString::from(message);
                    if self.thread.target.as_ref() == Some(&source) {
                        self.push_note(message.clone());
                    } else if let Some(run) = self.runs.get_mut(&source) {
                        run.lines.push(Entry::Note(message.clone()));
                        trim_entry_vec(&mut run.lines, &mut run.tools);
                    } else {
                        self.push_note(message.clone());
                    }
                    self.notify_turn_failed(&source, message, cx);
                } else {
                    self.push_note(message);
                }
            }
            ServerNotice::PermissionRequested { request } => {
                self.deciding.remove(&request.id);
                let title = request
                    .source
                    .as_turn_source()
                    .as_ref()
                    .and_then(|source| self.thread_title_for(source));
                let notice = crate::notify::build_permission_notice(&request, title, &self.bots);
                self.approvals
                    .insert(ApprovalKey(request.id.clone()), request);
                self.emit_system_notice(notice, cx);
            }
            ServerNotice::ApprovalResolved {
                request_id,
                decision,
            } => self.resolve_approval(&request_id, decision),
            ServerNotice::QuestionRequested { request } => {
                self.answering.remove(&request.id);
                let title = request
                    .source
                    .as_turn_source()
                    .as_ref()
                    .and_then(|source| self.thread_title_for(source));
                let notice = crate::notify::build_question_notice(&request, title, &self.bots);
                self.questions
                    .insert(super::super::QuestionKey(request.id.clone()), request);
                self.emit_system_notice(notice, cx);
            }
            ServerNotice::QuestionResolved { request_id } => self.resolve_question(&request_id),
            ServerNotice::BotChanged { bot } => {
                upsert_bot(&mut self.bots, &mut self.takeovers, bot);
            }
            ServerNotice::TakeoverRequested {
                bot_id,
                thread_id,
                reason,
                view_url,
                ws_url,
            } => {
                let target = TurnSource::Bot {
                    bot_id: bot_id.clone(),
                    thread_id: if thread_id.is_empty() {
                        super::super::bots::MAIN_THREAD_ID.to_string()
                    } else {
                        thread_id.clone()
                    },
                };
                record_takeover_requested(
                    &mut self.bots,
                    &mut self.takeovers,
                    bot_id,
                    thread_id,
                    reason,
                    view_url,
                    ws_url,
                );
                let title = self.thread_title_for(&target);
                let notice = crate::notify::build_thread_notice(
                    crate::notify::NoticeKind::Takeover,
                    &target,
                    title,
                    &self.bots,
                );
                self.emit_system_notice(notice, cx);
            }
            ServerNotice::Job { .. } => self.link.jobs(),
            ServerNotice::Review { .. } => {
                if let Some(folder) = self.review_folder() {
                    refresh_reviews(&self.link, folder);
                }
            }
            ServerNotice::Service {
                id,
                name,
                state,
                on_crash,
            } => apply_service(&mut self.service, &self.link, id, name, state, on_crash),
            ServerNotice::TerminalOutput { terminal_id, data } => {
                let same = self.terminal.read(cx).session_id() == Some(terminal_id.as_str());
                if !same {
                    return;
                }
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
                    return;
                };
                self.terminal
                    .update(cx, |terminal, cx| terminal.push_bytes(&bytes, cx));
            }
            ServerNotice::TerminalExit { terminal_id, code } => {
                let same = self.terminal.read(cx).session_id() == Some(terminal_id.as_str());
                if same {
                    self.terminal
                        .update(cx, |terminal, cx| terminal.mark_exit(code, cx));
                }
            }
            ServerNotice::Commands { source, commands } => {
                self.store_commands(&source, commands);
                cx.notify();
            }
            ServerNotice::Usage {
                source,
                used,
                size,
                prompt,
                cached,
            } => {
                if size > 0 {
                    self.usages.insert(
                        source,
                        ContextUsage {
                            used,
                            size,
                            prompt,
                            cached,
                        },
                    );
                    cx.notify();
                }
            }
            ServerNotice::Plan {
                source,
                entries,
                title,
                body,
                replace_body,
                replace_steps,
            } => {
                let clear_all =
                    entries.is_empty() && body.is_empty() && !replace_body && !replace_steps;
                if clear_all {
                    self.plans.remove(&source);
                } else {
                    let mut saved = self.plans.remove(&source).unwrap_or_default();
                    if replace_steps || !entries.is_empty() {
                        saved.steps = entries;
                    }
                    if replace_body || !body.is_empty() {
                        saved.title = title;
                        saved.body = body;
                    }
                    if saved.steps.is_empty() && saved.body.is_empty() {
                        self.plans.remove(&source);
                    } else {
                        self.plans.insert(source.clone(), saved);
                    }
                }
                let show = self.thread.target.as_ref() == Some(&source)
                    && self
                        .plans
                        .get(&source)
                        .is_some_and(|plan| !plan.steps.is_empty() || !plan.body.is_empty());
                if show {
                    cx.emit(DeskEvent::OpenPlan);
                }
                cx.notify();
            }
        }
    }

    pub(super) fn store_commands(&mut self, target: &TurnSource, commands: Vec<SlashCommand>) {
        if commands.is_empty() {
            self.commands.entry(target.clone()).or_default();
            return;
        }
        self.commands.insert(target.clone(), commands);
    }

    pub(super) fn emit_system_notice(
        &self,
        notice: crate::notify::SystemNotice,
        cx: &mut Context<Self>,
    ) {
        if crate::notify::thread_is_focused(
            self.window_active,
            self.thread.target.as_ref(),
            notice.target.as_ref(),
        ) {
            return;
        }
        cx.emit(DeskEvent::SystemNotice(notice));
    }
}
