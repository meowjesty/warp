use ai::LLMProvider;
use ai::api_keys::ApiKeyManager;
use warp::tui_export::{
    AcpSessionConfigSelectOption, Appearance, register_tui_session_view_test_singletons,
};
use warp_core::features::FeatureFlag;
use warp_core::semantic_selection::SemanticSelection;
use warpui::SingletonEntity as _;
use warpui_core::elements::tui::{TuiBufferExt, TuiRect};
use warpui_core::presenter::tui::TuiPresenter;
use warpui_core::{App, AppContext};

use super::*;
use crate::inline_menu::render_inline_menu;
use crate::tui_builder::TuiUiBuilder;

fn row(id: &str, is_selectable: bool, is_key_connected: bool) -> TuiModelMenuRow {
    TuiModelMenuRow::Hosted {
        id: id.into(),
        title: id.to_owned(),
        is_selectable,
        is_key_connected,
    }
}

fn list(
    rows: Vec<TuiModelMenuRow>,
    preferred_index: Option<usize>,
) -> TuiInlineMenuListState<TuiModelMenuRow> {
    let mut list = TuiInlineMenuListState::default();
    list.replace_rows(
        rows,
        false,
        preferred_index,
        MAX_VISIBLE_ROWS,
        TuiModelMenuRow::is_selectable,
    );
    list
}

fn select_option(
    value: &str,
    name: &str,
    description: Option<&str>,
) -> AcpSessionConfigSelectOption {
    AcpSessionConfigSelectOption {
        value: value.to_owned(),
        name: name.to_owned(),
        description: description.map(str::to_owned),
    }
}

fn config_option(
    id: &str,
    name: &str,
    description: Option<&str>,
    category: Option<AcpSessionConfigOptionCategory>,
    kind: AcpSessionConfigOptionKind,
) -> AcpSessionConfigOption {
    AcpSessionConfigOption {
        id: id.to_owned(),
        name: name.to_owned(),
        description: description.map(str::to_owned),
        category,
        kind,
    }
}

fn rendered_lines(snapshot: &TuiInlineMenuSnapshot, ctx: &AppContext, height: u16) -> Vec<String> {
    let mut presenter = TuiPresenter::new();
    presenter
        .present_element(
            render_inline_menu(snapshot, &TuiUiBuilder::from_app(ctx)),
            TuiRect::new(0, 0, 64, height),
            ctx,
        )
        .buffer
        .to_lines()
        .into_iter()
        .map(|line| line.trim_end().to_owned())
        .collect()
}

#[test]
fn empty_query_prefers_active_model_and_filtered_query_prefers_best_match() {
    let rows = vec![
        row("auto", true, false),
        row("gpt-4", true, false),
        row("gpt-5", true, false),
    ];

    assert_eq!(
        preferred_selection_index(&rows, &LLMId::from("gpt-4"), true),
        Some(1)
    );
    assert_eq!(
        preferred_selection_index(&rows, &LLMId::from("gpt-4"), false),
        Some(2)
    );
}

#[test]
fn model_selection_skips_disabled_rows() {
    let rows = vec![
        row("auto", true, false),
        row("gpt-5", true, false),
        row("disabled", false, false),
    ];

    assert_eq!(
        preferred_selection_index(&rows, &LLMId::from("disabled"), true),
        Some(1)
    );
    assert_eq!(
        preferred_selection_index(&rows, &LLMId::from("auto"), false),
        Some(1)
    );
}

#[test]
fn hosted_snapshot_and_rendering_remain_unchanged() {
    App::test((), |app| async move {
        app.add_singleton_model(|_| Appearance::mock());
        app.add_singleton_model(|_| SemanticSelection::mock(true, ""));
        app.read(|ctx| {
            let list = list(
                vec![row("auto", true, false), row("gpt-5", true, true)],
                Some(1),
            );
            let snapshot = open_menu_snapshot(&TuiModelMenuBackend::Hosted, &list);

            assert_eq!(
                snapshot
                    .header
                    .as_ref()
                    .and_then(|header| header.title.as_deref()),
                Some("Models")
            );
            assert_eq!(
                snapshot
                    .rows
                    .iter()
                    .map(|row| row.title.as_str())
                    .collect::<Vec<_>>(),
                vec!["auto", "gpt-5"]
            );
            assert_eq!(
                snapshot.rows[1].state_suffix.as_deref(),
                Some("(key connected)")
            );
            assert_eq!(snapshot.selected_index, Some(1));
            assert_eq!(snapshot.status, None);
            assert_eq!(
                rendered_lines(&snapshot, ctx, 3),
                vec!["Models", "auto", "gpt-5 (key connected)"]
            );
        });
    });
}

#[test]
fn acp_select_and_boolean_options_render_and_keep_exact_values() {
    App::test((), |app| async move {
        app.add_singleton_model(|_| Appearance::mock());
        app.add_singleton_model(|_| SemanticSelection::mock(true, ""));
        app.read(|ctx| {
            let conversation_id = AIConversationId::new();
            let options = vec![
                config_option(
                    "model",
                    "Model",
                    None,
                    Some(AcpSessionConfigOptionCategory::Model),
                    AcpSessionConfigOptionKind::Select {
                        current_value: "gpt-5".to_owned(),
                        options: vec![
                            select_option("gpt-5", "GPT-5", None),
                            select_option("gpt-5-mini", "GPT-5 mini", None),
                        ],
                    },
                ),
                config_option(
                    "reasoning",
                    "Reasoning summaries",
                    None,
                    Some(AcpSessionConfigOptionCategory::ThoughtLevel),
                    AcpSessionConfigOptionKind::Boolean {
                        current_value: false,
                    },
                ),
            ];
            let (rows, preferred_index) = acp_rows(conversation_id, &options, "");

            assert_eq!(
                rows.iter()
                    .map(snapshot_row)
                    .map(|row| row.title)
                    .collect::<Vec<_>>(),
                vec![
                    "Model: Model",
                    "GPT-5",
                    "GPT-5 mini",
                    "Thought level: Reasoning summaries",
                    "Enabled",
                    "Disabled",
                ]
            );
            assert_eq!(preferred_index, Some(1));
            assert_eq!(
                rows[2].selection(),
                Some(TuiModelMenuSelection::Acp {
                    conversation_id,
                    config_id: "model".to_owned(),
                    value: AcpSessionConfigValue::Select("gpt-5-mini".to_owned()),
                })
            );
            assert_eq!(
                rows[5].selection(),
                Some(TuiModelMenuSelection::Acp {
                    conversation_id,
                    config_id: "reasoning".to_owned(),
                    value: AcpSessionConfigValue::Boolean(false),
                })
            );

            let backend = TuiModelMenuBackend::Acp {
                conversation_id,
                config_options: options,
            };
            let snapshot = open_menu_snapshot(&backend, &list(rows, preferred_index));
            assert_eq!(
                snapshot
                    .header
                    .as_ref()
                    .and_then(|header| header.title.as_deref()),
                Some("Codex settings")
            );
            assert_eq!(snapshot.rows[1].state_suffix.as_deref(), Some("(current)"));
            assert_eq!(snapshot.rows[5].state_suffix.as_deref(), Some("(current)"));
            let rendered = rendered_lines(&snapshot, ctx, 7);
            assert_eq!(rendered[0], "Codex settings");
            assert!(rendered.iter().any(|line| line == "Model: Model"));
            assert!(
                rendered
                    .iter()
                    .any(|line| line == "Thought level: Reasoning summaries")
            );
        });
    });
}

#[test]
fn unknown_and_safety_related_options_are_retained_but_not_rendered() {
    let conversation_id = AIConversationId::new();
    let options = vec![
        config_option(
            "sandbox",
            "Sandbox mode",
            None,
            Some(AcpSessionConfigOptionCategory::Mode),
            AcpSessionConfigOptionKind::Boolean {
                current_value: true,
            },
        ),
        config_option(
            "approval",
            "Approval policy",
            None,
            Some(AcpSessionConfigOptionCategory::ModelConfig),
            AcpSessionConfigOptionKind::Boolean {
                current_value: false,
            },
        ),
        config_option(
            "safety",
            "Safety controls",
            None,
            Some(AcpSessionConfigOptionCategory::Other("safety".to_owned())),
            AcpSessionConfigOptionKind::Select {
                current_value: "strict".to_owned(),
                options: vec![select_option("strict", "Strict", None)],
            },
        ),
        config_option(
            "future-category",
            "Future category",
            None,
            Some(AcpSessionConfigOptionCategory::Unknown),
            AcpSessionConfigOptionKind::Boolean {
                current_value: true,
            },
        ),
        config_option(
            "future-kind",
            "Future model kind",
            None,
            Some(AcpSessionConfigOptionCategory::Model),
            AcpSessionConfigOptionKind::Unknown,
        ),
    ];
    let (rows, preferred_index) = acp_rows(conversation_id, &options, "");
    let backend = TuiModelMenuBackend::Acp {
        conversation_id,
        config_options: options,
    };
    let snapshot = open_menu_snapshot(&backend, &list(rows, preferred_index));

    assert!(snapshot.rows.is_empty());
    assert_eq!(
        snapshot.status,
        Some(TuiInlineMenuStatus::Empty(
            "No model or thought level settings available".to_owned()
        ))
    );
    let TuiModelMenuBackend::Acp { config_options, .. } = backend else {
        panic!("expected ACP backend state");
    };
    assert_eq!(config_options.len(), 5);
}

#[test]
fn acp_pre_negotiation_snapshot_renders_first_prompt_status() {
    App::test((), |app| async move {
        app.add_singleton_model(|_| Appearance::mock());
        app.add_singleton_model(|_| SemanticSelection::mock(true, ""));
        app.read(|ctx| {
            let backend = TuiModelMenuBackend::Acp {
                conversation_id: AIConversationId::new(),
                config_options: Vec::new(),
            };
            let snapshot = open_menu_snapshot(&backend, &list(Vec::new(), None));

            assert!(snapshot.rows.is_empty());
            assert_eq!(
                snapshot.status,
                Some(TuiInlineMenuStatus::Empty(
                    "Codex settings are available after the first prompt".to_owned()
                ))
            );
            assert_eq!(
                rendered_lines(&snapshot, ctx, 2),
                vec![
                    "Codex settings",
                    "Codex settings are available after the first prompt",
                ]
            );
        });
    });
}

#[test]
fn snapshot_marks_only_key_connected_models() {
    let connected = snapshot_row(&row("gpt-5", true, true));
    assert_eq!(connected.state_suffix.as_deref(), Some("(key connected)"));

    let hosted = snapshot_row(&row("auto", true, false));
    assert_eq!(hosted.state_suffix, None);
}

#[test]
fn provider_key_controls_key_connected_callout() {
    App::test((), |mut app| async move {
        let _byok = FeatureFlag::SoloUserByok.override_enabled(true);
        register_tui_session_view_test_singletons(&mut app);
        let mut llm = app.read(|ctx| {
            LLMPreferences::as_ref(ctx)
                .get_active_base_model(ctx, None)
                .clone()
        });
        llm.provider = LLMProvider::OpenAI;

        ApiKeyManager::handle(&app)
            .update(&mut app, |manager, ctx| {
                manager.persist_provider_key(LLMProvider::OpenAI, Some("test-key".to_owned()), ctx)
            })
            .unwrap();
        let connected_row = app.read(|ctx| {
            let choice =
                query_model_picker_choices(LLMPreferences::as_ref(ctx), [&llm], "", ctx).remove(0);
            model_menu_row(choice, ctx)
        });
        assert_eq!(
            snapshot_row(&connected_row).state_suffix.as_deref(),
            Some("(key connected)")
        );

        ApiKeyManager::handle(&app)
            .update(&mut app, |manager, ctx| {
                manager.persist_provider_key(LLMProvider::OpenAI, None, ctx)
            })
            .unwrap();
        let disconnected_row = app.read(|ctx| {
            let choice =
                query_model_picker_choices(LLMPreferences::as_ref(ctx), [&llm], "", ctx).remove(0);
            model_menu_row(choice, ctx)
        });
        assert_eq!(snapshot_row(&disconnected_row).state_suffix, None);
    });
}
