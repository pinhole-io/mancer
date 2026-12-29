use super::editor_rule::apply_window;
use super::page_model::scroll_page;
use super::row::{choice_row, field_row, font_choices, theme_choices, theme_label};
use super::*;

pub(in super::super) fn appearance(
    cx: &mut Context<Desk>,
    fonts: &[String],
    bare: bool,
) -> gpui::AnyElement {
    let names = theme_choices();
    let font_names = font_choices(fonts);
    let theme = theme_label();
    let ui_font = SharedString::from(prefs::current().font_family.clone());
    let mono_font = SharedString::from(prefs::current().mono_font_family.clone());
    let size = SharedString::from(prefs::current().text_size.as_str());
    let desk = cx.entity();
    let reset_desk = desk.clone();
    let body = div()
        .flex()
        .flex_col()
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "Theme",
                sentence: "Colors come from the theme file.",
                id: "settings-theme",
                options: names,
                current: theme,
                scrollable: true,
            },
            {
                let desk = desk.clone();
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.theme = value.to_string());
                    apply_window(cx, &desk);
                }
            },
        ))
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "UI font",
                sentence: "Font for chat, menus, and labels. Theme default uses the theme file.",
                id: "settings-ui-font",
                options: font_names.clone(),
                current: ui_font,
                scrollable: true,
            },
            {
                let desk = desk.clone();
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.font_family = value.to_string());
                    apply_window(cx, &desk);
                }
            },
        ))
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "Mono font",
                sentence: "Font for code, the editor, and the terminal. Theme default uses the theme file.",
                id: "settings-mono-font",
                options: font_names,
                current: mono_font,
                scrollable: true,
            },
            {
                let desk = desk.clone();
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.mono_font_family = value.to_string());
                    apply_window(cx, &desk);
                }
            },
        ))
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "Text size",
                sentence: "Medium matches the size in the theme file.",
                id: "settings-text-size",
                options: vec![
                    ("small".into(), "Small".into()),
                    ("medium".into(), "Medium".into()),
                    ("large".into(), "Large".into()),
                ],
                current: size,
                scrollable: false,
            },
            {
                let desk = desk;
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.text_size = TextSize::parse(value.as_ref()));
                    apply_window(cx, &desk);
                }
            },
        ));
    if bare {
        return body.into_any_element();
    }
    scroll_page(
        cx,
        "Appearance",
        appearance_dirty(),
        move |_, cx| {
            prefs::update(|prefs| {
                prefs.theme = crate::theme::DARK_NAME.to_string();
                prefs.font_family.clear();
                prefs.mono_font_family.clear();
                prefs.text_size = TextSize::Medium;
            });
            apply_window(cx, &reset_desk);
        },
        body,
    )
    .into_any_element()
}

pub(in super::super) fn voice_device_choices(
    devices: &[String],
    current: &str,
) -> Vec<(SharedString, SharedString)> {
    let mut items = vec![(SharedString::from(""), SharedString::from("System default"))];
    for name in devices {
        items.push((
            SharedString::from(name.clone()),
            SharedString::from(name.clone()),
        ));
    }
    let current = current.trim();
    if !current.is_empty() && !devices.iter().any(|name| name == current) {
        items.push((
            SharedString::from(current.to_string()),
            SharedString::from(format!("{current} (unavailable)")),
        ));
    }
    items
}

pub(super) fn voice_dirty() -> bool {
    !prefs::current().voice_device.is_empty()
}

pub(in super::super) fn voice(
    cx: &mut Context<Desk>,
    devices: &[String],
    loading: bool,
    bare: bool,
) -> gpui::AnyElement {
    let current = prefs::current().voice_device;
    let options = voice_device_choices(devices, &current);
    let desk = cx.entity();
    let reset_desk = desk.clone();
    let refresh_desk = desk.clone();
    let device_note = if loading {
        "Scanning input devices..."
    } else if devices.is_empty() {
        "No microphone input devices were detected."
    } else {
        "Scan again after connecting or removing a microphone."
    };
    let refresh_label = if loading { "Scanning..." } else { "Refresh" };
    let body = div()
        .flex()
        .flex_col()
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "Microphone",
                sentence: "Input device for composer voice recording. System default uses the host default.",
                id: "settings-voice-device",
                options,
                current: SharedString::from(current),
                scrollable: true,
            },
            move |value, _, cx| {
                prefs::update(|prefs| prefs.voice_device = value.to_string());
                desk.update(cx, |_, cx| cx.notify());
            },
        ))
        .child(field_row(
            cx,
            "Input devices",
            device_note,
            button("settings-voice-refresh")
                .label(refresh_label)
                .outline()
                .small()
                .disabled(loading)
                .on_click(move |_, _, cx| {
                    refresh_desk.update(cx, |desk, cx| {
                        desk.refresh_voice_devices(cx);
                    });
                }),
        ))
        .child(
            div()
                .pt_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Voice transcription uses the SuperGlue gateway or an OpenAI, Groq, or xAI key from the environment or ~/.mancer/credentials."),
        );
    if bare {
        return body.into_any_element();
    }
    scroll_page(
        cx,
        "Voice",
        voice_dirty(),
        move |_, cx| {
            prefs::update(|prefs| prefs.voice_device.clear());
            reset_desk.update(cx, |_, cx| cx.notify());
        },
        body,
    )
    .into_any_element()
}

pub(super) const ASK_CHOICES: &[(&str, &str)] = &[
    ("everything", "Everything"),
    ("files", "File changes"),
    ("network", "Network"),
    ("files_and_network", "Files and network"),
    ("allow_all", "Allow all"),
];

/// The open rule editor on the Rules page.
pub(in super::super) struct RulePane {
    pub(in super::super) rules: Vec<PromptRule>,
    pub(in super::super) loaded: bool,
    pub(in super::super) error: String,
    pub(in super::super) open: bool,
    pub(in super::super) mode: RuleApply,
    pub(in super::super) origin: String,
    pub(in super::super) editable: bool,
    pub(in super::super) id: Entity<InputState>,
    pub(in super::super) extra: Entity<InputState>,
    pub(in super::super) body: Entity<TextareaState>,
}

impl RulePane {
    pub(in super::super) fn new(window: &mut Window, cx: &mut Context<Desk>) -> Self {
        Self {
            rules: Vec::new(),
            loaded: false,
            error: String::new(),
            open: false,
            mode: RuleApply::Always,
            origin: String::new(),
            editable: true,
            id: cx.new(|cx| InputState::new(window, cx).placeholder("name")),
            extra: cx.new(|cx| InputState::new(window, cx).placeholder("description or paths")),
            body: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 8)
                    .placeholder("Rule text")
            }),
        }
    }
}

pub(super) const RULE_CHOICES: &[(&str, &str)] = &[
    ("always", "Always apply"),
    ("choice", "LLM choice"),
    ("paths", "Paths"),
];

pub(super) fn rule_mode_button(
    cx: &mut Context<Desk>,
    mode: RuleApply,
) -> impl gpui::IntoElement + use<> {
    let current = SharedString::from(mode.as_str());
    let label = SharedString::from(rule_mode_label(mode));
    let options = RULE_CHOICES
        .iter()
        .map(|(value, label)| (SharedString::from(*value), SharedString::from(*label)))
        .collect::<Vec<_>>();
    let desk = cx.entity();
    div()
        .id("settings-rule-mode-wrap")
        .debug_selector(|| "settings-rule-mode".to_string())
        .child(
            button("settings-rule-mode")
                .label(label)
                .dropdown_caret(true)
                .outline()
                .small()
                .accessibility_label(format!("Mode: {}", rule_mode_label(mode)))
                .dropdown_menu_with_anchor(gpui::Anchor::TopLeft, move |menu, _, _| {
                    let desk = desk.clone();
                    menu_rows(
                        menu,
                        &options,
                        current.as_ref(),
                        false,
                        move |value, _, cx| {
                            let Some(mode) = RuleApply::parse(value.as_ref()) else {
                                return;
                            };
                            desk.update(cx, |desk, cx| {
                                desk.rule_pane.mode = mode;
                                cx.notify();
                            });
                        },
                    )
                }),
        )
}

pub(super) fn rule_mode_label(mode: RuleApply) -> &'static str {
    match mode {
        RuleApply::Always => "Always apply",
        RuleApply::Choice => "LLM choice",
        RuleApply::Paths => "Paths",
    }
}

pub(super) struct ChoiceSpec {
    pub(super) title: &'static str,
    pub(super) sentence: &'static str,
    pub(super) id: &'static str,
    pub(super) options: Vec<(SharedString, SharedString)>,
    pub(super) current: SharedString,
    pub(super) scrollable: bool,
}

pub(super) fn appearance_dirty() -> bool {
    let prefs = prefs::current();
    let theme = crate::theme::catalog().resolve(&prefs.theme).name.clone();
    theme != crate::theme::DARK_NAME
        || !prefs.font_family.is_empty()
        || !prefs.mono_font_family.is_empty()
        || prefs.text_size != TextSize::Medium
}
