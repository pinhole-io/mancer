use super::page_model::scroll_page;
use super::row::feature_row;
use super::*;

pub(in super::super) fn features(
    cx: &mut Context<Desk>,
    flags: FeatureFlags,
    bare: bool,
) -> gpui::AnyElement {
    let desk = cx.entity();
    let body = div()
        .flex()
        .flex_col()
        .child(feature_row(
            cx,
            "Services",
            "Start and stop project services. Off stops a service that is running.",
            "settings-services",
            flags.services,
            |flags, on| flags.services = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Reviews",
            "Open a diff, accept it, or toss it. Off blocks those actions. Files stay on disk.",
            "settings-reviews",
            flags.reviews,
            |flags, on| flags.reviews = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Jobs",
            "Run saved jobs on a schedule. Off pauses the scheduler. Saved jobs stay.",
            "settings-jobs",
            flags.jobs,
            |flags, on| flags.jobs = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Bots",
            "Wake a saved bot. Off pauses every bot. Saved bots stay.",
            "settings-bots",
            flags.bots,
            |flags, on| flags.bots = on,
            desk,
        ));
    if bare {
        return body.into_any_element();
    }
    scroll_page(cx, "Features", false, |_, _| {}, body).into_any_element()
}

pub(super) fn field_label(cx: &gpui::App, text: &'static str) -> gpui::Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

pub(super) fn field_slot(field: Entity<InputState>) -> gpui::Div {
    crate::clipboard::primary_input(field.clone(), Input::new(&field).small())
        .flex_1()
        .min_w(px(0.))
}

impl Desk {
    /// Open the Models page.
    ///
    /// Focus leaves the model menu first, so the menu closes.
    pub(in super::super) fn open_model_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer.focus_handle(cx).focus(window, cx);
        self.section = Section::Models;
        if self.bot_builder.models.is_empty() {
            self.request_bot_catalog();
        }
        self.open_settings(window, cx);
        cx.notify();
    }

    pub(in super::super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.settings_error.clear();
        self.expect_roster = true;
        if !self.roster.is_empty() {
            let roster = self.roster.clone();
            self.fill_drafts(&roster, window, cx);
        }
        self.link.config_get();
        self.link.features();
        self.link.bots();
        cx.emit(DeskEvent::OpenSettings);
    }
}
