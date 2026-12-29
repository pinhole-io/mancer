use std::collections::BTreeMap;

use mancer_protocol::ContextUsage;

use super::{
    ContextLevel, cache_hit_line, compatible_models, context_meter_display, folder_label,
    format_tokens_compact, format_tokens_exact, listed_models, menu_hits, menu_models,
    model_settings_rows, models_for_picker, selected_model_chip_label, shown_levels,
};

mod composer_tests;

#[test]
fn a_selected_openrouter_model_hides_the_provider_prefix() {
    assert_eq!(
        selected_model_chip_label("openrouter:deepseek/deepseek-v4.1-flash-1214"),
        "deepseek/deepseek-v4.1-flash-1214"
    );
    assert_eq!(
        selected_model_chip_label("openai:gpt-6-luna"),
        "openai:gpt-6-luna"
    );
    assert_eq!(selected_model_chip_label("openrouter:"), "openrouter:");
}

#[test]
fn a_menu_search_keeps_matching_names() {
    let names = vec![
        "openrouter:deepseek/deepseek-v4.1-flash".to_string(),
        "typesafe:jev-latest".to_string(),
    ];
    let hits = menu_hits(&names, "Jev");
    assert_eq!(hits, vec!["typesafe:jev-latest".to_string()]);
    assert_eq!(menu_hits(&names, "  ").len(), 2);
}

#[test]
fn a_reasoning_level_hides_models_that_reject_it() {
    let models = vec![
        "openai:gpt-6-luna".to_string(),
        "openai:gpt-5.4".to_string(),
    ];
    let mut catalog = BTreeMap::new();
    catalog.insert("openai:gpt-6-luna".to_string(), vec!["none".to_string()]);
    catalog.insert(
        "openai:gpt-5.4".to_string(),
        vec!["none".to_string(), "high".to_string()],
    );
    assert_eq!(
        compatible_models(&models, &catalog, "high"),
        vec!["openai:gpt-5.4".to_string()]
    );
    assert_eq!(compatible_models(&models, &catalog, "none"), models);
    assert_eq!(compatible_models(&models, &catalog, ""), models);
    let menu = menu_models("openai:gpt-6-luna", &models, &catalog, "high");
    assert_eq!(menu, vec!["openai:gpt-5.4".to_string()]);
}

#[test]
fn an_agent_picker_keeps_its_own_models() {
    let models = vec![
        "claude-sonnet-4-6".to_string(),
        "openai:gpt-5.4".to_string(),
    ];
    let allow = vec!["openai:gpt-5.4".to_string()];
    assert_eq!(models_for_picker(&models, &allow, true), models);
    assert_eq!(
        models_for_picker(&models, &allow, false),
        vec!["openai:gpt-5.4".to_string()]
    );
}

#[test]
fn an_empty_allowlist_keeps_every_model() {
    let models = vec![
        "openai:gpt-6-luna".to_string(),
        "openai:gpt-5.4".to_string(),
    ];
    assert_eq!(listed_models(&models, &[]), models);
}

#[test]
fn an_allowlist_keeps_catalog_order() {
    let models = vec![
        "openai:gpt-6-luna".to_string(),
        "openai:gpt-5.4".to_string(),
        "openai:gpt-5.5".to_string(),
    ];
    let allow = vec!["openai:gpt-5.5".to_string(), "openai:gpt-5.4".to_string()];
    assert_eq!(
        listed_models(&models, &allow),
        vec!["openai:gpt-5.4".to_string(), "openai:gpt-5.5".to_string()]
    );
}

#[test]
fn an_allowlist_still_respects_the_thinking_table() {
    let models = vec![
        "openai:gpt-6-luna".to_string(),
        "openai:gpt-5.4".to_string(),
    ];
    let mut catalog = BTreeMap::new();
    catalog.insert("openai:gpt-6-luna".to_string(), vec!["none".to_string()]);
    catalog.insert(
        "openai:gpt-5.4".to_string(),
        vec!["none".to_string(), "high".to_string()],
    );
    let allow = vec![
        "openai:gpt-6-luna".to_string(),
        "openai:gpt-5.4".to_string(),
    ];
    let listed = listed_models(&models, &allow);
    assert_eq!(
        menu_models("openai:gpt-6-luna", &listed, &catalog, "high"),
        vec!["openai:gpt-5.4".to_string()]
    );
    let only_gpt54 = listed_models(&models, &["openai:gpt-5.4".to_string()]);
    assert_eq!(
        menu_models("openai:gpt-6-luna", &only_gpt54, &catalog, "none"),
        models
    );
}

#[test]
fn settings_rows_keep_a_saved_id_that_left_the_catalog() {
    let thread = vec!["openai:gpt-5.4".to_string()];
    let bots = vec!["openai:gpt-5.4".to_string(), "openai:gpt-5.5".to_string()];
    let allow = vec![
        "openai:gpt-6-luna".to_string(),
        "openai:gpt-5.5".to_string(),
    ];
    assert_eq!(
        model_settings_rows(&thread, &bots, &allow),
        vec![
            "openai:gpt-6-luna".to_string(),
            "openai:gpt-5.4".to_string(),
            "openai:gpt-5.5".to_string(),
        ]
    );
}

#[test]
fn fallback_levels_include_none() {
    let fallback = shown_levels(&[]);
    assert_eq!(fallback.first().map(String::as_str), Some("none"));
    assert_eq!(fallback.len(), 7);
}

#[test]
fn a_folder_chip_uses_the_directory_name() {
    assert_eq!(folder_label(""), "folder");
    assert_eq!(folder_label("/home/nick/Projects/root"), "root");
}

#[test]
fn context_meter_formats_percent_remaining_levels_and_tooltip() {
    assert!(
        context_meter_display(ContextUsage {
            used: 100,
            size: 0,
            ..Default::default()
        })
        .is_none()
    );

    let normal = context_meter_display(ContextUsage {
        used: 68_000,
        size: 200_000,
        ..Default::default()
    });
    assert!(normal.is_some());
    if let Some(meter) = normal {
        assert_eq!(meter.percent, 34);
        assert_eq!(meter.level, ContextLevel::Normal);
        assert_eq!(meter.label.as_ref(), "34% · 132k left");
        assert_eq!(
            meter.tooltip.as_ref(),
            "Context: 68,000 / 200,000 tokens (34% full, 132,000 left)"
        );
    }

    let cached = context_meter_display(ContextUsage {
        used: 16_950,
        size: 1_000_000,
        prompt: Some(16_950),
        cached: Some(15_104),
    });
    assert_eq!(
        cached.as_ref().map(|meter| meter.tooltip.as_ref()),
        Some(
            "Context: 16,950 / 1,000,000 tokens (2% full, 983,050 left). Cache hit: 89% (15,104 / 16,950 prompt tokens)"
        )
    );
    assert!(
        cache_hit_line(ContextUsage {
            used: 16_950,
            size: 1_000_000,
            prompt: Some(16_950),
            cached: None,
        })
        .is_none()
    );
    assert_eq!(
        cache_hit_line(ContextUsage {
            used: 1_000,
            size: 200_000,
            prompt: Some(1_000),
            cached: Some(0),
        })
        .as_deref(),
        Some("Cache hit: 0% (0 / 1,000 prompt tokens)")
    );

    let warning = context_meter_display(ContextUsage {
        used: 150_000,
        size: 200_000,
        ..Default::default()
    });
    assert_eq!(
        warning
            .as_ref()
            .map(|m| (m.percent, m.level, m.label.as_ref())),
        Some((75, ContextLevel::Warning, "75% · 50k left"))
    );

    let danger = context_meter_display(ContextUsage {
        used: 185_000,
        size: 200_000,
        ..Default::default()
    });
    assert_eq!(
        danger
            .as_ref()
            .map(|m| (m.percent, m.level, m.label.as_ref())),
        Some((93, ContextLevel::Danger, "93% · 15k left"))
    );

    let full = context_meter_display(ContextUsage {
        used: 210_000,
        size: 200_000,
        ..Default::default()
    });
    assert_eq!(
        full.as_ref()
            .map(|m| (m.percent, m.level, m.label.as_ref(), m.fill_ratio)),
        Some((100, ContextLevel::Danger, "100% · 0 left", 1.0))
    );
}

#[test]
fn token_formatters_handle_compact_and_exact_ranges() {
    assert_eq!(format_tokens_compact(0), "0");
    assert_eq!(format_tokens_compact(950), "950");
    assert_eq!(format_tokens_compact(1_000), "1k");
    assert_eq!(format_tokens_compact(1_500), "1.5k");
    assert_eq!(format_tokens_compact(9_950), "10k");
    assert_eq!(format_tokens_compact(132_000), "132k");
    assert_eq!(format_tokens_compact(999_500), "1M");
    assert_eq!(format_tokens_compact(1_250_000), "1.3M");
    assert_eq!(format_tokens_compact(2_000_000), "2M");
    assert_eq!(format_tokens_exact(0), "0");
    assert_eq!(format_tokens_exact(950), "950");
    assert_eq!(format_tokens_exact(68_000), "68,000");
    assert_eq!(format_tokens_exact(1_250_000), "1,250,000");
}

#[gpui::test]
fn composer_toolbar_never_overlaps_context_meter_at_default_or_narrow_width(
    cx: &mut gpui::TestAppContext,
) {
    use crate::session::Link;
    use gpui::{Context, Entity, Render, ScrollHandle, SharedString, Window, div, prelude::*, px};
    use mancer_protocol::ContextUsage;

    struct ComposerProbe {
        desk: Entity<crate::desk::Desk>,
        width: f32,
    }

    impl Render for ComposerProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let panel = self.desk.update(cx, |desk, cx| {
                let composer = desk.composer.clone();
                let model_combo = desk.model_combo.clone();
                let thinking_combo = desk.thinking_combo.clone();
                super::input_panel(
                    cx,
                    composer,
                    model_combo,
                    thinking_combo,
                    super::PanelState {
                        model: SharedString::from("openai:gpt-6.1-terra"),
                        thinking: SharedString::from("none"),
                        folder: Some(SharedString::from("project-root")),
                        folder_path: Some(SharedString::from("/tmp/project-root")),
                        can_pick_folder: true,
                        has_folder: true,
                        usage: Some(ContextUsage {
                            used: 0,
                            size: 128_000,
                            ..Default::default()
                        }),
                        ready: true,
                        running: true,
                        voice: super::super::voice::VoicePhase::Idle,
                        focused: true,
                        show_mentions: false,
                        paths: Vec::new(),
                        show_commands: false,
                        commands: Vec::new(),
                        suggest_index: 0,
                        suggest_lift: 0.0,
                        suggest_scroll: ScrollHandle::new(),
                    },
                )
                .into_any_element()
            });
            div().w(px(self.width)).p_2().child(panel)
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let (view, cx) = cx.add_window_view(|window, cx| {
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
        ComposerProbe {
            desk,
            width: super::THREAD_COLUMN_WIDTH,
        }
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let (Some(left), Some(right)) = (
        cx.debug_bounds("composer-left-tools"),
        cx.debug_bounds("composer-right-tools"),
    ) else {
        panic!("composer toolbar bounds missing at default width");
    };
    assert!(
        left.right() <= right.left(),
        "left {left:?} overlapped right {right:?} at default column width"
    );
    assert!(
        (left.origin.y - right.origin.y).abs() <= px(2.),
        "default width should stay on one row: left={left:?}, right={right:?}"
    );

    cx.update(|window, cx| {
        view.update(cx, |probe, cx| {
            probe.width = 440.;
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let (Some(narrow_left), Some(narrow_right)) = (
        cx.debug_bounds("composer-left-tools"),
        cx.debug_bounds("composer-right-tools"),
    ) else {
        panic!("composer toolbar bounds missing at narrow width");
    };
    let separated_horizontally = narrow_left.right() <= narrow_right.left();
    let separated_vertically = narrow_left.bottom() <= narrow_right.top();
    assert!(
        separated_horizontally || separated_vertically,
        "narrow toolbar overlapped: left={narrow_left:?}, right={narrow_right:?}"
    );
}
