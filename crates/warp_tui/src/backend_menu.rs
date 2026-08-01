//! Retained static backend picker for the TUI Agent composer.

use warp::tui_export::{
    AcpAgentConfig, AgentBackend, AgentBackendAvailability, AgentBackendSelectionModel,
    BackendUnavailableReason, BlocklistAIHistoryModel, PersistedAgentBackendIdentity,
};
use warpui_core::{AppContext, Entity, EntityId, ModelContext, ModelHandle, SingletonEntity};

use crate::inline_menu::{
    TuiInlineMenuHeader, TuiInlineMenuListState, TuiInlineMenuRow, TuiInlineMenuRowStyle,
    TuiInlineMenuSnapshot,
};
use crate::input_suggestions_mode::{
    TuiInputSuggestionsMode, TuiInputSuggestionsModeEvent, TuiInputSuggestionsModeModel,
};

const MAX_VISIBLE_ROWS: usize = 2;

#[derive(Debug, Clone)]
struct TuiBackendMenuRow {
    backend: AgentBackend,
    title: &'static str,
    description: Option<&'static str>,
    is_selectable: bool,
}

#[derive(Debug, Clone, Default)]
enum TuiBackendMenuState {
    #[default]
    Closed,
    Open {
        list: TuiInlineMenuListState<TuiBackendMenuRow>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TuiBackendMenuEvent;

/// Static backend choices and retained keyboard/mouse selection state.
pub(crate) struct TuiBackendMenuModel {
    suggestions_mode: ModelHandle<TuiInputSuggestionsModeModel>,
    terminal_surface_id: EntityId,
    state: TuiBackendMenuState,
}

impl TuiBackendMenuModel {
    pub(crate) fn new(
        suggestions_mode: ModelHandle<TuiInputSuggestionsModeModel>,
        terminal_surface_id: EntityId,
        ctx: &mut ModelContext<Self>,
    ) -> Self {
        ctx.subscribe_to_model(
            &suggestions_mode,
            |model, _, event: &TuiInputSuggestionsModeEvent, ctx| {
                if event.mode != TuiInputSuggestionsMode::BackendSelector
                    && matches!(model.state, TuiBackendMenuState::Open { .. })
                {
                    model.state = TuiBackendMenuState::Closed;
                    ctx.emit(TuiBackendMenuEvent);
                }
            },
        );
        Self {
            suggestions_mode,
            terminal_surface_id,
            state: TuiBackendMenuState::Closed,
        }
    }

    fn has_open_state(&self) -> bool {
        matches!(self.state, TuiBackendMenuState::Open { .. })
    }

    pub(crate) fn is_open(&self, ctx: &AppContext) -> bool {
        self.has_open_state()
            && self.suggestions_mode.as_ref(ctx).mode() == TuiInputSuggestionsMode::BackendSelector
    }

    pub(crate) fn open(&mut self, ctx: &mut ModelContext<Self>) {
        if self.has_open_state() {
            return;
        }
        let did_open = self.suggestions_mode.update(ctx, |mode, ctx| {
            mode.try_open(TuiInputSuggestionsMode::BackendSelector, ctx)
        });
        if !did_open {
            return;
        }

        let rows = backend_rows(ctx);
        let effective_backend = effective_backend(self.terminal_surface_id, ctx);
        let preferred_index = rows
            .iter()
            .position(|row| row.backend == effective_backend && row.is_selectable)
            .or_else(|| rows.iter().position(|row| row.is_selectable));
        let mut list = TuiInlineMenuListState::default();
        list.replace_rows(rows, false, preferred_index, MAX_VISIBLE_ROWS, |row| {
            row.is_selectable
        });
        self.state = TuiBackendMenuState::Open { list };
        ctx.emit(TuiBackendMenuEvent);
    }

    pub(crate) fn dismiss(&mut self, ctx: &mut ModelContext<Self>) {
        if !self.is_open(ctx) {
            return;
        }
        self.state = TuiBackendMenuState::Closed;
        self.suggestions_mode.update(ctx, |mode, ctx| {
            mode.close_if_active(TuiInputSuggestionsMode::BackendSelector, ctx);
        });
        ctx.emit(TuiBackendMenuEvent);
    }

    pub(crate) fn select_previous(&mut self, ctx: &mut ModelContext<Self>) {
        let TuiBackendMenuState::Open { list } = &mut self.state else {
            return;
        };
        list.select_previous(MAX_VISIBLE_ROWS, |row| row.is_selectable);
        ctx.emit(TuiBackendMenuEvent);
    }

    pub(crate) fn select_next(&mut self, ctx: &mut ModelContext<Self>) {
        let TuiBackendMenuState::Open { list } = &mut self.state else {
            return;
        };
        list.select_next(MAX_VISIBLE_ROWS, |row| row.is_selectable);
        ctx.emit(TuiBackendMenuEvent);
    }

    pub(crate) fn select_at_snapshot_index(
        &mut self,
        index: usize,
        ctx: &mut ModelContext<Self>,
    ) -> bool {
        let TuiBackendMenuState::Open { list } = &mut self.state else {
            return false;
        };
        let selected = list.select_absolute(index, MAX_VISIBLE_ROWS, |row| row.is_selectable);
        ctx.emit(TuiBackendMenuEvent);
        selected
    }

    pub(crate) fn accept_selected(&self, ctx: &AppContext) -> Option<AgentBackend> {
        if !self.is_open(ctx) {
            return None;
        }
        let TuiBackendMenuState::Open { list } = &self.state else {
            return None;
        };
        list.selected_row().map(|row| row.backend.clone())
    }

    pub(crate) fn snapshot(&self, ctx: &AppContext) -> Option<TuiInlineMenuSnapshot> {
        if !self.is_open(ctx) {
            return None;
        }
        let TuiBackendMenuState::Open { list } = &self.state else {
            return None;
        };
        Some(TuiInlineMenuSnapshot {
            header: Some(TuiInlineMenuHeader {
                title: Some("Agent backend".to_owned()),
                tabs: Vec::new(),
            }),
            rows: list.rows().iter().map(snapshot_row).collect(),
            selected_index: list.selected_index(),
            scroll_offset: list.scroll_offset(),
            scroll_anchor: list.scroll_anchor(),
            max_visible_rows: MAX_VISIBLE_ROWS,
            status: None,
        })
    }
}

fn effective_backend(terminal_surface_id: EntityId, ctx: &AppContext) -> AgentBackend {
    BlocklistAIHistoryModel::as_ref(ctx)
        .active_conversation(terminal_surface_id)
        .map(|conversation| match conversation.backend_identity() {
            PersistedAgentBackendIdentity::WarpHosted => AgentBackend::WarpHosted,
            PersistedAgentBackendIdentity::Acp { agent_id, .. } => {
                AgentBackend::Acp(agent_id.clone())
            }
        })
        .unwrap_or_else(|| AgentBackendSelectionModel::selected_or_default(ctx))
}

fn backend_rows(ctx: &AppContext) -> Vec<TuiBackendMenuRow> {
    [
        (
            AgentBackend::Acp(AcpAgentConfig::codex().id),
            "Codex (local ACP)",
        ),
        (AgentBackend::WarpHosted, "Warp Agent"),
    ]
    .into_iter()
    .map(|(backend, title)| {
        let availability = backend.availability(ctx);
        backend_row(backend, title, availability)
    })
    .collect()
}

fn backend_row(
    backend: AgentBackend,
    title: &'static str,
    availability: AgentBackendAvailability,
) -> TuiBackendMenuRow {
    let (description, is_selectable) = match availability {
        AgentBackendAvailability::LocalAvailable | AgentBackendAvailability::HostedAvailable => {
            (None, true)
        }
        AgentBackendAvailability::RequiresWarpLogin => (Some("sign in required"), true),
        AgentBackendAvailability::Unavailable(
            BackendUnavailableReason::LocalProcessesUnsupported,
        ) => (Some("unsupported on this platform"), false),
    };
    TuiBackendMenuRow {
        backend,
        title,
        description,
        is_selectable,
    }
}

fn snapshot_row(row: &TuiBackendMenuRow) -> TuiInlineMenuRow {
    TuiInlineMenuRow {
        title: row.title.to_owned(),
        prefix: None,
        description: row.description.map(str::to_owned),
        state_suffix: None,
        is_selectable: row.is_selectable,
        style: TuiInlineMenuRowStyle::Default,
    }
}

impl Entity for TuiBackendMenuModel {
    type Event = TuiBackendMenuEvent;
}

#[cfg(test)]
#[path = "backend_menu_tests.rs"]
mod tests;
