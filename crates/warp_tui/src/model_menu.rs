//! Searchable TUI model picker state.

use warp::editor::{CodeEditorModel, CodeEditorModelEvent};
use warp::tui_export::{
    AIConversationId, AcpSessionConfigOption, AcpSessionConfigOptionCategory,
    AcpSessionConfigOptionKind, AcpSessionConfigValue, AcpSessionManager, AcpSessionManagerEvent,
    BlocklistAIHistoryModel, LLMId, LLMPreferences, LLMPreferencesEvent, ModelPickerChoice,
    PersistedAgentBackendIdentity, query_model_picker_choices, should_show_key_icon_for_model,
};
use warp_editor::model::CoreEditorModel;
use warpui_core::{AppContext, Entity, EntityId, ModelContext, ModelHandle, SingletonEntity};

use crate::inline_menu::{
    MAX_INLINE_MENU_ROWS, TuiInlineMenuHeader, TuiInlineMenuListState, TuiInlineMenuRow,
    TuiInlineMenuRowStyle, TuiInlineMenuSnapshot, TuiInlineMenuStatus, result_row_capacity,
};
use crate::input_suggestions_mode::{TuiInputSuggestionsMode, TuiInputSuggestionsModeModel};

const MAX_VISIBLE_ROWS: usize = result_row_capacity(MAX_INLINE_MENU_ROWS, true, false);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiModelMenuSelection {
    Hosted(LLMId),
    Acp {
        conversation_id: AIConversationId,
        config_id: String,
        value: AcpSessionConfigValue,
    },
}

#[derive(Debug, Clone)]
enum TuiModelMenuRow {
    Hosted {
        id: LLMId,
        title: String,
        is_selectable: bool,
        is_key_connected: bool,
    },
    AcpCategory {
        title: String,
    },
    AcpValue {
        selection: TuiModelMenuSelection,
        title: String,
        description: Option<String>,
        is_current: bool,
    },
}

impl TuiModelMenuRow {
    fn is_selectable(&self) -> bool {
        match self {
            Self::Hosted { is_selectable, .. } => *is_selectable,
            Self::AcpCategory { .. } => false,
            Self::AcpValue { .. } => true,
        }
    }

    fn selection(&self) -> Option<TuiModelMenuSelection> {
        match self {
            Self::Hosted {
                id, is_selectable, ..
            } if *is_selectable => Some(TuiModelMenuSelection::Hosted(id.clone())),
            Self::Hosted { .. } | Self::AcpCategory { .. } => None,
            Self::AcpValue { selection, .. } => Some(selection.clone()),
        }
    }
}

#[derive(Debug, Clone)]
enum TuiModelMenuBackend {
    Hosted,
    Acp {
        conversation_id: AIConversationId,
        // Retain every advertised option so future categories and kinds are not
        // silently reinterpreted as sandbox or approval controls.
        config_options: Vec<AcpSessionConfigOption>,
    },
}

#[derive(Debug, Clone, Default)]
enum TuiModelMenuState {
    #[default]
    Closed,
    Open {
        backend: TuiModelMenuBackend,
        list: TuiInlineMenuListState<TuiModelMenuRow>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TuiModelMenuEvent;

pub(crate) struct TuiModelMenuModel {
    input_editor: ModelHandle<CodeEditorModel>,
    suggestions_mode: ModelHandle<TuiInputSuggestionsModeModel>,
    terminal_surface_id: EntityId,
    state: TuiModelMenuState,
}

impl TuiModelMenuModel {
    pub(crate) fn new(
        input_editor: ModelHandle<CodeEditorModel>,
        suggestions_mode: ModelHandle<TuiInputSuggestionsModeModel>,
        terminal_surface_id: EntityId,
        ctx: &mut ModelContext<Self>,
    ) -> Self {
        ctx.subscribe_to_model(&input_editor, |model, _, event, ctx| {
            if model.is_open(ctx) && matches!(event, CodeEditorModelEvent::ContentChanged { .. }) {
                model.refresh_rows(ctx);
            }
        });
        ctx.subscribe_to_model(&LLMPreferences::handle(ctx), |model, _, event, ctx| {
            if model.is_open(ctx)
                && matches!(
                    event,
                    LLMPreferencesEvent::UpdatedAvailableLLMs
                        | LLMPreferencesEvent::UpdatedActiveAgentModeLLM
                )
            {
                model.refresh_rows(ctx);
            }
        });
        ctx.subscribe_to_model(
            &BlocklistAIHistoryModel::handle(ctx),
            |model, _, event, ctx| {
                if model.is_open(ctx)
                    && event
                        .terminal_surface_id()
                        .is_none_or(|surface_id| surface_id == model.terminal_surface_id)
                {
                    model.refresh_rows(ctx);
                }
            },
        );
        if ctx.has_singleton_model::<AcpSessionManager>() {
            ctx.subscribe_to_model(&AcpSessionManager::handle(ctx), |model, _, event, ctx| {
                match event {
                    AcpSessionManagerEvent::ConfigOptionsChanged(conversation_id)
                        if model.is_open(ctx)
                            && active_acp_conversation_id(model.terminal_surface_id, ctx)
                                == Some(*conversation_id) =>
                    {
                        model.refresh_rows(ctx);
                    }
                    AcpSessionManagerEvent::PermissionChanged(_)
                    | AcpSessionManagerEvent::ConfigOptionsChanged(_)
                    | AcpSessionManagerEvent::AvailableCommandsChanged(_) => {}
                }
            });
        }
        Self {
            input_editor,
            suggestions_mode,
            terminal_surface_id,
            state: TuiModelMenuState::Closed,
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(
        input_editor: ModelHandle<CodeEditorModel>,
        suggestions_mode: ModelHandle<TuiInputSuggestionsModeModel>,
        rows: Vec<(LLMId, bool)>,
        selected_index: usize,
    ) -> Self {
        let mut list = TuiInlineMenuListState::default();
        list.replace_rows(
            rows.into_iter()
                .map(|(id, is_selectable)| TuiModelMenuRow::Hosted {
                    title: id.to_string(),
                    id,
                    is_selectable,
                    is_key_connected: false,
                })
                .collect(),
            false,
            Some(selected_index),
            MAX_VISIBLE_ROWS,
            TuiModelMenuRow::is_selectable,
        );
        Self {
            input_editor,
            suggestions_mode,
            terminal_surface_id: EntityId::new(),
            state: TuiModelMenuState::Open {
                backend: TuiModelMenuBackend::Hosted,
                list,
            },
        }
    }

    fn has_open_state(&self) -> bool {
        matches!(self.state, TuiModelMenuState::Open { .. })
    }

    pub(crate) fn is_open(&self, ctx: &AppContext) -> bool {
        self.has_open_state()
            && self.suggestions_mode.as_ref(ctx).mode() == TuiInputSuggestionsMode::ModelSelector
    }

    pub(crate) fn open(&mut self, ctx: &mut ModelContext<Self>) {
        if self.has_open_state() {
            return;
        }
        let did_open = self.suggestions_mode.update(ctx, |mode, ctx| {
            mode.try_open(TuiInputSuggestionsMode::ModelSelector, ctx)
        });
        if !did_open {
            return;
        }
        self.input_editor
            .update(ctx, |editor, ctx| editor.clear_buffer(ctx));
        self.state = TuiModelMenuState::Open {
            backend: model_menu_backend(self.terminal_surface_id, ctx),
            list: TuiInlineMenuListState::default(),
        };
        self.refresh_rows(ctx);
    }

    pub(crate) fn dismiss(&mut self, ctx: &mut ModelContext<Self>) {
        if !self.is_open(ctx) {
            return;
        }
        self.state = TuiModelMenuState::Closed;
        self.suggestions_mode.update(ctx, |mode, ctx| {
            mode.close_if_active(TuiInputSuggestionsMode::ModelSelector, ctx);
        });
        self.input_editor
            .update(ctx, |editor, ctx| editor.clear_buffer(ctx));
        ctx.emit(TuiModelMenuEvent);
    }

    pub(crate) fn select_previous(&mut self, ctx: &mut ModelContext<Self>) {
        let TuiModelMenuState::Open { list, .. } = &mut self.state else {
            return;
        };
        list.select_previous(MAX_VISIBLE_ROWS, TuiModelMenuRow::is_selectable);
        ctx.emit(TuiModelMenuEvent);
    }

    pub(crate) fn select_next(&mut self, ctx: &mut ModelContext<Self>) {
        let TuiModelMenuState::Open { list, .. } = &mut self.state else {
            return;
        };
        list.select_next(MAX_VISIBLE_ROWS, TuiModelMenuRow::is_selectable);
        ctx.emit(TuiModelMenuEvent);
    }

    /// Selects the row at absolute snapshot index `index` (for mouse click).
    /// Returns `true` when the row was actually selected, `false` when the
    /// index is out of bounds, the menu is not open, or the row is not
    /// selectable.
    pub(crate) fn select_at_snapshot_index(
        &mut self,
        index: usize,
        ctx: &mut ModelContext<Self>,
    ) -> bool {
        let TuiModelMenuState::Open { list, .. } = &mut self.state else {
            return false;
        };
        let selected =
            list.select_absolute(index, MAX_VISIBLE_ROWS, TuiModelMenuRow::is_selectable);
        ctx.emit(TuiModelMenuEvent);
        selected
    }

    /// Scrolls the viewport by `delta` rows without changing the selection.
    pub(crate) fn scroll_by_delta(&mut self, delta: isize, ctx: &mut ModelContext<Self>) {
        let TuiModelMenuState::Open { list, .. } = &mut self.state else {
            return;
        };
        list.scroll_by(delta, MAX_VISIBLE_ROWS);
        ctx.emit(TuiModelMenuEvent);
    }

    pub(crate) fn accept_selected(&self, ctx: &AppContext) -> Option<TuiModelMenuSelection> {
        if !self.is_open(ctx) {
            return None;
        }
        let TuiModelMenuState::Open { list, .. } = &self.state else {
            return None;
        };
        list.selected_row().and_then(TuiModelMenuRow::selection)
    }

    pub(crate) fn snapshot(&self, ctx: &AppContext) -> Option<TuiInlineMenuSnapshot> {
        if !self.is_open(ctx) {
            return None;
        }
        let TuiModelMenuState::Open { backend, list } = &self.state else {
            return None;
        };
        Some(open_menu_snapshot(backend, list))
    }

    fn refresh_rows(&mut self, ctx: &mut ModelContext<Self>) {
        if !self.is_open(ctx) {
            return;
        }
        let query = input_text(&self.input_editor, ctx);
        let backend = model_menu_backend(self.terminal_surface_id, ctx);
        let (rows, preferred_index) = match &backend {
            TuiModelMenuBackend::Hosted => hosted_rows(&query, ctx),
            TuiModelMenuBackend::Acp {
                conversation_id,
                config_options,
            } => acp_rows(*conversation_id, config_options, &query),
        };
        let TuiModelMenuState::Open {
            backend: open_backend,
            list,
        } = &mut self.state
        else {
            return;
        };
        *open_backend = backend;
        list.replace_rows(
            rows,
            false,
            preferred_index,
            MAX_VISIBLE_ROWS,
            TuiModelMenuRow::is_selectable,
        );
        ctx.emit(TuiModelMenuEvent);
    }
}

fn model_menu_backend(terminal_surface_id: EntityId, app: &AppContext) -> TuiModelMenuBackend {
    let Some(conversation) =
        BlocklistAIHistoryModel::as_ref(app).active_conversation(terminal_surface_id)
    else {
        return TuiModelMenuBackend::Hosted;
    };
    match conversation.backend_identity() {
        PersistedAgentBackendIdentity::WarpHosted => TuiModelMenuBackend::Hosted,
        PersistedAgentBackendIdentity::Acp { .. } => {
            let conversation_id = conversation.id();
            let config_options = if app.has_singleton_model::<AcpSessionManager>() {
                AcpSessionManager::as_ref(app)
                    .config_options(conversation_id)
                    .to_vec()
            } else {
                Vec::new()
            };
            TuiModelMenuBackend::Acp {
                conversation_id,
                config_options,
            }
        }
    }
}

fn active_acp_conversation_id(
    terminal_surface_id: EntityId,
    app: &AppContext,
) -> Option<AIConversationId> {
    let conversation =
        BlocklistAIHistoryModel::as_ref(app).active_conversation(terminal_surface_id)?;
    match conversation.backend_identity() {
        PersistedAgentBackendIdentity::WarpHosted => None,
        PersistedAgentBackendIdentity::Acp { .. } => Some(conversation.id()),
    }
}

fn hosted_rows(query: &str, app: &AppContext) -> (Vec<TuiModelMenuRow>, Option<usize>) {
    let preferences = LLMPreferences::as_ref(app);
    let active_id = preferences.get_active_base_model(app, None).id.clone();
    let rows = query_model_picker_choices(
        preferences,
        preferences.get_base_llm_choices_for_agent_mode(app),
        query,
        app,
    )
    .into_iter()
    .map(|choice| model_menu_row(choice, app))
    .collect::<Vec<_>>();
    let preferred_index = preferred_selection_index(&rows, &active_id, query.trim().is_empty());
    (rows, preferred_index)
}

fn model_menu_row(choice: ModelPickerChoice, app: &AppContext) -> TuiModelMenuRow {
    TuiModelMenuRow::Hosted {
        is_selectable: choice.is_selectable(),
        is_key_connected: should_show_key_icon_for_model(&choice.llm, app),
        id: choice.llm.id,
        title: choice.llm.display_name,
    }
}

fn acp_rows(
    conversation_id: AIConversationId,
    config_options: &[AcpSessionConfigOption],
    query: &str,
) -> (Vec<TuiModelMenuRow>, Option<usize>) {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for option in config_options {
        let Some(category) = acp_category_label(option.category.as_ref()) else {
            continue;
        };
        let mut value_rows = match &option.kind {
            AcpSessionConfigOptionKind::Select {
                current_value,
                options,
            } => options
                .iter()
                .filter(|value| acp_value_matches_query(category, option, &value.name, &query))
                .map(|value| TuiModelMenuRow::AcpValue {
                    selection: TuiModelMenuSelection::Acp {
                        conversation_id,
                        config_id: option.id.clone(),
                        value: AcpSessionConfigValue::Select(value.value.clone()),
                    },
                    title: value.name.clone(),
                    description: value
                        .description
                        .clone()
                        .or_else(|| option.description.clone()),
                    is_current: value.value == *current_value,
                })
                .collect::<Vec<_>>(),
            AcpSessionConfigOptionKind::Boolean { current_value } => {
                [("Enabled", true), ("Disabled", false)]
                    .into_iter()
                    .filter(|(label, _)| acp_value_matches_query(category, option, label, &query))
                    .map(|(label, value)| TuiModelMenuRow::AcpValue {
                        selection: TuiModelMenuSelection::Acp {
                            conversation_id,
                            config_id: option.id.clone(),
                            value: AcpSessionConfigValue::Boolean(value),
                        },
                        title: label.to_owned(),
                        description: option.description.clone(),
                        is_current: value == *current_value,
                    })
                    .collect()
            }
            AcpSessionConfigOptionKind::Unknown => Vec::new(),
        };
        if value_rows.is_empty() {
            continue;
        }
        rows.push(TuiModelMenuRow::AcpCategory {
            title: format!("{category}: {}", option.name),
        });
        rows.append(&mut value_rows);
    }
    let preferred_index = rows
        .iter()
        .position(|row| {
            matches!(
                row,
                TuiModelMenuRow::AcpValue {
                    is_current: true,
                    ..
                }
            )
        })
        .or_else(|| rows.iter().position(TuiModelMenuRow::is_selectable));
    (rows, preferred_index)
}

fn acp_category_label(category: Option<&AcpSessionConfigOptionCategory>) -> Option<&'static str> {
    match category {
        Some(AcpSessionConfigOptionCategory::Model) => Some("Model"),
        Some(AcpSessionConfigOptionCategory::ThoughtLevel) => Some("Thought level"),
        Some(AcpSessionConfigOptionCategory::Mode)
        | Some(AcpSessionConfigOptionCategory::ModelConfig)
        | Some(AcpSessionConfigOptionCategory::Other(_))
        | Some(AcpSessionConfigOptionCategory::Unknown)
        | None => None,
    }
}

fn acp_value_matches_query(
    category: &str,
    option: &AcpSessionConfigOption,
    value_name: &str,
    query: &str,
) -> bool {
    query.is_empty()
        || category.to_lowercase().contains(query)
        || option.name.to_lowercase().contains(query)
        || option
            .description
            .as_ref()
            .is_some_and(|description| description.to_lowercase().contains(query))
        || value_name.to_lowercase().contains(query)
}

fn open_menu_snapshot(
    backend: &TuiModelMenuBackend,
    list: &TuiInlineMenuListState<TuiModelMenuRow>,
) -> TuiInlineMenuSnapshot {
    let (title, empty_status) = match backend {
        TuiModelMenuBackend::Hosted => ("Models", "No models found"),
        TuiModelMenuBackend::Acp { config_options, .. } if config_options.is_empty() => (
            "Codex settings",
            "Codex settings are available after the first prompt",
        ),
        TuiModelMenuBackend::Acp { .. } => (
            "Codex settings",
            "No model or thought level settings available",
        ),
    };
    TuiInlineMenuSnapshot {
        header: Some(TuiInlineMenuHeader {
            title: Some(title.to_owned()),
            tabs: Vec::new(),
        }),
        rows: list.rows().iter().map(snapshot_row).collect(),
        selected_index: list.selected_index(),
        scroll_offset: list.scroll_offset(),
        scroll_anchor: list.scroll_anchor(),
        max_visible_rows: MAX_VISIBLE_ROWS,
        status: list
            .rows()
            .is_empty()
            .then(|| TuiInlineMenuStatus::Empty(empty_status.to_owned())),
    }
}

fn snapshot_row(row: &TuiModelMenuRow) -> TuiInlineMenuRow {
    let (title, description, state_suffix, is_selectable) = match row {
        TuiModelMenuRow::Hosted {
            title,
            is_selectable,
            is_key_connected,
            ..
        } => (
            title.clone(),
            (!*is_selectable).then(|| "disabled".to_owned()),
            (*is_key_connected).then(|| "(key connected)".to_owned()),
            *is_selectable,
        ),
        TuiModelMenuRow::AcpCategory { title } => (title.clone(), None, None, false),
        TuiModelMenuRow::AcpValue {
            title,
            description,
            is_current,
            ..
        } => (
            title.clone(),
            description.clone(),
            (*is_current).then(|| "(current)".to_owned()),
            true,
        ),
    };
    TuiInlineMenuRow {
        title,
        prefix: None,
        description,
        state_suffix,
        is_selectable,
        style: TuiInlineMenuRowStyle::Default,
    }
}

fn preferred_selection_index(
    rows: &[TuiModelMenuRow],
    active_id: &LLMId,
    query_is_empty: bool,
) -> Option<usize> {
    let matches_active = |row: &TuiModelMenuRow| match row {
        TuiModelMenuRow::Hosted {
            id, is_selectable, ..
        } => id == active_id && *is_selectable,
        TuiModelMenuRow::AcpCategory { .. } | TuiModelMenuRow::AcpValue { .. } => false,
    };
    if query_is_empty {
        rows.iter()
            .position(matches_active)
            .or_else(|| rows.iter().rposition(TuiModelMenuRow::is_selectable))
    } else {
        rows.iter().rposition(TuiModelMenuRow::is_selectable)
    }
}

fn input_text(editor: &ModelHandle<CodeEditorModel>, app: &AppContext) -> String {
    let model = editor.as_ref(app);
    let buffer = model.content().as_ref(app);
    if buffer.is_empty() {
        String::new()
    } else {
        buffer.text().into_string()
    }
}

impl Entity for TuiModelMenuModel {
    type Event = TuiModelMenuEvent;
}

#[cfg(test)]
#[path = "model_menu_tests.rs"]
mod tests;
