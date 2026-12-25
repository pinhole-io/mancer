//! Center Browser tab. The page is a Wayland subsurface of the desk window.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, Context, CursorStyle, DispatchEventResult, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, MouseButton, NavigationDirection, ParentElement, Pixels, PlatformInput,
    Point, Render, ScrollDelta, SharedString, StatefulInteractiveElement as _, Styled,
    Subscription, Task, Window, WindowComposition, WindowCompositionSurface, canvas, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dock::{BasePanel, Panel, PanelControl, PanelEvent};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, h_flex,
};
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};

use super::Desk;
use super::page_host::{
    NavSnapshot, PageCursor, PageHost, PollArm, WakeSignal, history_file_path, inspector_base_url,
    refresh_rate_mhz, resolve_inspector_target_url, unicode_to_keysym,
};
use crate::control::{button, icon_button};
use crate::session::safe_browser_url;

const MAX_HISTORY: usize = 50;

/// A typed host becomes `https://`. A scheme that is already present must be http or https.
fn browser_address(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if looks_like_scheme(trimmed) {
        safe_browser_url(trimmed)
    } else {
        safe_browser_url(&format!("https://{trimmed}"))
    }
}

/// `http://...` and `file://...` are schemes. `localhost:3000` is a host and a port.
fn looks_like_scheme(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once(':') else {
        return false;
    };
    if scheme.is_empty() || !scheme.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return false;
    }
    rest.starts_with("//") || !rest.starts_with(|ch: char| ch.is_ascii_digit())
}

struct PageSlot {
    host: Option<PageHost>,
    pending_url: Option<String>,
    failed: bool,
    origin: Point<Pixels>,
}

impl PageSlot {
    fn new() -> Self {
        Self {
            host: None,
            pending_url: None,
            failed: false,
            origin: point(px(0.), px(0.)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct HistoryEntry {
    url: String,
    title: String,
}

#[derive(Clone)]
struct PageHandles {
    slot: Rc<RefCell<PageSlot>>,
    notice: Rc<RefCell<Option<String>>>,
    devtools_slot: Rc<RefCell<PageSlot>>,
    devtools_notice: Rc<RefCell<Option<String>>>,
    armed: Rc<Cell<bool>>,
    driver: Rc<RefCell<Option<Task<()>>>>,
    panel: Rc<RefCell<Option<Entity<BrowserPanel>>>>,
    blur_page: Rc<Cell<bool>>,
    blur_devtools: Rc<Cell<bool>>,
}

pub(super) struct BrowserPanel {
    focus_handle: FocusHandle,
    page_focus: FocusHandle,
    devtools_focus: FocusHandle,
    address: Entity<InputState>,
    surface: Option<WindowCompositionSurface>,
    devtools_surface: Option<WindowCompositionSurface>,
    composition_error: Option<String>,
    rejected: Option<String>,
    can_go_back: bool,
    can_go_forward: bool,
    current_url: String,
    history_open: bool,
    history: Vec<HistoryEntry>,
    devtools_open: bool,
    devtools_task: Option<Task<()>>,
    handles: PageHandles,
    _subscription: Subscription,
    _display_subscription: Subscription,
}

impl BrowserPanel {
    pub(super) const NAME: &'static str = "mancer-browser";

    pub(super) fn new(_desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("example.com"));
        let subscription =
            cx.subscribe_in(&address, window, |panel, address, event, window, cx| {
                if let InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } = event
                {
                    let text = address.read(cx).value().to_string();
                    panel.submit(&text, window, cx);
                }
            });
        let slot = Rc::new(RefCell::new(PageSlot::new()));
        let devtools_slot = Rc::new(RefCell::new(PageSlot::new()));
        let slot_display = slot.clone();
        let devtools_display = devtools_slot.clone();
        let display_subscription = window.observe_window_display(move |window, cx| {
            let rate = refresh_rate_mhz(window.refresh_interval(cx));
            if let Ok(mut page) = slot_display.try_borrow_mut()
                && let Some(host) = page.host.as_mut()
            {
                host.set_target_refresh_rate(rate);
            }
            if let Ok(mut page) = devtools_display.try_borrow_mut()
                && let Some(host) = page.host.as_mut()
            {
                host.set_target_refresh_rate(rate);
            }
        });
        let history = history_file_path()
            .map(|path| load_history(&path))
            .unwrap_or_default();
        Self {
            focus_handle: cx.focus_handle(),
            page_focus: cx.focus_handle(),
            devtools_focus: cx.focus_handle(),
            address,
            surface: None,
            devtools_surface: None,
            composition_error: None,
            rejected: None,
            can_go_back: false,
            can_go_forward: false,
            current_url: String::new(),
            history_open: false,
            history,
            devtools_open: false,
            devtools_task: None,
            handles: PageHandles {
                slot,
                notice: Rc::new(RefCell::new(None)),
                devtools_slot,
                devtools_notice: Rc::new(RefCell::new(None)),
                armed: Rc::new(Cell::new(false)),
                driver: Rc::new(RefCell::new(None)),
                panel: Rc::new(RefCell::new(None)),
                blur_page: Rc::new(Cell::new(false)),
                blur_devtools: Rc::new(Cell::new(false)),
            },
            _subscription: subscription,
            _display_subscription: display_subscription,
        }
    }

    fn submit(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = browser_address(raw) else {
            self.rejected = Some("Enter an http or https address.".into());
            cx.notify();
            return;
        };
        self.open_url(&url, window, cx);
    }

    /// Load `url` in this tab. Ignore a value that is not a clean http or https URL.
    pub(super) fn navigate(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(clean) = safe_browser_url(url) else {
            return;
        };
        self.open_url(&clean, window, cx);
    }

    #[cfg(test)]
    pub(super) fn current_url(&self) -> &str {
        &self.current_url
    }

    fn open_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.rejected = None;
        self.history_open = false;
        self.current_url = url.to_string();
        let shown = url.to_string();
        self.address
            .update(cx, |state, cx| state.set_value(shown, window, cx));
        {
            let mut page = self.handles.slot.borrow_mut();
            page.failed = false;
            if let Some(host) = page.host.as_ref() {
                host.load(url);
                page.pending_url = None;
            } else {
                page.pending_url = Some(url.to_string());
            }
        }
        if let Ok(mut notice) = self.handles.notice.try_borrow_mut() {
            *notice = None;
        }
        self.page_focus.focus(window, cx);
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.handles.slot.borrow().host.as_ref() {
            host.go_back();
        }
        cx.notify();
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.handles.slot.borrow().host.as_ref() {
            host.go_forward();
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.handles.slot.borrow().host.as_ref() {
            host.reload();
        }
        cx.notify();
    }

    fn toggle_history(&mut self, cx: &mut Context<Self>) {
        self.history_open = !self.history_open;
        cx.notify();
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        if let Some(path) = history_file_path() {
            save_history(&path, &self.history);
        }
        cx.notify();
    }

    fn toggle_devtools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.devtools_open {
            self.close_devtools(window, cx);
            return;
        }
        self.devtools_open = true;
        self.history_open = false;
        let Some(base_url) = inspector_base_url() else {
            if let Ok(mut note) = self.handles.devtools_notice.try_borrow_mut() {
                *note = Some("DevTools could not start.".into());
            }
            cx.notify();
            return;
        };
        if let Ok(mut note) = self.handles.devtools_notice.try_borrow_mut() {
            *note = None;
        }
        self.ensure_devtools_surface(window);
        let page_url = if self.current_url.is_empty() {
            None
        } else {
            Some(self.current_url.clone())
        };
        let background = cx.background_executor().clone();
        self.devtools_task = Some(cx.spawn(async move |entity, cx| {
            let url = background
                .spawn(async move { resolve_inspector_target_url(&base_url, page_url.as_deref()) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                if !this.devtools_open {
                    return;
                }
                let mut page = this.handles.devtools_slot.borrow_mut();
                page.failed = false;
                if let Some(host) = page.host.as_ref() {
                    host.load(&url);
                    page.pending_url = None;
                } else {
                    page.pending_url = Some(url);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_devtools_targets(&mut self, cx: &mut Context<Self>) {
        let Some(base_url) = inspector_base_url() else {
            return;
        };
        let mut page = self.handles.devtools_slot.borrow_mut();
        page.failed = false;
        if let Some(host) = page.host.as_ref() {
            host.load(&base_url);
            page.pending_url = None;
        } else {
            page.pending_url = Some(base_url);
        }
        cx.notify();
    }

    fn close_devtools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.devtools_open = false;
        self.devtools_task = None;
        {
            let mut page = self.handles.devtools_slot.borrow_mut();
            page.host = None;
            page.pending_url = None;
            page.failed = false;
        }
        if let Some(surface) = self.devtools_surface.as_ref()
            && let Ok(platform) = surface.platform_surface()
        {
            let _ = platform.set_visible(false);
        }
        self.page_focus.focus(window, cx);
        cx.notify();
    }

    fn apply_nav_snapshot(
        &mut self,
        snapshot: NavSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.can_go_back = snapshot.can_go_back;
        self.can_go_forward = snapshot.can_go_forward;
        if let Some(url) = safe_browser_url(&snapshot.uri) {
            self.current_url = url.clone();
            if !self.address.read(cx).focus_handle(cx).is_focused(window)
                && self.address.read(cx).value().as_ref() != url
            {
                let shown = url.clone();
                self.address
                    .update(cx, |state, cx| state.set_value(shown, window, cx));
            }
            if record_history(
                &mut self.history,
                &url,
                &snapshot.title,
                snapshot.record_visit,
            ) && let Some(path) = history_file_path()
            {
                save_history(&path, &self.history);
            }
        }
        cx.notify();
    }

    fn forward_key(&self, slot: &Rc<RefCell<PageSlot>>, keystroke: &Keystroke, pressed: bool) {
        let Some(key) = page_key(
            &keystroke.key,
            keystroke.key_char.as_deref(),
            keystroke.modifiers.control,
            keystroke.modifiers.platform,
        ) else {
            return;
        };
        if let Some(host) = slot.borrow().host.as_ref() {
            host.key(key, pressed, page_modifiers(&keystroke.modifiers));
        }
    }

    fn ensure_surface(&mut self, window: &mut Window) {
        if self.surface.is_some() || self.composition_error.is_some() {
            return;
        }
        let composition = match window.enable_window_composition() {
            Ok(composition) => composition,
            Err(_) => {
                self.composition_error = Some("The window cannot host a page.".into());
                return;
            }
        };
        self.surface = self.attach_surface(
            &composition,
            self.handles.slot.clone(),
            self.handles.blur_page.clone(),
            false,
        );
    }

    fn ensure_devtools_surface(&mut self, window: &mut Window) {
        if self.devtools_surface.is_some() {
            return;
        }
        let Ok(composition) = window.enable_window_composition() else {
            if let Ok(mut note) = self.handles.devtools_notice.try_borrow_mut() {
                *note = Some("The window cannot host DevTools.".into());
            }
            return;
        };
        self.devtools_surface = self.attach_surface(
            &composition,
            self.handles.devtools_slot.clone(),
            self.handles.blur_devtools.clone(),
            true,
        );
    }

    fn attach_surface(
        &mut self,
        composition: &WindowComposition<'_>,
        slot: Rc<RefCell<PageSlot>>,
        blur_target: Rc<Cell<bool>>,
        is_devtools: bool,
    ) -> Option<WindowCompositionSurface> {
        let surface = match composition.create_native_surface() {
            Ok(surface) => surface,
            Err(_) => {
                if is_devtools {
                    if let Ok(mut note) = self.handles.devtools_notice.try_borrow_mut() {
                        *note = Some("The window cannot host DevTools.".into());
                    }
                } else {
                    self.composition_error = Some("The window cannot host a page.".into());
                }
                return None;
            }
        };
        if composition
            .on_input(surface.id(), move |input| {
                dispatch_page_input(&slot, &blur_target, input)
            })
            .is_err()
        {
            if is_devtools {
                if let Ok(mut note) = self.handles.devtools_notice.try_borrow_mut() {
                    *note = Some("The window cannot host DevTools.".into());
                }
            } else {
                self.composition_error = Some("The window cannot host a page.".into());
            }
            let _ = composition.remove_surface(surface.id());
            return None;
        }
        Some(surface)
    }

    fn detach(&mut self, window: &mut Window) {
        self.handles.armed.set(false);
        self.devtools_task = None;
        *self.handles.driver.borrow_mut() = None;
        self.handles.devtools_slot.borrow_mut().host = None;
        self.handles.slot.borrow_mut().host = None;
        if let Ok(composition) = window.enable_window_composition() {
            if let Some(surface) = self.devtools_surface.take() {
                let _ = composition.remove_surface(surface.id());
            }
            if let Some(surface) = self.surface.take() {
                let _ = composition.remove_surface(surface.id());
            }
        } else {
            self.devtools_surface = None;
            self.surface = None;
        }
    }
}

impl Focusable for BrowserPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PanelEvent> for BrowserPanel {}

impl BasePanel for BrowserPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    fn closable(&self, _: &App) -> bool {
        true
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }

    fn on_removed(&mut self, window: &mut Window, _: &mut Context<Self>) {
        self.detach(window);
    }

    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A frame that does not redraw the tab is not a tab switch. Idle frames
        // used to unmap the page, so moving the pointer flashed it.
        self.set_page_shown(active, window, cx);
    }
}

impl Panel for BrowserPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Browser".into())
    }

    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Browser"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for BrowserPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.handles.blur_page.take() {
            self.page_focus.focus(window, cx);
        }
        if self.handles.blur_devtools.take() {
            self.devtools_focus.focus(window, cx);
        }
        self.ensure_surface(window);
        if self.devtools_open {
            self.ensure_devtools_surface(window);
        }
        if let Ok(mut panel) = self.handles.panel.try_borrow_mut() {
            *panel = Some(cx.entity());
        }
        let message = self
            .rejected
            .clone()
            .or_else(|| self.composition_error.clone())
            .or_else(|| self.handles.notice.borrow().clone());
        let devtools_message = self.handles.devtools_notice.borrow().clone();
        let page = self
            .surface
            .clone()
            .map(|surface| page_canvas(&self.handles, &self.handles.slot, false, surface));
        let devtools_page = if self.devtools_open {
            self.devtools_surface.clone().map(|surface| {
                page_canvas(&self.handles, &self.handles.devtools_slot, true, surface)
            })
        } else {
            None
        };

        let history_drawer = if self.history_open {
            Some(render_history_drawer(&self.history, &self.current_url, cx))
        } else {
            None
        };

        let devtools_pane = if self.devtools_open {
            Some(
                div()
                    .w_full()
                    .h(px(280.))
                    .min_h(px(140.))
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .child(
                        h_flex()
                            .w_full()
                            .px_2()
                            .py_1()
                            .gap_1()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("DevTools"),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        button("browser-devtools-targets")
                                            .label("Targets")
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_devtools_targets(cx);
                                            })),
                                    )
                                    .child(
                                        icon_button("browser-devtools-close")
                                            .icon(IconName::Close)
                                            .xsmall()
                                            .ghost()
                                            .tooltip("Close DevTools")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.close_devtools(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .children(devtools_message.map(|text| {
                        div()
                            .px_2()
                            .py_1()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(text)
                    }))
                    .child(
                        div()
                            .id("browser-devtools")
                            .flex_1()
                            .min_h(px(0.))
                            .track_focus(&self.devtools_focus)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.devtools_focus.focus(window, cx);
                                }),
                            )
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                                this.forward_key(
                                    &this.handles.devtools_slot,
                                    &event.keystroke,
                                    true,
                                );
                            }))
                            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                                this.forward_key(
                                    &this.handles.devtools_slot,
                                    &event.keystroke,
                                    false,
                                );
                            }))
                            .children(devtools_page),
                    ),
            )
        } else {
            None
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .p_1()
                    .items_center()
                    .child(
                        icon_button("browser-back")
                            .icon(IconName::ArrowLeft)
                            .xsmall()
                            .ghost()
                            .disabled(!self.can_go_back)
                            .tooltip("Back")
                            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
                    )
                    .child(
                        icon_button("browser-forward")
                            .icon(IconName::ArrowRight)
                            .xsmall()
                            .ghost()
                            .disabled(!self.can_go_forward)
                            .tooltip("Forward")
                            .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
                    )
                    .child(
                        icon_button("browser-reload")
                            .icon(IconName::RotateCw)
                            .xsmall()
                            .ghost()
                            .tooltip("Reload")
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        crate::clipboard::primary_input(
                            self.address.clone(),
                            Input::new(&self.address).small().w_full(),
                        )
                        .flex_1()
                        .min_w(px(0.)),
                    )
                    .child(
                        icon_button("browser-history")
                            .icon(Icon::from(AssetIcon::Clock))
                            .xsmall()
                            .ghost()
                            .selected(self.history_open)
                            .tooltip("History")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_history(cx))),
                    )
                    .child(
                        icon_button("browser-devtools")
                            .icon(IconName::Inspector)
                            .xsmall()
                            .ghost()
                            .selected(self.devtools_open)
                            .tooltip("DevTools")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_devtools(window, cx);
                            })),
                    ),
            )
            .children(message.map(|text| {
                div()
                    .px_2()
                    .pb_1()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text)
            }))
            .children(history_drawer)
            .child(
                div()
                    .id("browser-page")
                    .flex_1()
                    .min_h(px(0.))
                    .track_focus(&self.page_focus)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.page_focus.focus(window, cx);
                        }),
                    )
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if !event.keystroke.modifiers.control
                            && !event.keystroke.modifiers.alt
                            && !event.keystroke.modifiers.platform
                            && event.keystroke.key == "f5"
                        {
                            this.reload(cx);
                            return;
                        }
                        this.forward_key(&this.handles.slot, &event.keystroke, true);
                    }))
                    .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                        this.forward_key(&this.handles.slot, &event.keystroke, false);
                    }))
                    .children(page),
            )
            .children(devtools_pane)
    }
}

fn page_canvas(
    handles: &PageHandles,
    slot: &Rc<RefCell<PageSlot>>,
    is_devtools: bool,
    surface: WindowCompositionSurface,
) -> impl IntoElement {
    let handles = handles.clone();
    let slot_paint = slot.clone();
    canvas(
        move |bounds, window, cx| {
            place_page(&handles, is_devtools, window, cx, &surface, bounds);
        },
        move |bounds, _, window, _cx| {
            // The native page blocks the desk hit test, so a cursor on
            // the page element is never selected. Set it for the window
            // while the pointer is inside the page.
            if !bounds.contains(&window.mouse_position()) {
                return;
            }
            let cursor = slot_paint
                .try_borrow()
                .ok()
                .and_then(|page| page.host.as_ref().map(PageHost::cursor))
                .unwrap_or(PageCursor::Arrow);
            window.set_window_cursor_style(desk_cursor(cursor));
        },
    )
    .size_full()
}

fn render_history_drawer(
    history: &[HistoryEntry],
    current_url: &str,
    cx: &mut Context<BrowserPanel>,
) -> impl IntoElement + use<> {
    let rows = history.iter().enumerate().map(|(ix, entry)| {
        let label = if entry.title.trim().is_empty() {
            entry.url.clone()
        } else {
            entry.title.clone()
        };
        let url = entry.url.clone();
        let active = entry.url == current_url;
        h_flex()
            .id(("browser-history-row", ix))
            .w_full()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .rounded(cx.theme().radius)
            .when(active, |row| row.bg(cx.theme().list_active))
            .hover(|row| row.bg(cx.theme().list_hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_url(&url, window, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(label),
            )
            .child(
                div()
                    .max_w(px(260.))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(entry.url.clone()),
            )
    });

    div()
        .w_full()
        .max_h(px(220.))
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .child(
            h_flex()
                .w_full()
                .px_2()
                .py_1()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("History"),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .when(!history.is_empty(), |bar| {
                            bar.child(
                                button("browser-history-clear")
                                    .label("Clear")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_history(cx);
                                    })),
                            )
                        })
                        .child(
                            icon_button("browser-history-close")
                                .icon(IconName::Close)
                                .xsmall()
                                .ghost()
                                .tooltip("Close History")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.history_open = false;
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .child(
            div()
                .id("browser-history-list")
                .flex_1()
                .min_h(px(0.))
                .p_1()
                .overflow_y_scroll()
                .when(history.is_empty(), |list| {
                    list.child(
                        div()
                            .px_2()
                            .py_2()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("No pages visited yet."),
                    )
                })
                .children(rows),
        )
}

struct SurfaceSize {
    logical: (u32, u32),
    device: (i32, i32),
    scale: f32,
}

fn place_page(
    handles: &PageHandles,
    is_devtools: bool,
    window: &mut Window,
    cx: &App,
    surface: &WindowCompositionSurface,
    bounds: Bounds<Pixels>,
) {
    let scale = window.scale_factor();
    let logical = (
        f32::from(bounds.size.width).round().max(0.0) as u32,
        f32::from(bounds.size.height).round().max(0.0) as u32,
    );
    // The page bitmap is `logical * scale` pixels. The window must be that
    // same size, or the compositor scales it and the text goes soft.
    let mut device_bounds = bounds.to_device_pixels(scale);
    if logical.0 > 0 && logical.1 > 0 {
        device_bounds.size.width =
            gpui::DevicePixels((logical.0 as f32 * scale).round().max(1.0) as i32);
        device_bounds.size.height =
            gpui::DevicePixels((logical.1 as f32 * scale).round().max(1.0) as i32);
    }
    let device = (device_bounds.size.width.0, device_bounds.size.height.0);
    let (slot, notice) = if is_devtools {
        (&handles.devtools_slot, &handles.devtools_notice)
    } else {
        (&handles.slot, &handles.notice)
    };
    let mut page = match slot.try_borrow_mut() {
        Ok(page) => page,
        Err(_) => return,
    };
    page.origin = bounds.origin;
    if page.host.is_none()
        && !page.failed
        && let Some(url) = page.pending_url.clone()
        && logical.0 > 0
        && logical.1 > 0
    {
        let size = SurfaceSize {
            logical,
            device,
            scale,
        };
        match open_host(window, cx, surface, size, is_devtools, &url) {
            Ok(host) => {
                page.pending_url = None;
                page.host = Some(host);
                if let Ok(mut note) = notice.try_borrow_mut() {
                    *note = None;
                }
            }
            Err(err) => {
                page.failed = true;
                if let Ok(mut note) = notice.try_borrow_mut() {
                    *note = Some(err);
                }
            }
        }
    }
    let show = page.host.is_some();
    if let Some(host) = page.host.as_mut() {
        host.resize(logical, device, scale);
        host.set_shown(true);
    }
    drop(page);
    if let Ok(platform) = surface.platform_surface() {
        if show && platform.bounds() != device_bounds {
            let _ = platform.set_bounds(device_bounds);
        }
        let _ = platform.set_visible(show);
    }
    if show && !handles.armed.get() {
        handles.armed.set(true);
        start_page_driver(handles.clone(), window, cx);
    }
}

fn open_host(
    window: &Window,
    cx: &App,
    surface: &WindowCompositionSurface,
    size: SurfaceSize,
    is_devtools: bool,
    url: &str,
) -> Result<PageHost, String> {
    let display =
        wayland_display(window).ok_or_else(|| "The window cannot host a page.".to_string())?;
    let wl_surface =
        wayland_surface(surface).ok_or_else(|| "The window cannot host a page.".to_string())?;
    let refresh_mhz = refresh_rate_mhz(window.refresh_interval(cx));
    if is_devtools {
        PageHost::open_inspector(
            display,
            wl_surface,
            size.logical,
            size.device,
            size.scale,
            refresh_mhz,
            url,
        )
    } else {
        PageHost::open(
            display,
            wl_surface,
            size.logical,
            size.device,
            size.scale,
            refresh_mhz,
            url,
        )
    }
}

fn wayland_display(window: &Window) -> Option<*mut std::ffi::c_void> {
    let handle = window.display_handle().ok()?;
    match handle.as_raw() {
        RawDisplayHandle::Wayland(wayland) => Some(wayland.display.as_ptr()),
        _ => None,
    }
}

fn wayland_surface(surface: &WindowCompositionSurface) -> Option<*mut std::ffi::c_void> {
    let platform = surface.platform_surface().ok()?;
    let boxed = platform.platform_handle().ok()?;
    let handle = boxed.downcast::<RawWindowHandle>().ok()?;
    match *handle {
        RawWindowHandle::Wayland(wayland) => Some(wayland.surface.as_ptr()),
        _ => None,
    }
}

/// Drive WebKit on demand from GLib fd readiness while the Browser tab is active.
fn start_page_driver(handles: PageHandles, window: &Window, cx: &App) {
    let armed_next = handles.armed.clone();
    let driver = handles.driver.clone();
    let slot = handles.slot;
    let devtools_slot = handles.devtools_slot;
    let panel = handles.panel;
    let blur_page = handles.blur_page;
    let blur_devtools = handles.blur_devtools;
    let background = cx.background_executor().clone();
    let task = window.spawn(cx, async move |async_cx| {
        enum Step {
            Wait(WakeSignal),
            Yield,
            Stop,
        }
        loop {
            if !armed_next.get() {
                break;
            }
            let mut cursor_changed = false;
            let mut nav_snapshot = None;
            let focus_page = blur_page.take();
            let focus_devtools = blur_devtools.take();
            let step = match (slot.try_borrow(), devtools_slot.try_borrow()) {
                (Ok(page), Ok(devtools)) => {
                    let mut hosts = Vec::with_capacity(2);
                    if let Some(host) = page.host.as_ref() {
                        hosts.push(host);
                    }
                    if let Some(host) = devtools.host.as_ref() {
                        hosts.push(host);
                    }
                    if let Some(first) = hosts.first().copied() {
                        let poll_arm = PageHost::pump_hosts(&hosts);
                        if let Some(host) = page.host.as_ref() {
                            cursor_changed |= host.cursor_changed();
                            nav_snapshot = host.take_nav_snapshot();
                        }
                        if let Some(host) = devtools.host.as_ref() {
                            cursor_changed |= host.cursor_changed();
                        }
                        let signal = first.wake_signal();
                        match poll_arm {
                            PollArm::Wait => Step::Wait(signal),
                            PollArm::Yield => Step::Yield,
                        }
                    } else {
                        Step::Stop
                    }
                }
                _ => Step::Yield,
            };
            if focus_page || focus_devtools || cursor_changed || nav_snapshot.is_some() {
                let entity = panel.borrow().clone();
                if let Some(entity) = entity {
                    let _ = async_cx.update(|window, cx| {
                        entity.update(cx, |this, cx| {
                            if let Some(snapshot) = nav_snapshot {
                                this.apply_nav_snapshot(snapshot, window, cx);
                            }
                            if focus_page {
                                this.page_focus.focus(window, cx);
                            }
                            if focus_devtools {
                                this.devtools_focus.focus(window, cx);
                            }
                            if cursor_changed {
                                cx.notify();
                            }
                        });
                    });
                }
            }
            match step {
                Step::Stop => break,
                // Yield through the background timer so calloop dispatches Wayland
                // frames and input before the next WebKit pump runs.
                Step::Yield => background.timer(Duration::from_millis(1)).await,
                Step::Wait(signal) => signal.wait().await,
            }
        }
        armed_next.set(false);
    });
    if let Ok(mut slot) = driver.try_borrow_mut() {
        *slot = Some(task);
    }
}

impl BrowserPanel {
    fn set_page_shown(&mut self, shown: bool, window: &mut Window, cx: &App) {
        if !shown {
            self.handles.armed.set(false);
            if let Ok(mut driver) = self.handles.driver.try_borrow_mut() {
                *driver = None;
            }
        }
        if let Ok(mut page) = self.handles.slot.try_borrow_mut()
            && let Some(host) = page.host.as_mut()
        {
            host.set_shown(shown);
        }
        if let Ok(mut devtools) = self.handles.devtools_slot.try_borrow_mut()
            && let Some(host) = devtools.host.as_mut()
        {
            host.set_shown(shown && self.devtools_open);
        }
        if let Some(surface) = self.surface.as_ref()
            && let Ok(platform) = surface.platform_surface()
        {
            let _ = platform.set_visible(shown);
        }
        if let Some(surface) = self.devtools_surface.as_ref()
            && let Ok(platform) = surface.platform_surface()
        {
            let _ = platform.set_visible(shown && self.devtools_open);
        }
        let has_host = self.handles.slot.borrow().host.is_some()
            || (self.devtools_open && self.handles.devtools_slot.borrow().host.is_some());
        if shown && !self.handles.armed.get() && has_host {
            self.handles.armed.set(true);
            start_page_driver(self.handles.clone(), window, cx);
        }
    }
}

fn record_history(
    history: &mut Vec<HistoryEntry>,
    url: &str,
    title: &str,
    record_visit: bool,
) -> bool {
    let Some(clean) = safe_browser_url(url) else {
        return false;
    };
    let clean_title = title.trim();
    if let Some(first) = history.first_mut()
        && first.url == clean
    {
        if !clean_title.is_empty() && first.title != clean_title {
            first.title = clean_title.to_string();
            return true;
        }
        return false;
    }
    if !record_visit {
        return false;
    }
    history.retain(|entry| entry.url != clean);
    history.insert(
        0,
        HistoryEntry {
            url: clean,
            title: clean_title.to_string(),
        },
    );
    history.truncate(MAX_HISTORY);
    true
}

fn load_history(path: &Path) -> Vec<HistoryEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(entries) = serde_json::from_str::<Vec<HistoryEntry>>(&raw) else {
        return Vec::new();
    };
    let mut cleaned = Vec::new();
    for entry in entries {
        if let Some(url) = safe_browser_url(&entry.url)
            && !cleaned.iter().any(|item: &HistoryEntry| item.url == url)
        {
            cleaned.push(HistoryEntry {
                url,
                title: entry.title.trim().to_string(),
            });
            if cleaned.len() >= MAX_HISTORY {
                break;
            }
        }
    }
    cleaned
}

fn save_history(path: &Path, history: &[HistoryEntry]) {
    let Ok(bytes) = serde_json::to_vec_pretty(history) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    #[cfg(unix)]
    let written = {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut file| file.write_all(&bytes))
    };
    #[cfg(not(unix))]
    let written = fs::write(&tmp, &bytes);
    if written.is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

fn dispatch_page_input(
    slot: &Rc<RefCell<PageSlot>>,
    blur_page: &Rc<Cell<bool>>,
    input: &PlatformInput,
) -> DispatchEventResult {
    let forward = DispatchEventResult {
        propagate: true,
        default_prevented: false,
    };
    let Ok(page) = slot.try_borrow() else {
        return forward;
    };
    let Some(host) = page.host.as_ref() else {
        return forward;
    };
    match input {
        PlatformInput::MouseMove(event) => {
            let (x, y) = page_point(event.position, page.origin);
            let button = event
                .pressed_button
                .as_ref()
                .and_then(button_code)
                .unwrap_or(0);
            let mods = page_pointer_modifiers(&event.modifiers, event.pressed_button);
            host.pointer(true, x, y, button, false, mods);
        }
        PlatformInput::MouseExited(_) => {
            // A point outside the page clears the hover state.
            host.pointer(true, -1, -1, 0, false, 0);
            host.clear_cursor();
        }
        PlatformInput::MouseDown(event) => {
            match event.button {
                MouseButton::Navigate(NavigationDirection::Back) => {
                    host.go_back();
                    return forward;
                }
                MouseButton::Navigate(NavigationDirection::Forward) => {
                    host.go_forward();
                    return forward;
                }
                _ => {}
            }
            let Some(button) = button_code(&event.button) else {
                return forward;
            };
            if !blur_page.replace(true) {
                host.wake_signal().wake();
            }
            let (x, y) = page_point(event.position, page.origin);
            let move_mods = page_modifiers(&event.modifiers);
            let press_mods = page_pointer_modifiers(&event.modifiers, Some(event.button));
            host.pointer(true, x, y, 0, false, move_mods);
            host.pointer(false, x, y, button, true, press_mods);
        }
        PlatformInput::MouseUp(event) => {
            let Some(button) = button_code(&event.button) else {
                return forward;
            };
            let (x, y) = page_point(event.position, page.origin);
            host.pointer(false, x, y, button, false, page_modifiers(&event.modifiers));
        }
        PlatformInput::Scroll(event) => {
            let (x, y) = page_point(event.position, page.origin);
            let (dx, dy) = scroll_deltas_2d(&event.delta);
            let mods = page_modifiers(&event.modifiers);
            host.scroll_2d(x, y, dx, dy, mods);
        }
        // This gpui-fast build delivers pointer events here. Keys go to the
        // focused element, so the address field keeps them while it is focused.
        _ => {}
    }
    forward
}

fn button_code(button: &MouseButton) -> Option<u32> {
    match button {
        MouseButton::Left => Some(1),
        MouseButton::Middle => Some(2),
        MouseButton::Right => Some(3),
        MouseButton::Navigate(_) => None,
    }
}

const PIXELS_PER_LINE: f32 = 20.0;

fn scroll_deltas_2d(delta: &ScrollDelta) -> (f64, f64) {
    match delta {
        ScrollDelta::Pixels(point) => {
            (f64::from(f32::from(point.x)), f64::from(f32::from(point.y)))
        }
        ScrollDelta::Lines(point) => (
            f64::from(point.x * PIXELS_PER_LINE),
            f64::from(point.y * PIXELS_PER_LINE),
        ),
    }
}

/// Map a GPUI key to a WPE keysym. Super chords and non-editing control chords
/// stay with the desk.
fn page_key(key: &str, key_char: Option<&str>, control: bool, platform: bool) -> Option<u32> {
    if platform {
        return None;
    }
    if !control
        && let Some(text) = key_char
        && let Some(ch) = text.chars().next()
        && text.chars().nth(1).is_none()
        && !ch.is_control()
    {
        let code = u32::from(ch);
        return Some(if code <= 0xff {
            code
        } else {
            unicode_to_keysym(code)
        });
    }
    if control && matches!(key, "a" | "c" | "v" | "x" | "z" | "y") {
        return key.chars().next().map(u32::from);
    }
    Some(match key {
        "space" => 0x0020,
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" => 0xff0d,
        "escape" => 0xff1b,
        "delete" => 0xffff,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        _ => return None,
    })
}

const WPE_BUTTON1_MASK: u32 = 1 << 20;
const WPE_BUTTON2_MASK: u32 = 1 << 21;
const WPE_BUTTON3_MASK: u32 = 1 << 22;

fn page_pointer_modifiers(modifiers: &Modifiers, pressed_button: Option<MouseButton>) -> u32 {
    let mut bits = page_modifiers(modifiers);
    match pressed_button {
        Some(MouseButton::Left) => bits |= WPE_BUTTON1_MASK,
        Some(MouseButton::Middle) => bits |= WPE_BUTTON2_MASK,
        Some(MouseButton::Right) => bits |= WPE_BUTTON3_MASK,
        _ => {}
    }
    bits
}

fn desk_cursor(cursor: PageCursor) -> CursorStyle {
    match cursor {
        PageCursor::Arrow => CursorStyle::Arrow,
        PageCursor::Hand => CursorStyle::PointingHand,
        PageCursor::Text => CursorStyle::IBeam,
        PageCursor::Crosshair => CursorStyle::Crosshair,
        PageCursor::OpenHand => CursorStyle::OpenHand,
        PageCursor::ClosedHand => CursorStyle::ClosedHand,
        PageCursor::ResizeColumn => CursorStyle::ResizeColumn,
        PageCursor::ResizeRow => CursorStyle::ResizeRow,
        PageCursor::ResizeLeftRight => CursorStyle::ResizeLeftRight,
        PageCursor::ResizeUpDown => CursorStyle::ResizeUpDown,
        PageCursor::ResizeUpLeftDownRight => CursorStyle::ResizeUpLeftDownRight,
        PageCursor::ResizeUpRightDownLeft => CursorStyle::ResizeUpRightDownLeft,
        PageCursor::NotAllowed => CursorStyle::OperationNotAllowed,
        PageCursor::Alias => CursorStyle::DragLink,
        PageCursor::Copy => CursorStyle::DragCopy,
        PageCursor::Menu => CursorStyle::ContextualMenu,
        PageCursor::VerticalText => CursorStyle::IBeamCursorForVerticalLayout,
    }
}

fn page_point(position: Point<Pixels>, origin: Point<Pixels>) -> (i32, i32) {
    let x = f32::from(position.x - origin.x).round();
    let y = f32::from(position.y - origin.y).round();
    (x as i32, y as i32)
}

fn page_modifiers(modifiers: &Modifiers) -> u32 {
    let mut bits = 0;
    if modifiers.control {
        bits |= 1;
    }
    if modifiers.shift {
        bits |= 1 << 1;
    }
    if modifiers.alt {
        bits |= 1 << 2;
    }
    if modifiers.platform {
        bits |= 1 << 3;
    }
    bits
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, ScrollDelta, point, px};

    use super::{
        WPE_BUTTON1_MASK, WPE_BUTTON2_MASK, WPE_BUTTON3_MASK, page_key, page_modifiers, page_point,
        page_pointer_modifiers, scroll_deltas_2d,
    };

    #[test]
    fn browser_address_adds_https_and_rejects_other_schemes() {
        assert_eq!(
            super::browser_address("google.com").as_deref(),
            Some("https://google.com")
        );
        assert_eq!(
            super::browser_address("  localhost:3000/path ").as_deref(),
            Some("https://localhost:3000/path")
        );
        assert_eq!(
            super::browser_address("http://127.0.0.1").as_deref(),
            Some("http://127.0.0.1")
        );
        assert!(super::browser_address("file:///etc/passwd").is_none());
        assert!(super::browser_address("javascript:alert(1)").is_none());
        assert!(super::browser_address("").is_none());
    }

    #[test]
    fn page_key_maps_typing_named_keys_and_editing_chords() {
        assert_eq!(page_key("a", Some("a"), false, false), Some(u32::from('a')));
        assert_eq!(page_key("enter", None, false, false), Some(0xff0d));
        assert_eq!(page_key("left", None, false, false), Some(0xff51));
        assert_eq!(page_key("backspace", None, false, false), Some(0xff08));
        assert_eq!(page_key("space", None, false, false), Some(0x0020));
        assert_eq!(page_key("space", None, true, false), Some(0x0020));
        assert_eq!(page_key("left", None, true, false), Some(0xff51));
        assert_eq!(page_key("a", Some("a"), true, false), Some(u32::from('a')));
        assert_eq!(page_key("c", None, true, false), Some(u32::from('c')));
        assert_eq!(page_key("b", Some("b"), true, false), None);
        assert_eq!(page_key("a", Some("a"), false, true), None);
        assert_eq!(page_key("f1", None, false, false), None);
        assert_eq!(page_key("€", Some("€"), false, false), Some(0x20ac));
    }

    #[test]
    fn page_point_is_relative_to_the_page_origin() {
        assert_eq!(
            page_point(point(px(30.), px(50.)), point(px(10.), px(20.))),
            (20, 30)
        );
    }

    #[test]
    fn page_modifiers_use_wpe_bits() {
        let modifiers = Modifiers {
            control: true,
            alt: false,
            shift: true,
            platform: true,
            function: false,
        };
        assert_eq!(page_modifiers(&modifiers), 1 | 2 | 8);
        assert_eq!(
            page_pointer_modifiers(&modifiers, Some(MouseButton::Left)),
            1 | 2 | 8 | WPE_BUTTON1_MASK
        );
        assert_eq!(
            page_pointer_modifiers(&Modifiers::default(), Some(MouseButton::Middle)),
            WPE_BUTTON2_MASK
        );
        assert_eq!(
            page_pointer_modifiers(&Modifiers::default(), Some(MouseButton::Right)),
            WPE_BUTTON3_MASK
        );
    }

    #[test]
    fn scroll_deltas_2d_preserves_fractional_pixels_and_scales_lines() {
        let pixels = ScrollDelta::Pixels(point(px(0.25), px(-1.5)));
        assert_eq!(scroll_deltas_2d(&pixels), (0.25, -1.5));

        let lines = ScrollDelta::Lines(point(0.5, -3.0));
        assert_eq!(scroll_deltas_2d(&lines), (10.0, -60.0));
    }

    #[test]
    fn record_history_deduplicates_updates_titles_and_caps_size() {
        let mut history = Vec::new();
        assert!(!super::record_history(
            &mut history,
            "javascript:alert(1)",
            "Bad",
            true
        ));
        assert!(!super::record_history(
            &mut history,
            "https://example.com",
            "Example",
            false
        ));
        assert!(super::record_history(
            &mut history,
            "https://example.com",
            "",
            true
        ));
        assert_eq!(history.len(), 1);
        assert!(super::record_history(
            &mut history,
            "https://example.com",
            "Example Domain",
            false
        ));
        assert_eq!(history[0].title, "Example Domain");
        assert!(super::record_history(
            &mut history,
            "https://youtube.com",
            "YouTube",
            true
        ));
        assert!(super::record_history(
            &mut history,
            "https://example.com",
            "Example Domain",
            true
        ));
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].url, "https://example.com");
        assert_eq!(history[1].url, "https://youtube.com");

        for i in 0..60 {
            let url = format!("https://site-{i}.example.com");
            assert!(super::record_history(&mut history, &url, "Site", true));
        }
        assert_eq!(history.len(), super::MAX_HISTORY);
    }
}
