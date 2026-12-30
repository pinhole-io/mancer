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
    DialogKind, MenuItem, NavSnapshot, OptionMenu, PageCursor, PageHost, PagePrompt, PollArm,
    PopupSurface, PromptAnswer, ScriptDialog, WakeSignal, history_file_path, inspector_base_url,
    refresh_rate_mhz, resolve_inspector_target_url, unicode_to_keysym,
};
use crate::control::{button, icon_button};
use crate::session::safe_browser_url;

mod devtool_surface;
mod history;
mod mask;
mod page;
mod panel;
mod popup;
mod prompt;

#[cfg(test)]
use history::record_history;
#[cfg(test)]
use mask::{WPE_BUTTON1_MASK, WPE_BUTTON2_MASK, WPE_BUTTON3_MASK, scroll_deltas_2d};
#[cfg(test)]
use page::{page_key, page_modifiers, page_point, page_pointer_modifiers};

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
    popup_slot: Rc<RefCell<PageSlot>>,
    blur_popup: Rc<Cell<bool>>,
    popup_target: Rc<Cell<Option<PopupSurface>>>,
}

/// One of the pages a Browser tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageKind {
    Main,
    Devtools,
    Popup,
}

impl PageHandles {
    fn slot_for(&self, kind: PageKind) -> &Rc<RefCell<PageSlot>> {
        match kind {
            PageKind::Main => &self.slot,
            PageKind::Devtools => &self.devtools_slot,
            PageKind::Popup => &self.popup_slot,
        }
    }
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
    popup_surface: Option<WindowCompositionSurface>,
    popup_focus: FocusHandle,
    popup_title: String,
    prompt: Option<prompt::OpenPrompt>,
    prompt_focus: FocusHandle,
    handles: PageHandles,
    _subscription: Subscription,
    _display_subscription: Subscription,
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

#[cfg(test)]
mod tests;
