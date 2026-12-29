use super::appearance_voice::ChoiceSpec;
use super::editor_rule::apply_window;
use super::*;

pub(super) fn choice_row<P>(
    cx: &mut Context<Desk>,
    spec: ChoiceSpec,
    on_pick: P,
) -> impl gpui::IntoElement + use<P>
where
    P: Fn(SharedString, &mut Window, &mut gpui::App) + 'static,
{
    let ChoiceSpec {
        title,
        sentence,
        id,
        options,
        current,
        scrollable,
    } = spec;
    let label = options
        .iter()
        .find(|(value, _)| value == &current)
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| current.clone());
    let access = format!("{title}: {label}");
    let on_pick = std::rc::Rc::new(on_pick);
    let trigger = button(id)
        .label(label)
        .dropdown_caret(true)
        .outline()
        .small()
        .accessibility_label(access);
    field_row(
        cx,
        title,
        sentence,
        trigger.dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |menu, _, _| {
            let on_pick = on_pick.clone();
            menu_rows(
                menu,
                &options,
                current.as_ref(),
                scrollable,
                move |value, window, cx| on_pick(value, window, cx),
            )
        }),
    )
}

pub(super) fn switch_row<W>(
    cx: &mut Context<Desk>,
    title: &'static str,
    sentence: &'static str,
    id: &'static str,
    on: bool,
    write: W,
) -> impl gpui::IntoElement + use<W>
where
    W: Fn(bool, &mut Window, &mut gpui::App) + 'static,
{
    field_row(
        cx,
        title,
        sentence,
        Switch::new(id)
            .accessibility_label(title)
            .checked(on)
            .cursor_pointer()
            .on_click(move |checked: &bool, window, cx| write(*checked, window, cx)),
    )
}

pub(super) fn feature_row(
    cx: &mut Context<Desk>,
    title: &'static str,
    sentence: &'static str,
    id: &'static str,
    on: bool,
    write: fn(&mut FeatureFlags, bool),
    desk: Entity<Desk>,
) -> impl gpui::IntoElement + use<> {
    switch_row(cx, title, sentence, id, on, move |on, _, cx| {
        desk.update(cx, |desk, cx| {
            write(&mut desk.features, on);
            let flags = desk.features;
            desk.link.features_set(flags);
            cx.emit(DeskEvent::SyncFeatures);
            cx.notify();
        });
    })
}

pub(super) fn tab_size_row(
    cx: &mut Context<Desk>,
    size: u8,
    desk: Entity<Desk>,
) -> impl gpui::IntoElement + use<> {
    field_row(
        cx,
        "Tab size",
        "Spaces for one tab stop. The range is 1 to 8.",
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                icon_button("settings-tab-minus")
                    .icon(IconName::Minus)
                    .xsmall()
                    .ghost()
                    .disabled(size <= 1)
                    .on_click({
                        let desk = desk.clone();
                        cx.listener(move |_, _, _, cx| {
                            let next = prefs::current().tab_size.saturating_sub(1);
                            set_tab_size(next, &desk, cx);
                        })
                    }),
            )
            .child(
                div()
                    .w(px(24.))
                    .text_center()
                    .text_sm()
                    .child(size.to_string()),
            )
            .child(
                icon_button("settings-tab-plus")
                    .icon(IconName::Plus)
                    .xsmall()
                    .ghost()
                    .disabled(size >= 8)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let next = prefs::current().tab_size.saturating_add(1);
                        set_tab_size(next, &desk, cx);
                    })),
            ),
    )
}

pub(super) fn set_tab_size(size: u8, desk: &Entity<Desk>, cx: &mut gpui::App) {
    let size = size.clamp(1, 8);
    prefs::update(|prefs| prefs.tab_size = size);
    apply_window(cx, desk);
}

pub(super) fn field_row(
    cx: &gpui::App,
    title: &'static str,
    sentence: &'static str,
    control: impl gpui::IntoElement,
) -> gpui::Div {
    div()
        .w_full()
        .py_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(sentence),
                ),
        )
        .child(control)
}

pub(super) fn theme_choices() -> Vec<(SharedString, SharedString)> {
    crate::theme::catalog()
        .names()
        .into_iter()
        .map(|name| (SharedString::from(name.clone()), SharedString::from(name)))
        .collect()
}

pub(super) fn theme_label() -> SharedString {
    let saved = prefs::current().theme;
    SharedString::from(crate::theme::catalog().resolve(&saved).name.clone())
}

pub(super) fn font_choices(fonts: &[String]) -> Vec<(SharedString, SharedString)> {
    let mut items = vec![(SharedString::from(""), SharedString::from("Theme default"))];
    for name in fonts {
        items.push((
            SharedString::from(name.clone()),
            SharedString::from(name.clone()),
        ));
    }
    items
}

pub(super) fn preset_row(
    cx: &mut Context<Desk>,
    names: &[String],
) -> impl gpui::IntoElement + use<> {
    let mut row = div().flex().flex_wrap().items_center().gap_2();
    for (id, label, name, program, args) in PRESETS {
        if names.iter().any(|current| current == name) {
            continue;
        }
        let name = (*name).to_string();
        let program = (*program).to_string();
        let args = args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>();
        row = row.child(
            button(*id)
                .label(*label)
                .small()
                .outline()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
                    desk.add_preset(&name, &program, &words, window, cx);
                    cx.notify();
                })),
        );
    }
    row = row.child(
        button("add-agent")
            .label("Add agent")
            .icon(IconName::Plus)
            .small()
            .ghost()
            .on_click(cx.listener(|desk, _, window, cx| {
                desk.add_agent(window, cx);
                cx.notify();
            })),
    );
    row
}
