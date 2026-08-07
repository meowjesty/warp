use warp::editor::CodeEditorModel;
use warp::tui_export::{
    AcpAgentConfig, AgentBackend, AgentBackendAvailability, AgentBackendSelectionModel,
    BackendUnavailableReason, BlocklistAIHistoryModel, register_tui_input_mode_test_settings,
};
use warp_core::semantic_selection::SemanticSelection;
use warp_editor::model::CoreEditorModel;
use warpui_core::elements::tui::{TuiBufferExt, TuiRect};
use warpui_core::presenter::tui::TuiPresenter;
use warpui_core::{App, AppContext, EntityId, ModelHandle, SingletonEntity};

use super::{TuiBackendMenuModel, backend_row, effective_backend};
use crate::inline_menu::{TuiInlineMenu, TuiInlineMenuAccepted, render_inline_menu};
use crate::input_suggestions_mode::TuiInputSuggestionsModeModel;
use crate::tui_builder::TuiUiBuilder;

fn add_backend_models(
    ctx: &mut AppContext,
    terminal_surface_id: EntityId,
) -> (
    ModelHandle<TuiInputSuggestionsModeModel>,
    ModelHandle<TuiBackendMenuModel>,
) {
    register_tui_input_mode_test_settings(ctx);
    ctx.add_singleton_model(|_| warp::appearance::Appearance::mock());
    ctx.add_singleton_model(|_| SemanticSelection::mock(true, ""));
    ctx.add_singleton_model(|_| BlocklistAIHistoryModel::default());
    ctx.add_singleton_model(AgentBackendSelectionModel::new);
    let suggestions_mode = ctx.add_model(|_| TuiInputSuggestionsModeModel::new());
    let menu = ctx.add_model(|ctx| {
        TuiBackendMenuModel::new(suggestions_mode.clone(), terminal_surface_id, ctx)
    });
    (suggestions_mode, menu)
}

#[test]
fn snapshot_uses_static_backend_rows_and_semantic_inline_menu_rendering() {
    App::test((), |mut app| async move {
        let menu = app.update(|ctx| {
            let (_, menu) = add_backend_models(ctx, EntityId::new());
            AgentBackendSelectionModel::handle(ctx).update(ctx, |selection, ctx| {
                selection.set_selected(AgentBackend::WarpHosted, ctx);
            });
            menu.update(ctx, |menu, ctx| menu.open(ctx));
            menu
        });

        app.read(|ctx| {
            let snapshot = menu.as_ref(ctx).snapshot(ctx).expect("menu is open");
            assert_eq!(
                snapshot
                    .rows
                    .iter()
                    .map(|row| row.title.as_str())
                    .collect::<Vec<_>>(),
                vec!["Codex (local ACP)", "Warp Agent"]
            );
            assert_eq!(snapshot.rows[1].description, None);
            assert!(snapshot.rows[1].is_selectable);
            assert_eq!(snapshot.selected_index, Some(1));

            let mut presenter = TuiPresenter::new();
            let frame = presenter.present_element(
                render_inline_menu(&snapshot, &TuiUiBuilder::from_app(ctx)),
                TuiRect::new(0, 0, 50, 3),
                ctx,
            );
            assert_eq!(
                frame
                    .buffer
                    .to_lines()
                    .into_iter()
                    .map(|line| line.trim_end().to_owned())
                    .collect::<Vec<_>>(),
                vec!["Agent backend", "Codex (local ACP)", "Warp Agent"]
            );
        });
    });
}

#[test]
fn logged_out_hosted_backend_is_selectable_with_sign_in_description() {
    let row = backend_row(
        AgentBackend::WarpHosted,
        "Warp Agent",
        AgentBackendAvailability::RequiresWarpLogin,
    );

    assert!(row.is_selectable);
    assert_eq!(row.description, Some("sign in required"));
}

#[test]
fn unsupported_local_backend_is_disabled() {
    let row = backend_row(
        AgentBackend::Acp(AcpAgentConfig::codex().id),
        "Codex (local ACP)",
        AgentBackendAvailability::Unavailable(BackendUnavailableReason::LocalProcessesUnsupported),
    );

    assert!(!row.is_selectable);
    assert_eq!(row.description, Some("unsupported on this platform"));
}

#[test]
fn active_conversation_backend_wins_over_the_new_conversation_selection() {
    App::test((), |mut app| async move {
        let terminal_surface_id = EntityId::new();
        app.update(|ctx| {
            let (_, menu) = add_backend_models(ctx, terminal_surface_id);
            let codex = AgentBackend::Acp(AcpAgentConfig::codex().id);
            AgentBackendSelectionModel::handle(ctx).update(ctx, |selection, ctx| {
                selection.set_selected(codex.clone(), ctx);
            });
            BlocklistAIHistoryModel::handle(ctx).update(ctx, |history, ctx| {
                let conversation_id =
                    history.start_new_conversation(terminal_surface_id, false, false, false, ctx);
                history.set_active_conversation_id(conversation_id, terminal_surface_id, ctx);
            });
            AgentBackendSelectionModel::handle(ctx).update(ctx, |selection, ctx| {
                selection.set_selected(AgentBackend::WarpHosted, ctx);
            });

            assert_eq!(effective_backend(terminal_surface_id, ctx), codex);
            menu.update(ctx, |menu, ctx| menu.open(ctx));
            let expected_index =
                if codex.availability(ctx) == AgentBackendAvailability::LocalAvailable {
                    0
                } else {
                    1
                };
            assert_eq!(
                menu.as_ref(ctx)
                    .snapshot(ctx)
                    .expect("menu is open")
                    .selected_index,
                Some(expected_index)
            );
        });
    });
}

#[test]
fn opening_and_dismissing_preserve_the_input_draft() {
    App::test((), |mut app| async move {
        app.update(|ctx| {
            let (_, menu) = add_backend_models(ctx, EntityId::new());
            let editor = ctx.add_model(|ctx| CodeEditorModel::new_tui(80, ctx));
            editor.update(ctx, |editor, ctx| {
                editor.user_insert("keep this draft", ctx)
            });

            menu.update(ctx, |menu, ctx| {
                menu.open(ctx);
                menu.dismiss(ctx);
            });

            let editor = editor.as_ref(ctx);
            assert_eq!(
                editor.content().as_ref(ctx).text().into_string(),
                "keep this draft"
            );
        });
    });
}

#[test]
fn inline_menu_acceptance_contains_the_selected_backend() {
    App::test((), |mut app| async move {
        app.update(|ctx| {
            let (_, menu) = add_backend_models(ctx, EntityId::new());
            AgentBackendSelectionModel::handle(ctx).update(ctx, |selection, ctx| {
                selection.set_selected(AgentBackend::WarpHosted, ctx);
            });
            menu.update(ctx, |menu, ctx| menu.open(ctx));
            let inline_menu = TuiInlineMenu::new(menu);

            assert!(matches!(
                inline_menu.accept(ctx),
                Some(TuiInlineMenuAccepted::Backend(AgentBackend::WarpHosted))
            ));
        });
    });
}
