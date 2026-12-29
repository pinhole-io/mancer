use super::*;

impl Selectable for MentionAnchor {
    fn selected(self, _: bool) -> Self {
        self
    }

    fn is_selected(&self) -> bool {
        false
    }
}

impl RenderOnce for MentionAnchor {
    fn render(self, _: &mut gpui::Window, _: &mut gpui::App) -> impl IntoElement {
        div().w_full().h(px(0.))
    }
}

pub(in super::super) fn chip_trigger(
    id: &'static str,
    label: SharedString,
    open: bool,
    label_max: f32,
    cx: &gpui::App,
) -> gpui::Stateful<Div> {
    let bg = if open {
        cx.theme().secondary_active
    } else {
        cx.theme().secondary
    };
    let tip = label.clone();
    let shown = match id {
        "model-chip" | "build-model-chip" => selected_model_chip_label(label.as_ref()),
        _ => label,
    };
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .h(px(24.))
        .px_2()
        .when(id == "model-chip", |chip| {
            chip.flex_shrink_1().min_w(px(0.))
        })
        .when(id != "model-chip", |chip| chip.flex_shrink_0())
        .rounded(cx.theme().radius)
        .bg(bg)
        .hover(|s| s.bg(cx.theme().secondary_hover))
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().foreground)
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(
            div()
                .when(id == "model-chip", |label| {
                    label
                        .debug_selector(|| "model-chip-label".to_string())
                        .flex_shrink_1()
                })
                .max_w(px(label_max))
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(shown),
        )
        .child(
            Icon::new(IconName::ChevronDown)
                .xsmall()
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground),
        )
}
