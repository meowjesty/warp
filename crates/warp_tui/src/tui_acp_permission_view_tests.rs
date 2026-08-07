use warp::tui_export::{
    AIConversationId, AcpBackendPermissionId, AcpBackendPermissionOption,
    AcpBackendPermissionOptionId, AcpBackendPermissionOptionKind, AcpBackendPermissionSnapshot,
    AcpBackendPermissionState, Appearance, OptionSnapshot, OptionSourceStatus,
};
use warpui::AddWindowOptions;
use warpui::platform::WindowStyle;
use warpui_core::elements::tui::{TuiBufferExt, TuiRect};
use warpui_core::presenter::tui::TuiPresenter;
use warpui_core::{App, TuiView as _, WindowInvalidation};

use super::{TuiAcpPermissionView, permission_option_rows};
use crate::option_selector::{OptionSelectorPage, TuiOptionSelector};
use crate::test_fixtures::TestHostView;

#[test]
fn adapter_option_labels_remain_ordered_and_unknown_kinds_are_disabled() {
    let (snapshot, allow_id, unknown_id) = permission_snapshot();
    let (rows, option_ids) = permission_option_rows(&snapshot);

    assert_eq!(
        rows.iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        vec!["Allow once", "Future policy"]
    );
    assert_eq!(rows[0].disabled_reason, None);
    assert_eq!(
        rows[1].disabled_reason.as_deref(),
        Some("Unsupported permission option")
    );
    assert_eq!(option_ids.get("0"), Some(&allow_id));
    assert_eq!(option_ids.get("1"), Some(&unknown_id));
}

#[test]
fn pending_permission_card_renders_exact_adapter_options_and_controls() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|_| Appearance::mock());
        let (snapshot, _, _) = permission_snapshot();
        let (rows, option_ids) = permission_option_rows(&snapshot);
        let selector = app.update(|ctx| {
            let (window_id, _) = ctx.add_tui_window(
                AddWindowOptions {
                    window_style: WindowStyle::NotStealFocus,
                    ..Default::default()
                },
                |_| TestHostView,
            );
            let selector = ctx.add_typed_action_tui_view(window_id, TuiOptionSelector::new);
            selector.update(ctx, |selector, ctx| {
                selector.set_page(
                    OptionSelectorPage {
                        header: None,
                        snapshot: OptionSnapshot {
                            rows,
                            selected_id: Some("0".to_owned()),
                            status: OptionSourceStatus::Ready,
                            footer: None,
                        },
                        searchable: false,
                        row_shortcuts: Default::default(),
                    },
                    ctx,
                );
            });
            selector
        });
        let view = TuiAcpPermissionView {
            permission_id: snapshot.id,
            selector,
            option_ids,
        };

        let mut presenter = TuiPresenter::new();
        app.update(|ctx| {
            let mut invalidation = WindowInvalidation::default();
            invalidation.updated.insert(view.selector.id());
            invalidation
                .updated
                .extend(view.selector.as_ref(ctx).child_view_ids(ctx));
            presenter.invalidate(&invalidation, ctx, view.selector.window_id(ctx));
            let lines = presenter
                .present_element(
                    view.render_pending(&snapshot, ctx),
                    TuiRect::new(0, 0, 60, 10),
                    ctx,
                )
                .buffer
                .to_lines()
                .into_iter()
                .map(|line| line.trim_end().to_owned())
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>();

            assert_eq!(
                lines,
                vec![
                    " ■ Allow Codex to Run fixture?",
                    "   (1) Allow once",
                    "   (2) Future policy — Unsupported permission option",
                    "Esc to cancel  Enter to select",
                ]
            );
        });
    });
}

#[test]
fn resolved_permission_states_render_semantic_allowed_denied_and_cancelled_rows() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|_| Appearance::mock());
        let (mut snapshot, _, _) = permission_snapshot();
        let selector = app.update(|ctx| {
            let (window_id, _) = ctx.add_tui_window(
                AddWindowOptions {
                    window_style: WindowStyle::NotStealFocus,
                    ..Default::default()
                },
                |_| TestHostView,
            );
            ctx.add_typed_action_tui_view(window_id, TuiOptionSelector::new)
        });
        let view = TuiAcpPermissionView {
            permission_id: snapshot.id,
            selector,
            option_ids: Default::default(),
        };

        app.read(|ctx| {
            let cases = [
                (
                    AcpBackendPermissionState::Allowed {
                        option_name: "Allow once".to_owned(),
                    },
                    "✓ Run fixture — Allow once",
                ),
                (
                    AcpBackendPermissionState::Denied {
                        option_name: "Deny once".to_owned(),
                    },
                    "× Run fixture — Deny once",
                ),
                (
                    AcpBackendPermissionState::Cancelled,
                    "○ Run fixture — cancelled",
                ),
            ];
            for (state, expected) in cases {
                snapshot.state = state;
                let lines = TuiPresenter::new()
                    .present_element(
                        view.render_resolved(&snapshot, ctx),
                        TuiRect::new(0, 0, 60, 1),
                        ctx,
                    )
                    .buffer
                    .to_lines()
                    .into_iter()
                    .map(|line| line.trim_end().to_owned())
                    .collect::<Vec<_>>();
                assert_eq!(lines, vec![expected.to_owned()]);
            }
        });
    });
}

fn permission_snapshot() -> (
    AcpBackendPermissionSnapshot,
    AcpBackendPermissionOptionId,
    AcpBackendPermissionOptionId,
) {
    let allow_id = AcpBackendPermissionOptionId::new_for_test(0);
    let unknown_id = AcpBackendPermissionOptionId::new_for_test(1);
    (
        AcpBackendPermissionSnapshot {
            id: AcpBackendPermissionId::new_for_test(7),
            conversation_id: AIConversationId::new(),
            tool_message_id: "local-acp:tool:test".to_owned(),
            title: "Run fixture".to_owned(),
            options: vec![
                AcpBackendPermissionOption {
                    id: allow_id,
                    name: "Allow once".to_owned(),
                    kind: AcpBackendPermissionOptionKind::AllowOnce,
                },
                AcpBackendPermissionOption {
                    id: unknown_id,
                    name: "Future policy".to_owned(),
                    kind: AcpBackendPermissionOptionKind::Unknown,
                },
            ],
            state: AcpBackendPermissionState::Pending,
        },
        allow_id,
        unknown_id,
    )
}
