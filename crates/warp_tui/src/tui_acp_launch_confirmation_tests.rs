use warp::editor::CodeEditorModel;
use warp::tui_export::AcpAgentConfig;
use warp_editor::model::CoreEditorModel;
use warpui_core::elements::tui::{TuiBufferExt, TuiRect};
use warpui_core::presenter::tui::TuiPresenter;
use warpui_core::{App, AppContext, ModelHandle};

use super::TuiAcpLaunchConfirmationModel;
use crate::inline_menu::render_inline_menu;
use crate::input_suggestions_mode::{TuiInputSuggestionsMode, TuiInputSuggestionsModeModel};
use crate::tui_builder::TuiUiBuilder;

fn add_model(
    ctx: &mut AppContext,
) -> (
    ModelHandle<TuiInputSuggestionsModeModel>,
    ModelHandle<TuiAcpLaunchConfirmationModel>,
) {
    ctx.add_singleton_model(|_| warp::appearance::Appearance::mock());
    let suggestions_mode = ctx.add_model(|_| TuiInputSuggestionsModeModel::new());
    let confirmation =
        ctx.add_model(|ctx| TuiAcpLaunchConfirmationModel::new(suggestions_mode.clone(), ctx));
    (suggestions_mode, confirmation)
}

fn ready_config(args: Vec<String>) -> AcpAgentConfig {
    let mut config = AcpAgentConfig::codex();
    config.executable = std::env::current_exe().expect("resolve current test executable");
    config.args = args;
    config
}

fn rendered_lines(
    snapshot: &crate::inline_menu::TuiInlineMenuSnapshot,
    ctx: &AppContext,
) -> Vec<String> {
    let height = u16::try_from(snapshot.rows.len() + 1).expect("small confirmation snapshot");
    let mut presenter = TuiPresenter::new();
    presenter
        .present_element(
            render_inline_menu(snapshot, &TuiUiBuilder::from_app(ctx)),
            TuiRect::new(0, 0, 200, height),
            ctx,
        )
        .buffer
        .to_lines()
        .into_iter()
        .map(|line| line.trim_end().to_owned())
        .collect()
}

#[test]
fn ready_snapshot_shows_exact_executable_resolution_auth_and_launch() {
    App::test((), |mut app| async move {
        let config = ready_config(Vec::new());
        let executable = config.executable.to_string_lossy().into_owned();
        let confirmation = app.update(|ctx| {
            let (_, confirmation) = add_model(ctx);
            assert!(confirmation.update(ctx, |model, ctx| model.open(&config, ctx)));
            confirmation
        });

        app.read(|ctx| {
            let snapshot = confirmation
                .as_ref(ctx)
                .snapshot(ctx)
                .expect("confirmation is open");
            assert_eq!(snapshot.selected_index, Some(5));
            assert_eq!(
                rendered_lines(&snapshot, ctx),
                vec![
                    "Confirm Codex launch".to_owned(),
                    format!("Executable  {executable}"),
                    "Arguments  None".to_owned(),
                    "Readiness  Ready".to_owned(),
                    format!("Resolved path  {executable}"),
                    "Authentication  codex login".to_owned(),
                    "Launch Codex".to_owned(),
                ]
            );
            let launch = snapshot.rows.last().expect("launch row");
            assert_eq!(launch.title, "Launch Codex");
            assert!(launch.is_selectable);
        });
    });
}

#[test]
fn missing_executable_snapshot_shows_install_guidance_without_launch() {
    App::test((), |mut app| async move {
        let tempdir = tempfile::tempdir().expect("create temporary directory");
        let missing = tempdir.path().join("missing-codex-acp");
        let mut config = AcpAgentConfig::codex();
        config.executable = missing.clone();
        let confirmation = app.update(|ctx| {
            let (_, confirmation) = add_model(ctx);
            assert!(confirmation.update(ctx, |model, ctx| model.open(&config, ctx)));
            confirmation
        });

        app.read(|ctx| {
            let snapshot = confirmation
                .as_ref(ctx)
                .snapshot(ctx)
                .expect("confirmation is open");
            assert_eq!(snapshot.selected_index, None);
            assert!(snapshot.rows.iter().all(|row| !row.is_selectable));
            assert!(snapshot.rows.iter().all(|row| row.title != "Launch Codex"));
            assert_eq!(
                rendered_lines(&snapshot, ctx),
                vec![
                    "Confirm Codex launch".to_owned(),
                    format!("Executable  {}", missing.to_string_lossy()),
                    "Arguments  None".to_owned(),
                    "Readiness  Missing executable".to_owned(),
                    "Resolved path  None".to_owned(),
                    "Install  npm install -g @agentclientprotocol/codex-acp".to_owned(),
                    "Authentication  codex login".to_owned(),
                ]
            );
        });
    });
}

#[test]
fn arguments_are_preserved_as_separate_ordered_rows() {
    App::test((), |mut app| async move {
        let config = ready_config(vec![
            "--model".to_owned(),
            "gpt-5 codex".to_owned(),
            "--empty=".to_owned(),
        ]);
        let confirmation = app.update(|ctx| {
            let (_, confirmation) = add_model(ctx);
            assert!(confirmation.update(ctx, |model, ctx| model.open(&config, ctx)));
            confirmation
        });

        app.read(|ctx| {
            let snapshot = confirmation
                .as_ref(ctx)
                .snapshot(ctx)
                .expect("confirmation is open");
            let argument_rows = snapshot
                .rows
                .iter()
                .filter(|row| row.title.starts_with("Argument "))
                .map(|row| (row.title.as_str(), row.description.as_deref()))
                .collect::<Vec<_>>();
            assert_eq!(
                argument_rows,
                vec![
                    ("Argument 1", Some("--model")),
                    ("Argument 2", Some("gpt-5 codex")),
                    ("Argument 3", Some("--empty=")),
                ]
            );
            assert!(snapshot.rows.iter().all(|row| row.title != "Arguments"));
        });
    });
}

#[test]
fn accepting_ready_returns_the_exact_reviewed_fingerprint() {
    App::test((), |mut app| async move {
        let config = ready_config(vec!["--model".to_owned(), "gpt-5".to_owned()]);
        let fingerprint = config.launch_fingerprint();
        app.update(|ctx| {
            let (_, confirmation) = add_model(ctx);
            assert!(confirmation.update(ctx, |model, ctx| model.open(&config, ctx)));

            assert_eq!(
                confirmation.as_ref(ctx).accept_selected(ctx),
                Some(fingerprint)
            );
        });
    });
}

#[test]
fn accepting_missing_executable_is_refused() {
    App::test((), |mut app| async move {
        let tempdir = tempfile::tempdir().expect("create temporary directory");
        let mut config = AcpAgentConfig::codex();
        config.executable = tempdir.path().join("missing-codex-acp");
        app.update(|ctx| {
            let (_, confirmation) = add_model(ctx);
            assert!(confirmation.update(ctx, |model, ctx| model.open(&config, ctx)));

            assert_eq!(confirmation.as_ref(ctx).accept_selected(ctx), None);
            assert!(
                !confirmation.update(ctx, |model, ctx| { model.select_at_snapshot_index(0, ctx) })
            );
        });
    });
}

#[test]
fn opening_and_dismissing_are_independent_of_the_editor_draft() {
    App::test((), |mut app| async move {
        let config = ready_config(Vec::new());
        app.update(|ctx| {
            let (suggestions_mode, confirmation) = add_model(ctx);
            let editor = ctx.add_model(|ctx| CodeEditorModel::new_tui(80, ctx));
            editor.update(ctx, |editor, ctx| {
                editor.user_insert("keep this draft", ctx)
            });

            confirmation.update(ctx, |model, ctx| {
                assert!(model.open(&config, ctx));
                model.dismiss(ctx);
            });

            assert_eq!(
                suggestions_mode.as_ref(ctx).mode(),
                TuiInputSuggestionsMode::Closed
            );
            assert!(confirmation.as_ref(ctx).snapshot(ctx).is_none());
            assert_eq!(
                editor
                    .as_ref(ctx)
                    .content()
                    .as_ref(ctx)
                    .text()
                    .into_string(),
                "keep this draft"
            );
        });
    });
}
