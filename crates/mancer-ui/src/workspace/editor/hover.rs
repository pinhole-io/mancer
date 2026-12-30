//! The documentation card shown while the pointer rests on a symbol.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Anchor, AnyElement, App, Bounds, Context, DispatchPhase, ImageSource, InteractiveElement as _,
    IntoElement as _, MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, ScrollEvent,
    SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _, Window, anchored,
    canvas, deferred, div, point, px, relative, rems,
};
use gpui_kit::base::POPUP_PRIORITY;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{ActiveTheme as _, ThemeStyled as _, v_flex};

use super::CodeEditor;
use super::lsp::{HoverDoc, ShowHover};
use crate::session::safe_browser_url;

const MAX_SECTIONS: usize = 8;
const MAX_WIDTH: Pixels = px(520.);
const MAX_HEIGHT: Pixels = px(320.);
const MARGIN: Pixels = px(8.);
const GAP: Pixels = px(4.);

pub(super) struct HoverCard {
    pub(super) path: String,
    range: Range<usize>,
    sections: Vec<SharedString>,
}

impl CodeEditor {
    pub(super) fn hover_sink(&self, path: &str, cx: &Context<Self>) -> ShowHover {
        let editor = cx.weak_entity();
        let path = path.to_owned();
        Rc::new(move |doc, cx| {
            let _ = editor.update(cx, |editor, cx| editor.show_hover(&path, doc, cx));
        })
    }

    fn show_hover(&mut self, path: &str, doc: Option<HoverDoc>, cx: &mut Context<Self>) {
        let Some(doc) = doc else {
            if self
                .linting
                .hover
                .take_if(|card| card.path == path)
                .is_some()
            {
                cx.notify();
            }
            return;
        };
        let sections = sections(&doc.markdown);
        if sections.is_empty() {
            return;
        }
        if self.linting.hover.as_ref().is_some_and(|card| {
            card.path == path && card.range == doc.range && card.sections == sections
        }) {
            return;
        }
        self.linting.hover = Some(HoverCard {
            path: path.to_owned(),
            range: doc.range,
            sections,
        });
        cx.notify();
    }

    pub(super) fn hide_hover(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = self.linting.hover.take() {
            if let Some(state) = self.state_of(&card.path) {
                state.update(cx, |state, cx| state.clear_hover_state(cx));
            }
            cx.notify();
        }
    }

    pub(super) fn hover_card(
        &mut self,
        path: &str,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let range = self
            .linting
            .hover
            .as_ref()
            .filter(|card| card.path == path)?
            .range
            .clone();
        let state = self.state_of(path)?;
        let symbol = {
            let state = state.read(cx);
            let crowded = state.diagnostic_popover().is_some()
                || state.completion_menu_state().open
                || state.code_action_menu_state().open;
            (!crowded).then(|| state.range_to_bounds(&range)).flatten()
        };
        let Some(symbol) = symbol else {
            self.linting.hover = None;
            return None;
        };
        let card = self.linting.hover.as_ref()?;
        let viewport = window.viewport_size();
        let max_width = MAX_WIDTH.min(viewport.width - MARGIN * 2.).max(px(160.));
        let max_height = MAX_HEIGHT.min(viewport.height - MARGIN * 2.).max(px(80.));

        let editor = cx.weak_entity();
        let dismiss = canvas(
            |_, _, _| {},
            move |card: Bounds<Pixels>, _, window, _| {
                let area = card.union(&symbol).dilate(GAP);
                let hide = move |cx: &mut App| {
                    let _ = editor.update(cx, |editor, cx| editor.hide_hover(cx));
                };
                let on_move = hide.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if card.contains(&event.position) {
                        // A pending request for another symbol must not replace this card.
                        state.update(cx, |state, cx| state.clear_hover_state(cx));
                    } else if !area.contains(&event.position) || event.modifiers.alt {
                        on_move(cx);
                    }
                });
                let on_down = hide.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && !card.contains(&event.position) {
                        on_down(cx);
                    }
                });
                window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && !card.contains(&event.position) {
                        hide(cx);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let style = card_style(cx);
        let border = cx.theme().border;
        let mut body = v_flex()
            .id("code-hover-body")
            .max_h(max_height)
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .gap_2();
        for (index, section) in card.sections.iter().enumerate() {
            if index > 0 {
                body = body.child(div().h(px(1.)).flex_none().bg(border));
            }
            body = body.child(section_view(index, section.clone(), style.clone()));
        }
        let surface = div()
            .id("code-hover")
            .debug_selector(|| "code-hover".to_owned())
            .relative()
            .flex_none()
            .occlude()
            .min_w(px(160.))
            .max_w(max_width)
            .popover_style(cx)
            .shadow_md()
            .text_xs()
            .child(dismiss)
            .child(body);
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::BottomLeft)
                    .attach(symbol, Anchor::TopLeft)
                    .offset(point(px(0.), -GAP))
                    .snap_to_window_with_margin(MARGIN)
                    .child(surface),
            )
            .with_priority(POPUP_PRIORITY)
            .into_any_element(),
        )
    }
}

fn card_style(cx: &App) -> TextViewStyle {
    TextViewStyle::default()
        .paragraph_gap(rems(0.5))
        .heading_font_size(|_, _| px(12.))
        .code_block(
            StyleRefinement::default()
                .bg(cx.theme().transparent)
                .border_0()
                .p_0()
                .text_xs()
                .line_height(relative(1.5)),
        )
}

fn section_view(index: usize, section: SharedString, style: TextViewStyle) -> TextView {
    TextView::markdown(("code-hover-section", index), section)
        .flex_none()
        .style(style)
        .selectable(true)
        // Replaces the language label, which would overlap the code.
        .code_block_actions(|_, _, _| div())
        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
        .link(|link, _| {
            safe_browser_url(link.url.as_ref()).map(|url| {
                let mut next = link.clone();
                next.url = url.into();
                next
            })
        })
}

/// Split Markdown at horizontal rules outside code blocks.
fn sections(markdown: &str) -> Vec<SharedString> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut fence: Option<(char, usize)> = None;
    for line in markdown.lines() {
        let trimmed = line.trim();
        let marker = fence_marker(trimmed);
        match (fence, marker) {
            (Some((open, len)), Some((close, close_len)))
                if open == close && close_len >= len && trimmed.len() == close_len =>
            {
                fence = None;
            }
            (None, Some(opened)) => fence = Some(opened),
            (None, None) if is_rule(trimmed) && parts.len() + 1 < MAX_SECTIONS => {
                push_section(&mut parts, &mut current);
                continue;
            }
            _ => {}
        }
        current.push_str(line);
        current.push('\n');
    }
    push_section(&mut parts, &mut current);
    parts
}

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let first = line.chars().next().filter(|ch| matches!(ch, '`' | '~'))?;
    let len = line.chars().take_while(|ch| *ch == first).count();
    (len >= 3).then_some((first, len))
}

fn is_rule(line: &str) -> bool {
    line.len() >= 3
        && ['-', '*', '_']
            .into_iter()
            .any(|mark| line.chars().all(|ch| ch == mark))
}

fn push_section(parts: &mut Vec<SharedString>, current: &mut String) {
    let text = current.trim_matches('\n').trim_end();
    if !text.trim().is_empty() {
        parts.push(text.to_owned().into());
    }
    current.clear();
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::super::lint::tests::{editor, open};
    use super::*;

    #[test]
    fn rules_outside_code_split_the_documentation() {
        let parts = sections("```python\ndef run():\n---\n```\n\n---\n\nRun it.\n");
        assert_eq!(parts.len(), 2);
        assert!(parts.first().unwrap().contains("---"));
        assert_eq!(parts.last().map(SharedString::as_ref), Some("Run it."));
    }

    #[gpui_kit::test]
    fn the_card_fits_its_text_and_closes_when_the_pointer_leaves(cx: &mut TestAppContext) {
        let (editor, cx) = editor(cx);
        cx.simulate_resize(gpui::size(px(1000.), px(700.)));
        open(&editor, "a.rs", "/tmp", cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|_, cx| {
            editor.update(cx, |editor, cx| {
                let doc = HoverDoc {
                    range: 3..7,
                    markdown: "```rust\nfn main()\n```\n---\nRun it.".to_owned(),
                };
                editor.show_hover("a.rs", Some(doc), cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = cx.debug_bounds("code-hover").unwrap();
        assert!(bounds.size.width >= px(160.) && bounds.size.width < MAX_WIDTH);
        assert!(bounds.size.height > px(40.) && bounds.size.height < MAX_HEIGHT);

        cx.simulate_mouse_move(bounds.center(), None, gpui::Modifiers::default());
        cx.update(|_, cx| assert!(editor.read(cx).linting.hover.is_some()));
        cx.simulate_mouse_move(point(px(900.), px(650.)), None, gpui::Modifiers::default());
        cx.update(|_, cx| assert!(editor.read(cx).linting.hover.is_none()));
    }
}
