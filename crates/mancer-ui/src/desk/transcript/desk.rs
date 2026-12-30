use super::agent_label::row_signature;
use super::code_image::diff_line_color;
use super::tool::agent_tool_card;
use super::*;

impl Desk {
    /// Keep `MessageScrollerState` and per-reply `TextViewState` entities aligned with `self.lines`.
    pub(in super::super) fn sync_transcript_states(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Vec<TranscriptRow> {
        self.reply_views
            .retain(|idx, _| matches!(self.lines.get(*idx), Some(Entry::Reply(_))));

        let waiting = self.thinking();
        let thread_can_retry = !self.is_current_busy()
            && matches!(
                self.thread.target,
                Some(TurnSource::Chief { .. } | TurnSource::Bot { .. })
            );
        // Keep the wait row for the whole run. Hiding it between tool steps
        // changes the transcript length and jumps the scroller.
        let show_wait = waiting;
        let fallback_name = self
            .thread
            .target
            .as_ref()
            .map(target_short_label)
            .unwrap_or_else(|| "harn".to_string());

        let blocks = transcript_blocks(&self.lines);
        let mut rows = Vec::with_capacity(blocks.len() + 2);
        let mut sigs = Vec::with_capacity(blocks.len() + 2);

        for block in blocks {
            match block {
                Block::Line(index) => match self.lines.get(index) {
                    Some(Entry::User(text)) => {
                        let can_retry = thread_can_retry;
                        sigs.push(row_signature(&("user", index, text, can_retry)));
                        rows.push(TranscriptRow::User {
                            index,
                            text: text.clone(),
                            can_retry,
                        });
                    }
                    Some(Entry::Note(text)) => {
                        sigs.push(row_signature(&("note", index, text.as_ref())));
                        rows.push(TranscriptRow::Note {
                            index,
                            text: text.clone(),
                        });
                    }
                    Some(Entry::Memory(marker)) => {
                        let code = match marker {
                            MemoryMarker::Saved => 0u8,
                            MemoryMarker::Injected => 1u8,
                        };
                        sigs.push(row_signature(&("memory", index, code)));
                        rows.push(TranscriptRow::Memory {
                            index,
                            marker: *marker,
                        });
                    }
                    Some(Entry::Thinking(text)) => {
                        let active = waiting && index + 1 == self.lines.len();
                        let open = active || self.thinking_open.contains(&index);
                        sigs.push(row_signature(&("thinking", index, text, open)));
                        rows.push(TranscriptRow::Thinking {
                            index,
                            text: text.clone(),
                            open,
                        });
                    }
                    Some(Entry::Reply(source)) => {
                        let rendered = prepare_markdown_links(source);
                        let state = match self.reply_views.entry(index) {
                            std::collections::hash_map::Entry::Occupied(entry) => {
                                let entity = entry.get().clone();
                                entity.update(cx, |tv, cx| tv.set_text(&rendered, cx));
                                entity
                            }
                            std::collections::hash_map::Entry::Vacant(entry) => {
                                let entity = cx.new(|cx| TextViewState::markdown(&rendered, cx));
                                entry.insert(entity.clone());
                                entity
                            }
                        };
                        let show_actions = reply_shows_actions(&self.lines, index, waiting);
                        let can_retry = show_actions
                            && thread_can_retry
                            && retry_target(&self.lines, index).is_some();
                        sigs.push(row_signature(&(
                            "reply",
                            index,
                            source,
                            show_actions,
                            can_retry,
                        )));
                        rows.push(TranscriptRow::Reply {
                            index,
                            text: source.clone(),
                            state,
                            show_actions,
                            can_retry,
                        });
                    }
                    Some(Entry::Tool(_)) | None => {}
                },
                Block::Tools { start, items } => {
                    let agents = agent_rows(&items, &fallback_name);
                    if agents.len() > 1 {
                        let open_name = self
                            .agent_open
                            .as_ref()
                            .and_then(|(at, name)| (*at == start).then(|| name.clone()));
                        sigs.push(row_signature(&("agents", start, &items, &open_name)));
                        rows.push(TranscriptRow::Agents {
                            start,
                            agents,
                            open_name,
                        });
                    } else {
                        let shown = self.tools.label_at(start, items.len());
                        let open = self.tool_open == Some(start);
                        sigs.push(row_signature(&("tools", start, &items, shown, open)));
                        rows.push(TranscriptRow::Tools {
                            start,
                            items,
                            shown,
                            open,
                        });
                    }
                }
                Block::Card(index) => {
                    if let Some(Entry::Tool(card)) = self.lines.get(index) {
                        let open = self.open_tool.as_deref() == Some(card.id.as_str());
                        let active = waiting && card.output.is_empty();
                        sigs.push(row_signature(&(
                            "card",
                            index,
                            &card.id,
                            &card.title,
                            card.input.len(),
                            card.output.len(),
                            &card.changes,
                            open,
                            active,
                        )));
                        rows.push(TranscriptRow::Card {
                            card: card.clone(),
                            open,
                            active,
                        });
                    }
                }
                Block::SubAgent {
                    start,
                    agent_id,
                    name,
                    summary,
                    cards,
                } => {
                    let open = self
                        .agent_open
                        .as_ref()
                        .is_some_and(|(at, id)| *at == start && id == &agent_id);
                    let summary_card = summary.and_then(|idx| match self.lines.get(idx) {
                        Some(Entry::Tool(card)) => Some(card),
                        _ => None,
                    });
                    let mut nested = Vec::with_capacity(cards.len());
                    let mut card_active = false;
                    let mut card_parts = Vec::with_capacity(cards.len());
                    for index in cards {
                        let Some(Entry::Tool(card)) = self.lines.get(index) else {
                            continue;
                        };
                        let shown = agent_tool_card(card);
                        if waiting && shown.output.is_empty() {
                            card_active = true;
                        }
                        card_parts.push((
                            shown.id.clone(),
                            shown.title.clone(),
                            shown.input.len(),
                            shown.output.len(),
                            shown.changes.clone(),
                        ));
                        nested.push(shown);
                    }
                    let summary_output = summary_card
                        .map(|card| card.output.as_str())
                        .unwrap_or_default();
                    let active = waiting
                        && (card_active || summary_card.is_some_and(|card| card.output.is_empty()));
                    let finished = !active
                        && (!waiting || summary_card.is_some_and(|card| !card.output.is_empty()));
                    // Harn always writes output when a child ends, so an empty
                    // summary after the parent turn means the child never ended.
                    let summary_output =
                        if finished && summary_card.is_some() && summary_output.is_empty() {
                            "Interrupted"
                        } else {
                            summary_output
                        };
                    let status = sub_agent_status_label(active, finished, summary_output, &nested);
                    let open_card = self
                        .open_tool
                        .clone()
                        .filter(|id| nested.iter().any(|card| &card.id == id));
                    sigs.push(row_signature(&(
                        "subagent",
                        start,
                        &agent_id,
                        &name,
                        &status,
                        open,
                        active,
                        finished,
                        &open_card,
                        &card_parts,
                    )));
                    rows.push(TranscriptRow::SubAgent {
                        start,
                        agent_id,
                        name,
                        status,
                        cards: nested,
                        open,
                        open_card,
                        active,
                        finished,
                    });
                }
            }
        }

        if !self.start_error.is_empty() {
            sigs.push(row_signature(&("error", &self.start_error)));
            rows.push(TranscriptRow::Error(self.start_error.clone()));
        }
        if show_wait {
            sigs.push(row_signature(&"waiting"));
            rows.push(TranscriptRow::Waiting);
        }

        let target_changed = self.thread.target != self.scroller_target;
        let old_len = self.scroller_sigs.len();
        let new_len = sigs.len();

        if target_changed || old_len == 0 || new_len == 0 {
            if target_changed || old_len != new_len || self.scroller_sigs != sigs {
                self.scroller.update(cx, |s, cx| s.reset(new_len, cx));
            }
        } else {
            let common_len = old_len.min(new_len);
            let mut changed_ranges: Vec<std::ops::Range<usize>> = Vec::new();
            let mut run_start: Option<usize> = None;
            for idx in 0..common_len {
                if self.scroller_sigs[idx] != sigs[idx] {
                    if run_start.is_none() {
                        run_start = Some(idx);
                    }
                } else if let Some(start) = run_start.take() {
                    changed_ranges.push(start..idx);
                }
            }
            if let Some(start) = run_start {
                changed_ranges.push(start..common_len);
            }

            if new_len != old_len || !changed_ranges.is_empty() {
                self.scroller.update(cx, |s, cx| {
                    if new_len > old_len {
                        s.append(new_len - old_len, cx);
                    } else if new_len < old_len {
                        s.splice(new_len..old_len, 0, cx);
                    }
                    for range in changed_ranges {
                        s.remeasure_items(range, cx);
                    }
                });
            }
        }

        self.scroller_target = self.thread.target.clone();
        self.scroller_sigs = sigs;
        rows
    }
}

pub(super) fn file_change_block(
    card_id: &str,
    index: usize,
    change: &FileChange,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let path = change.path.clone();
    let desk_handle = desk.clone();
    let mut block = v_flex()
        .id(SharedString::from(format!("tool-diff-{card_id}-{index}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .max_h(px(220.))
        .overflow_scroll()
        .px_2()
        .py_1()
        .rounded(cx.theme().radius)
        .bg(cx.theme().secondary)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            desk_handle.update(cx, |desk, cx| {
                desk.open_changed_file(&path, cx);
            });
        })
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(change.path.clone()),
        );
    let mono = crate::prefs::current().mono_font_family;
    if !mono.is_empty() {
        block = block.font_family(SharedString::from(mono));
    }
    for (line_index, line) in change.diff.lines().enumerate() {
        let shown = if line.is_empty() { " " } else { line };
        block = block.child(
            div()
                .id(SharedString::from(format!(
                    "tool-diff-line-{card_id}-{index}-{line_index}"
                )))
                .w_full()
                .min_w_0()
                .whitespace_nowrap()
                .text_xs()
                .text_color(diff_line_color(line, cx))
                .child(shown.to_string()),
        );
    }
    block.into_any_element()
}

pub(in super::super) fn describe(request: &PermissionRequest) -> String {
    let full = if let Some(command) = &request.command {
        format!("execute {command}")
    } else if request.title.is_empty() {
        request.kind.as_str().to_string()
    } else {
        request.title.clone()
    };
    clip_visible(&full, 200)
}

pub(super) fn clip_visible(text: &str, max: usize) -> String {
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index + 1 == max && text.chars().nth(max).is_some() {
            out.push('…');
            break;
        }
        if index >= max {
            break;
        }
        out.push(ch);
    }
    out
}
