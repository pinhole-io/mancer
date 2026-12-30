//! Overlays for the select lists and script dialogs a page opens.

use gpui::{Anchor, AnyElement, ScrollHandle, anchored, deferred, size};
use gpui_kit::base::POPUP_PRIORITY;
use gpui_kit::component::ThemeStyled as _;

use super::*;

const MENU_MAX_HEIGHT: f32 = 320.;
const MENU_MIN_WIDTH: f32 = 160.;
const MENU_MAX_WIDTH: f32 = 480.;

pub(super) struct OpenPrompt {
    kind: PageKind,
    prompt: PagePrompt,
    active: Option<usize>,
    scroll: ScrollHandle,
    input: Option<(Entity<InputState>, Subscription)>,
}

/// The next enabled row from `from`, moving by `step`.
fn step_row(items: &[MenuItem], from: Option<usize>, step: isize) -> Option<usize> {
    let mut rows = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.enabled)
        .map(|(index, _)| index);
    let next = if step > 0 {
        rows.find(|index| from.is_none_or(|at| *index > at))
    } else {
        rows.rfind(|index| from.is_none_or(|at| *index < at))
    };
    next.or(from)
}

fn first_row(menu: &OptionMenu) -> Option<usize> {
    menu.items
        .iter()
        .position(|item| item.selected && item.enabled)
        .or_else(|| step_row(&menu.items, None, 1))
}

impl BrowserPanel {
    pub(super) fn apply_prompt_change(
        &mut self,
        kind: PageKind,
        change: Option<PagePrompt>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = change else {
            if self.forget_prompt(kind) {
                self.focus_for(kind).focus(window, cx);
                cx.notify();
            }
            return;
        };
        if let Some(open) = self.prompt.take()
            && open.kind != kind
        {
            self.answer_host(open.kind, PromptAnswer::Dismiss);
        }
        let scroll = ScrollHandle::new();
        let mut active = None;
        let mut input = None;
        match &prompt {
            PagePrompt::Menu(menu) => {
                active = first_row(menu);
                if let Some(index) = active {
                    scroll.scroll_to_item(index);
                }
                self.prompt_focus.focus(window, cx);
            }
            PagePrompt::Dialog(ScriptDialog {
                kind: DialogKind::Prompt { default_text },
                ..
            }) => {
                let text = default_text.clone();
                let field = cx.new(|cx| InputState::new(window, cx).default_value(text));
                let subscription =
                    cx.subscribe_in(&field, window, |this, field, event, window, cx| {
                        if let InputEvent::PressEnter { .. } = event {
                            let text = field.read(cx).value().to_string();
                            this.answer_prompt(PromptAnswer::Text(text), window, cx);
                        }
                    });
                field.read(cx).focus_handle(cx).focus(window, cx);
                input = Some((field, subscription));
            }
            PagePrompt::Dialog(_) => self.prompt_focus.focus(window, cx),
        }
        self.prompt = Some(OpenPrompt {
            kind,
            prompt,
            active,
            scroll,
            input,
        });
        cx.notify();
    }

    /// Drop the overlay of `kind` without answering its page.
    pub(super) fn forget_prompt(&mut self, kind: PageKind) -> bool {
        if self.prompt.as_ref().is_some_and(|open| open.kind == kind) {
            self.prompt = None;
            return true;
        }
        false
    }

    fn answer_host(&self, kind: PageKind, answer: PromptAnswer) {
        if let Some(host) = self.handles.slot_for(kind).borrow().host.as_ref() {
            host.answer_prompt(answer);
            // The overlay is already gone, so the close needs no second turn.
            let _ = host.take_prompt_change();
        }
    }

    fn answer_prompt(&mut self, answer: PromptAnswer, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.prompt.take() else {
            return;
        };
        self.answer_host(open.kind, answer);
        self.focus_for(open.kind).focus(window, cx);
        cx.notify();
    }

    fn accept_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.prompt.as_ref() else {
            return;
        };
        let answer = match (&open.prompt, &open.input) {
            (PagePrompt::Menu(_), _) => open
                .active
                .map_or(PromptAnswer::Dismiss, PromptAnswer::Pick),
            (PagePrompt::Dialog(_), Some((field, _))) => {
                PromptAnswer::Text(field.read(cx).value().to_string())
            }
            (PagePrompt::Dialog(_), None) => PromptAnswer::Accept,
        };
        self.answer_prompt(answer, window, cx);
    }

    fn prompt_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.prompt.as_mut() else {
            return;
        };
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            cx.stop_propagation();
            self.answer_prompt(PromptAnswer::Dismiss, window, cx);
            return;
        }
        if open.input.is_some() {
            return;
        }
        cx.stop_propagation();
        match (key, &open.prompt) {
            ("enter", _) => self.accept_prompt(window, cx),
            ("up" | "down", PagePrompt::Menu(menu)) => {
                let step = if key == "up" { -1 } else { 1 };
                open.active = step_row(&menu.items, open.active, step);
                if let Some(index) = open.active {
                    open.scroll.scroll_to_item(index);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn render_prompt(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.prompt.as_ref()?;
        let origin = self.handles.slot_for(open.kind).try_borrow().ok()?.origin;
        let viewport = window.viewport_size();
        let backdrop = div()
            .id("browser-prompt")
            .track_focus(&self.prompt_focus)
            .w(viewport.width)
            .h(viewport.height)
            .occlude()
            .cursor_default()
            .capture_key_down(cx.listener(Self::prompt_key));
        let layer = match &open.prompt {
            PagePrompt::Menu(menu) => {
                let control = Bounds::new(
                    origin + point(px(menu.x as f32), px(menu.y as f32)),
                    size(px(menu.width as f32), px(menu.height as f32)),
                );
                backdrop
                    .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                        this.answer_prompt(PromptAnswer::Dismiss, window, cx);
                    }))
                    .child(
                        anchored()
                            .anchor(Anchor::TopLeft)
                            .attach(control, Anchor::BottomLeft)
                            .offset(point(px(0.), px(2.)))
                            .snap_to_window_with_margin(px(8.))
                            .child(self.render_menu(open, menu, cx)),
                    )
            }
            PagePrompt::Dialog(dialog) => backdrop
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.4))
                .child(self.render_dialog(open, dialog, cx)),
        };
        Some(
            deferred(anchored().position(point(px(0.), px(0.))).child(layer))
                .with_priority(POPUP_PRIORITY)
                .into_any_element(),
        )
    }

    fn render_menu(
        &self,
        open: &OpenPrompt,
        menu: &OptionMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = menu.items.iter().enumerate().map(|(index, item)| {
            let row = div()
                .id(("browser-option", index))
                .w_full()
                .px_2()
                .py_1()
                .when(item.nested, |row| row.pl_4())
                .rounded(cx.theme().radius)
                .text_sm()
                .truncate()
                .child(item.label.clone());
            if !item.enabled {
                return row
                    .text_color(cx.theme().muted_foreground)
                    .when(item.group, |row| row.text_xs());
            }
            row.cursor_pointer()
                .text_color(cx.theme().foreground)
                .when(open.active == Some(index), |row| {
                    row.bg(cx.theme().list_active)
                })
                .hover(|row| row.bg(cx.theme().list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.answer_prompt(PromptAnswer::Pick(index), window, cx);
                }))
        });
        div()
            .id("browser-options")
            .occlude()
            .min_w(px((menu.width as f32).clamp(MENU_MIN_WIDTH, MENU_MAX_WIDTH)))
            .max_w(px(MENU_MAX_WIDTH))
            .max_h(px(MENU_MAX_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&open.scroll)
            .p_1()
            .popover_style(cx)
            .shadow_md()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .children(rows)
    }

    fn render_dialog(
        &self,
        open: &OpenPrompt,
        dialog: &ScriptDialog,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (title, accept) = match dialog.kind {
            DialogKind::Leave => ("Leave this page?", "Leave"),
            _ => ("This page says", "OK"),
        };
        let message = match dialog.kind {
            DialogKind::Leave if dialog.message.trim().is_empty() => {
                "Changes you made may not be saved.".to_string()
            }
            _ => dialog.message.clone(),
        };
        let cancellable = dialog.kind != DialogKind::Alert;
        div()
            .id("browser-dialog")
            .w(px(400.))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(title),
            )
            .child(
                div()
                    .id("browser-dialog-message")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(message),
            )
            .children(open.input.as_ref().map(|(field, _)| {
                crate::clipboard::primary_input(field.clone(), Input::new(field).small().w_full())
            }))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .justify_end()
                    .when(cancellable, |bar| {
                        bar.child(
                            button("browser-dialog-cancel")
                                .label("Cancel")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_prompt(PromptAnswer::Dismiss, window, cx);
                                })),
                        )
                    })
                    .child(
                        button("browser-dialog-accept")
                            .label(accept)
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.accept_prompt(window, cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(enabled: bool, selected: bool) -> MenuItem {
        MenuItem {
            label: String::new(),
            enabled,
            selected,
            group: false,
            nested: false,
        }
    }

    #[test]
    fn step_row_skips_disabled_rows_and_stops_at_the_ends() {
        let items = [
            item(false, false),
            item(true, false),
            item(false, false),
            item(true, false),
        ];
        assert_eq!(step_row(&items, None, 1), Some(1));
        assert_eq!(step_row(&items, None, -1), Some(3));
        assert_eq!(step_row(&items, Some(1), 1), Some(3));
        assert_eq!(step_row(&items, Some(3), 1), Some(3));
        assert_eq!(step_row(&items, Some(3), -1), Some(1));
        assert_eq!(step_row(&[], None, 1), None);
    }

    #[test]
    fn first_row_prefers_the_selected_item() {
        let mut menu = OptionMenu {
            items: vec![item(true, false), item(true, true)],
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        assert_eq!(first_row(&menu), Some(1));
        menu.items[1].selected = false;
        assert_eq!(first_row(&menu), Some(0));
    }
}
