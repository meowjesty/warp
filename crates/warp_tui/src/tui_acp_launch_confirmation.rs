//! Explicit launch confirmation for the local Codex ACP adapter.

use warp::tui_export::{AcpAgentConfig, AcpExecutableReadiness, executable_readiness};
use warpui_core::{AppContext, Entity, ModelContext, ModelHandle};

use crate::inline_menu::{
    MAX_INLINE_MENU_ROWS, TuiInlineMenuHeader, TuiInlineMenuListState, TuiInlineMenuRow,
    TuiInlineMenuRowStyle, TuiInlineMenuSnapshot, result_row_capacity,
};
use crate::input_suggestions_mode::{
    TuiInputSuggestionsMode, TuiInputSuggestionsModeEvent, TuiInputSuggestionsModeModel,
};

const MAX_VISIBLE_ROWS: usize = result_row_capacity(MAX_INLINE_MENU_ROWS, true, false);
const INSTALL_COMMAND: &str = "npm install -g @agentclientprotocol/codex-acp";
const AUTH_COMMAND: &str = "codex login";

#[derive(Debug, Clone)]
enum TuiAcpLaunchConfirmationRow {
    Detail { label: String, value: String },
    Launch,
}

impl TuiAcpLaunchConfirmationRow {
    fn is_selectable(&self) -> bool {
        match self {
            Self::Detail { .. } => false,
            Self::Launch => true,
        }
    }

    fn snapshot(&self) -> TuiInlineMenuRow {
        let (title, description, is_selectable) = match self {
            Self::Detail { label, value } => (label.clone(), Some(value.clone()), false),
            Self::Launch => ("Launch Codex".to_owned(), None, true),
        };
        TuiInlineMenuRow {
            title,
            prefix: None,
            description,
            state_suffix: None,
            is_selectable,
            style: TuiInlineMenuRowStyle::Default,
        }
    }
}

#[derive(Debug, Clone, Default)]
enum TuiAcpLaunchConfirmationState {
    #[default]
    Closed,
    Open {
        fingerprint: String,
        readiness: AcpExecutableReadiness,
        list: TuiInlineMenuListState<TuiAcpLaunchConfirmationRow>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TuiAcpLaunchConfirmationEvent;

/// Retains the reviewed ACP launch configuration without owning or mutating the input editor.
pub(crate) struct TuiAcpLaunchConfirmationModel {
    suggestions_mode: ModelHandle<TuiInputSuggestionsModeModel>,
    state: TuiAcpLaunchConfirmationState,
}

impl TuiAcpLaunchConfirmationModel {
    pub(crate) fn new(
        suggestions_mode: ModelHandle<TuiInputSuggestionsModeModel>,
        ctx: &mut ModelContext<Self>,
    ) -> Self {
        ctx.subscribe_to_model(
            &suggestions_mode,
            |model, _, event: &TuiInputSuggestionsModeEvent, ctx| {
                if event.mode != TuiInputSuggestionsMode::AcpLaunchConfirmation
                    && matches!(model.state, TuiAcpLaunchConfirmationState::Open { .. })
                {
                    model.state = TuiAcpLaunchConfirmationState::Closed;
                    ctx.emit(TuiAcpLaunchConfirmationEvent);
                }
            },
        );
        Self {
            suggestions_mode,
            state: TuiAcpLaunchConfirmationState::Closed,
        }
    }

    fn has_open_state(&self) -> bool {
        matches!(self.state, TuiAcpLaunchConfirmationState::Open { .. })
    }

    pub(crate) fn is_open(&self, ctx: &AppContext) -> bool {
        self.has_open_state()
            && self.suggestions_mode.as_ref(ctx).mode()
                == TuiInputSuggestionsMode::AcpLaunchConfirmation
    }

    /// Opens a review of exactly this executable, ordered argument list, and fingerprint.
    pub(crate) fn open(&mut self, config: &AcpAgentConfig, ctx: &mut ModelContext<Self>) -> bool {
        let did_open = self.suggestions_mode.update(ctx, |mode, ctx| {
            mode.try_open(TuiInputSuggestionsMode::AcpLaunchConfirmation, ctx)
        });
        if !did_open {
            return false;
        }

        let readiness = executable_readiness(&config.executable);
        let rows = confirmation_rows(config, &readiness);
        let preferred_index = rows
            .iter()
            .position(TuiAcpLaunchConfirmationRow::is_selectable);
        let mut list = TuiInlineMenuListState::default();
        list.replace_rows(
            rows,
            false,
            preferred_index,
            MAX_VISIBLE_ROWS,
            TuiAcpLaunchConfirmationRow::is_selectable,
        );
        self.state = TuiAcpLaunchConfirmationState::Open {
            fingerprint: config.launch_fingerprint(),
            readiness,
            list,
        };
        ctx.emit(TuiAcpLaunchConfirmationEvent);
        true
    }

    pub(crate) fn dismiss(&mut self, ctx: &mut ModelContext<Self>) {
        if !self.has_open_state() {
            return;
        }
        self.state = TuiAcpLaunchConfirmationState::Closed;
        self.suggestions_mode.update(ctx, |mode, ctx| {
            mode.close_if_active(TuiInputSuggestionsMode::AcpLaunchConfirmation, ctx);
        });
        ctx.emit(TuiAcpLaunchConfirmationEvent);
    }

    pub(crate) fn select_previous(&mut self, ctx: &mut ModelContext<Self>) {
        let TuiAcpLaunchConfirmationState::Open { list, .. } = &mut self.state else {
            return;
        };
        list.select_previous(MAX_VISIBLE_ROWS, TuiAcpLaunchConfirmationRow::is_selectable);
        ctx.emit(TuiAcpLaunchConfirmationEvent);
    }

    pub(crate) fn select_next(&mut self, ctx: &mut ModelContext<Self>) {
        let TuiAcpLaunchConfirmationState::Open { list, .. } = &mut self.state else {
            return;
        };
        list.select_next(MAX_VISIBLE_ROWS, TuiAcpLaunchConfirmationRow::is_selectable);
        ctx.emit(TuiAcpLaunchConfirmationEvent);
    }

    pub(crate) fn select_at_snapshot_index(
        &mut self,
        index: usize,
        ctx: &mut ModelContext<Self>,
    ) -> bool {
        let TuiAcpLaunchConfirmationState::Open { list, .. } = &mut self.state else {
            return false;
        };
        let selected = list.select_absolute(
            index,
            MAX_VISIBLE_ROWS,
            TuiAcpLaunchConfirmationRow::is_selectable,
        );
        if selected {
            ctx.emit(TuiAcpLaunchConfirmationEvent);
        }
        selected
    }

    pub(crate) fn scroll_by_delta(&mut self, delta: isize, ctx: &mut ModelContext<Self>) {
        let TuiAcpLaunchConfirmationState::Open { list, .. } = &mut self.state else {
            return;
        };
        list.scroll_by(delta, MAX_VISIBLE_ROWS);
        ctx.emit(TuiAcpLaunchConfirmationEvent);
    }

    /// Returns the exact reviewed fingerprint only for a selected, ready launch action.
    pub(crate) fn accept_selected(&self, ctx: &AppContext) -> Option<String> {
        if !self.is_open(ctx) {
            return None;
        }
        let TuiAcpLaunchConfirmationState::Open {
            fingerprint,
            readiness,
            list,
        } = &self.state
        else {
            return None;
        };
        match readiness {
            AcpExecutableReadiness::Ready { .. }
                if matches!(
                    list.selected_row(),
                    Some(TuiAcpLaunchConfirmationRow::Launch)
                ) =>
            {
                Some(fingerprint.clone())
            }
            AcpExecutableReadiness::Ready { .. } | AcpExecutableReadiness::NotFound => None,
        }
    }

    pub(crate) fn snapshot(&self, ctx: &AppContext) -> Option<TuiInlineMenuSnapshot> {
        if !self.is_open(ctx) {
            return None;
        }
        let TuiAcpLaunchConfirmationState::Open { list, .. } = &self.state else {
            return None;
        };
        Some(TuiInlineMenuSnapshot {
            header: Some(TuiInlineMenuHeader {
                title: Some("Confirm Codex launch".to_owned()),
                tabs: Vec::new(),
            }),
            rows: list
                .rows()
                .iter()
                .map(TuiAcpLaunchConfirmationRow::snapshot)
                .collect(),
            selected_index: list.selected_index(),
            scroll_offset: list.scroll_offset(),
            scroll_anchor: list.scroll_anchor(),
            max_visible_rows: MAX_VISIBLE_ROWS,
            status: None,
        })
    }
}

fn confirmation_rows(
    config: &AcpAgentConfig,
    readiness: &AcpExecutableReadiness,
) -> Vec<TuiAcpLaunchConfirmationRow> {
    let mut rows = vec![detail_row(
        "Executable",
        config.executable.to_string_lossy().into_owned(),
    )];
    if config.args.is_empty() {
        rows.push(detail_row("Arguments", "None"));
    } else {
        rows.extend(
            config
                .args
                .iter()
                .enumerate()
                .map(|(index, argument)| detail_row(format!("Argument {}", index + 1), argument)),
        );
    }

    match readiness {
        AcpExecutableReadiness::Ready { resolved_path } => {
            rows.push(detail_row("Readiness", "Ready"));
            rows.push(detail_row(
                "Resolved path",
                resolved_path.to_string_lossy().into_owned(),
            ));
        }
        AcpExecutableReadiness::NotFound => {
            rows.push(detail_row("Readiness", "Missing executable"));
            rows.push(detail_row("Resolved path", "None"));
            rows.push(detail_row("Install", INSTALL_COMMAND));
        }
    }
    rows.push(detail_row("Authentication", AUTH_COMMAND));
    if matches!(readiness, AcpExecutableReadiness::Ready { .. }) {
        rows.push(TuiAcpLaunchConfirmationRow::Launch);
    }
    rows
}

fn detail_row(label: impl Into<String>, value: impl Into<String>) -> TuiAcpLaunchConfirmationRow {
    TuiAcpLaunchConfirmationRow::Detail {
        label: label.into(),
        value: value.into(),
    }
}

impl Entity for TuiAcpLaunchConfirmationModel {
    type Event = TuiAcpLaunchConfirmationEvent;
}

#[cfg(test)]
#[path = "tui_acp_launch_confirmation_tests.rs"]
mod tests;
