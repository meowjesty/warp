//! ACP permission presentation backed by the shared live session broker.

use std::collections::HashMap;

use warp::tui_export::{
    AcpBackendPermissionId, AcpBackendPermissionOptionId, AcpBackendPermissionOptionKind,
    AcpBackendPermissionSnapshot, AcpBackendPermissionState, AcpSessionManager,
    AcpSessionManagerEvent, OptionRow, OptionSnapshot, OptionSourceStatus,
};
use warpui_core::elements::CrossAxisAlignment;
use warpui_core::elements::tui::{
    Modifier, TuiChildView, TuiContainer, TuiElement, TuiFlex, TuiText,
};
use warpui_core::{
    AppContext, Entity, EntityId, FocusContext, SingletonEntity, TuiView, ViewContext, ViewHandle,
};

use crate::option_selector::{OptionSelectorPage, TuiOptionSelector, TuiOptionSelectorEvent};
use crate::tui_builder::TuiUiBuilder;

pub(super) enum TuiAcpPermissionViewEvent {
    BlockingStateChanged,
    LayoutChanged,
}

pub(super) struct TuiAcpPermissionView {
    permission_id: AcpBackendPermissionId,
    selector: ViewHandle<TuiOptionSelector>,
    option_ids: HashMap<String, AcpBackendPermissionOptionId>,
}

impl TuiAcpPermissionView {
    pub(super) fn new(snapshot: AcpBackendPermissionSnapshot, ctx: &mut ViewContext<Self>) -> Self {
        let selector = ctx.add_typed_action_tui_view(TuiOptionSelector::new);
        let (rows, option_ids) = permission_option_rows(&snapshot);
        let selected_id = rows
            .iter()
            .find(|row| row.disabled_reason.is_none())
            .map(|row| row.id.clone());
        selector.update(ctx, |selector, ctx| {
            selector.set_page(
                OptionSelectorPage {
                    header: None,
                    snapshot: OptionSnapshot {
                        rows,
                        selected_id,
                        status: OptionSourceStatus::Ready,
                        footer: None,
                    },
                    searchable: false,
                    row_shortcuts: Default::default(),
                },
                ctx,
            );
        });
        ctx.subscribe_to_view(&selector, |view, _, event, ctx| {
            view.handle_selector_event(event, ctx);
        });
        let manager = AcpSessionManager::handle(ctx);
        ctx.subscribe_to_model(&manager, |view, _, event, ctx| {
            let AcpSessionManagerEvent::PermissionChanged(permission_id) = event else {
                return;
            };
            if *permission_id == view.permission_id {
                ctx.emit(TuiAcpPermissionViewEvent::BlockingStateChanged);
                ctx.emit(TuiAcpPermissionViewEvent::LayoutChanged);
                ctx.notify();
            }
        });

        Self {
            permission_id: snapshot.id,
            selector,
            option_ids,
        }
    }

    pub(super) fn permission_id(&self) -> AcpBackendPermissionId {
        self.permission_id
    }

    pub(super) fn matches(&self, permission_id: AcpBackendPermissionId) -> bool {
        self.permission_id == permission_id
    }

    pub(super) fn is_active(&self, app: &AppContext) -> bool {
        self.snapshot(app)
            .is_some_and(|snapshot| matches!(snapshot.state, AcpBackendPermissionState::Pending))
    }

    pub(super) fn focus(&self, ctx: &mut ViewContext<Self>) {
        ctx.focus(&self.selector);
    }

    fn snapshot(&self, app: &AppContext) -> Option<AcpBackendPermissionSnapshot> {
        AcpSessionManager::as_ref(app)
            .permission(self.permission_id)
            .cloned()
    }

    fn handle_selector_event(
        &mut self,
        event: &TuiOptionSelectorEvent,
        ctx: &mut ViewContext<Self>,
    ) {
        match event {
            TuiOptionSelectorEvent::Confirmed { id } => {
                let Some(option_id) = self.option_ids.get(id).copied() else {
                    return;
                };
                AcpSessionManager::handle(ctx).update(ctx, |manager, ctx| {
                    manager.respond_to_permission(self.permission_id, option_id, ctx);
                });
            }
            TuiOptionSelectorEvent::Dismissed => {
                AcpSessionManager::handle(ctx).update(ctx, |manager, ctx| {
                    manager.cancel_permission(self.permission_id, ctx);
                });
            }
            TuiOptionSelectorEvent::LayoutInvalidated
            | TuiOptionSelectorEvent::RowsReordered { .. }
            | TuiOptionSelectorEvent::CustomTextSubmitted { .. }
            | TuiOptionSelectorEvent::CustomTextCleared
            | TuiOptionSelectorEvent::CustomTextOpened
            | TuiOptionSelectorEvent::CustomTextClosed
            | TuiOptionSelectorEvent::RetryRequested => {
                ctx.emit(TuiAcpPermissionViewEvent::LayoutChanged);
                ctx.notify();
            }
        }
    }

    fn render_pending(
        &self,
        snapshot: &AcpBackendPermissionSnapshot,
        app: &AppContext,
    ) -> Box<dyn TuiElement> {
        let builder = TuiUiBuilder::from_app(app);
        let header = TuiContainer::new(
            TuiText::from_spans([
                ("■ ".to_owned(), builder.attention_glyph_style()),
                (
                    format!("Allow Codex to {}?", snapshot.title),
                    builder.primary_text_style().add_modifier(Modifier::BOLD),
                ),
            ])
            .truncate()
            .finish(),
        )
        .with_background(builder.permission_header_background())
        .with_padding_x(1)
        .finish();
        let body = TuiContainer::new(TuiChildView::new(&self.selector).finish())
            .with_background(builder.permission_surface_background())
            .with_padding_x(3)
            .with_padding_y(1)
            .finish();
        let footer = TuiContainer::new(
            TuiText::from_spans([
                ("Esc".to_owned(), builder.primary_text_style()),
                (" to cancel  ".to_owned(), builder.muted_text_style()),
                ("Enter".to_owned(), builder.primary_text_style()),
                (" to select".to_owned(), builder.muted_text_style()),
            ])
            .truncate()
            .finish(),
        )
        .with_padding_top(1)
        .finish();
        TuiFlex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .child(header)
            .child(body)
            .child(footer)
            .finish()
    }

    fn render_resolved(
        &self,
        snapshot: &AcpBackendPermissionSnapshot,
        app: &AppContext,
    ) -> Box<dyn TuiElement> {
        let builder = TuiUiBuilder::from_app(app);
        let (glyph, label, style) = match &snapshot.state {
            AcpBackendPermissionState::Allowed { option_name } => (
                "✓",
                format!("{} — {option_name}", snapshot.title),
                builder.success_glyph_style(),
            ),
            AcpBackendPermissionState::Denied { option_name } => (
                "×",
                format!("{} — {option_name}", snapshot.title),
                builder.error_text_style(),
            ),
            AcpBackendPermissionState::Cancelled => (
                "○",
                format!("{} — cancelled", snapshot.title),
                builder.muted_text_style(),
            ),
            AcpBackendPermissionState::Pending => return self.render_pending(snapshot, app),
        };
        TuiText::from_spans([
            (format!("{glyph} "), style),
            (label, builder.muted_text_style()),
        ])
        .truncate()
        .finish()
    }
}

fn permission_option_rows(
    snapshot: &AcpBackendPermissionSnapshot,
) -> (
    Vec<OptionRow>,
    HashMap<String, AcpBackendPermissionOptionId>,
) {
    let mut option_ids = HashMap::new();
    let rows = snapshot
        .options
        .iter()
        .enumerate()
        .map(|(index, option)| {
            let row_id = index.to_string();
            option_ids.insert(row_id.clone(), option.id);
            OptionRow {
                id: row_id,
                label: option.name.clone(),
                harness: None,
                badge: None,
                disabled_reason: matches!(option.kind, AcpBackendPermissionOptionKind::Unknown)
                    .then(|| "Unsupported permission option".to_owned()),
            }
        })
        .collect();
    (rows, option_ids)
}

impl Entity for TuiAcpPermissionView {
    type Event = TuiAcpPermissionViewEvent;
}

#[cfg(test)]
#[path = "tui_acp_permission_view_tests.rs"]
mod tests;

impl TuiView for TuiAcpPermissionView {
    fn ui_name() -> &'static str {
        "TuiAcpPermissionView"
    }

    fn child_view_ids(&self, _app: &AppContext) -> Vec<EntityId> {
        vec![self.selector.id()]
    }

    fn on_focus(&mut self, focus_ctx: &FocusContext, ctx: &mut ViewContext<Self>) {
        if focus_ctx.is_self_focused() && self.is_active(ctx) {
            self.focus(ctx);
        }
    }

    fn render(&self, app: &AppContext) -> Box<dyn TuiElement> {
        let Some(snapshot) = self.snapshot(app) else {
            return TuiText::new("Permission request expired").finish();
        };
        match snapshot.state {
            AcpBackendPermissionState::Pending => self.render_pending(&snapshot, app),
            AcpBackendPermissionState::Allowed { .. }
            | AcpBackendPermissionState::Denied { .. }
            | AcpBackendPermissionState::Cancelled => self.render_resolved(&snapshot, app),
        }
    }
}
