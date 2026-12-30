use super::history::{record_history, save_history};
use super::page::{dispatch_page_input, page_key, page_modifiers};
use super::*;

impl BrowserPanel {
    pub(super) fn toggle_devtools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn open_devtools_targets(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn close_devtools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.devtools_open = false;
        self.devtools_task = None;
        self.forget_prompt(PageKind::Devtools);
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

    pub(super) fn apply_nav_snapshot(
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

    pub(super) fn forward_key(
        &self,
        slot: &Rc<RefCell<PageSlot>>,
        keystroke: &Keystroke,
        pressed: bool,
    ) {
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

    pub(super) fn ensure_surface(&mut self, window: &mut Window) {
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
            PageKind::Main,
        );
    }

    pub(super) fn ensure_devtools_surface(&mut self, window: &mut Window) {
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
            PageKind::Devtools,
        );
    }

    pub(super) fn attach_surface(
        &mut self,
        composition: &WindowComposition<'_>,
        slot: Rc<RefCell<PageSlot>>,
        blur_target: Rc<Cell<bool>>,
        kind: PageKind,
    ) -> Option<WindowCompositionSurface> {
        let surface = composition
            .create_native_surface()
            .ok()
            .and_then(|surface| {
                if composition
                    .on_input(surface.id(), move |input| {
                        dispatch_page_input(&slot, &blur_target, input)
                    })
                    .is_err()
                {
                    let _ = composition.remove_surface(surface.id());
                    return None;
                }
                Some(surface)
            });
        if surface.is_none() {
            match kind {
                PageKind::Main => {
                    self.composition_error = Some("The window cannot host a page.".into());
                }
                PageKind::Devtools => {
                    if let Ok(mut note) = self.handles.devtools_notice.try_borrow_mut() {
                        *note = Some("The window cannot host DevTools.".into());
                    }
                }
                // Without a spare surface the page cannot open popups.
                PageKind::Popup => {}
            }
        }
        surface
    }

    pub(super) fn detach(&mut self, window: &mut Window) {
        self.handles.armed.set(false);
        self.devtools_task = None;
        *self.handles.driver.borrow_mut() = None;
        self.prompt = None;
        self.handles.popup_target.set(None);
        self.handles.popup_slot.borrow_mut().host = None;
        self.handles.devtools_slot.borrow_mut().host = None;
        self.handles.slot.borrow_mut().host = None;
        if let Ok(composition) = window.enable_window_composition() {
            if let Some(surface) = self.popup_surface.take() {
                let _ = composition.remove_surface(surface.id());
            }
            if let Some(surface) = self.devtools_surface.take() {
                let _ = composition.remove_surface(surface.id());
            }
            if let Some(surface) = self.surface.take() {
                let _ = composition.remove_surface(surface.id());
            }
        } else {
            self.popup_surface = None;
            self.devtools_surface = None;
            self.surface = None;
        }
    }
}

pub(super) fn wayland_surface(surface: &WindowCompositionSurface) -> Option<*mut std::ffi::c_void> {
    let platform = surface.platform_surface().ok()?;
    let boxed = platform.platform_handle().ok()?;
    let handle = boxed.downcast::<RawWindowHandle>().ok()?;
    match *handle {
        RawWindowHandle::Wayland(wayland) => Some(wayland.surface.as_ptr()),
        _ => None,
    }
}
