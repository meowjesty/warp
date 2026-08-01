use std::sync::Arc;

use pathfinder_geometry::vector::vec2f;
#[cfg(not(target_family = "wasm"))]
use settings::Setting;
use warp_core::ui::theme::Fill;
use warp_core::ui::theme::color::internal_colors;
use warpui::elements::{
    Border, ChildAnchor, ChildView, OffsetPositioning, ParentAnchor, ParentElement as _,
    ParentOffsetBounds, Stack,
};
use warpui::{
    AppContext, Element, Entity, EntityId, SingletonEntity, TypedActionView, View, ViewContext,
    ViewHandle,
};

use crate::ai::backend::{
    AcpAgentConfig, AgentBackend, AgentBackendSelectionModel, PersistedAgentBackendIdentity,
};
use crate::ai::blocklist::BlocklistAIHistoryModel;
use crate::ai::blocklist::agent_view::agent_input_footer::AgentInputButtonTheme;
use crate::appearance::Appearance;
use crate::menu::{Event as MenuEvent, Menu, MenuItem, MenuItemFields};
#[cfg(not(target_family = "wasm"))]
use crate::settings::AISettings;
use crate::terminal::input::{MenuPositioning, MenuPositioningProvider};
use crate::view_components::action_button::{ActionButton, ButtonSize};
use crate::workspace::WorkspaceAction;

const MENU_WIDTH: f32 = 220.;
const MENU_HORIZONTAL_PADDING: f32 = 16.;
const MENU_VERTICAL_PADDING: f32 = 8.;

#[derive(Clone, Debug, PartialEq)]
pub enum AgentBackendSelectorAction {
    ToggleMenu,
    Select(AgentBackend),
}

pub enum AgentBackendSelectorEvent {
    MenuVisibilityChanged { open: bool },
}

pub struct AgentBackendSelector {
    terminal_view_id: EntityId,
    button: ViewHandle<ActionButton>,
    menu: ViewHandle<Menu<AgentBackendSelectorAction>>,
    is_menu_open: bool,
    menu_positioning_provider: Arc<dyn MenuPositioningProvider>,
}

impl AgentBackendSelector {
    pub fn new(
        terminal_view_id: EntityId,
        menu_positioning_provider: Arc<dyn MenuPositioningProvider>,
        ctx: &mut ViewContext<Self>,
    ) -> Self {
        let button = ctx.add_typed_action_view(|_| {
            ActionButton::new("", AgentInputButtonTheme)
                .with_size(ButtonSize::AgentInputButton)
                .with_menu(true)
                .with_disabled_theme(AgentInputButtonTheme)
                .with_tooltip("Agent backend")
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(AgentBackendSelectorAction::ToggleMenu);
                })
        });
        let menu = ctx.add_typed_action_view(|_| {
            Menu::new()
                .with_width(MENU_WIDTH)
                .with_drop_shadow()
                .prevent_interaction_with_other_elements()
        });
        ctx.subscribe_to_view(&menu, |selector, _, event, ctx| match event {
            MenuEvent::Close { .. } => selector.set_menu_visibility(false, ctx),
            MenuEvent::ItemSelected | MenuEvent::ItemHovered => {}
        });
        ctx.subscribe_to_model(
            &AgentBackendSelectionModel::handle(ctx),
            |selector, _, _, ctx| {
                selector.refresh(ctx);
            },
        );
        ctx.subscribe_to_model(
            &BlocklistAIHistoryModel::handle(ctx),
            |selector, _, event, ctx| {
                if event
                    .terminal_surface_id()
                    .is_none_or(|terminal_view_id| terminal_view_id == selector.terminal_view_id)
                {
                    selector.refresh(ctx);
                }
            },
        );
        ctx.subscribe_to_model(&Appearance::handle(ctx), |selector, _, _, ctx| {
            selector.refresh_menu(ctx);
        });
        #[cfg(not(target_family = "wasm"))]
        ctx.subscribe_to_model(&AISettings::handle(ctx), |selector, _, _, ctx| {
            selector.refresh(ctx);
            selector.request_acp_confirmation_if_needed(ctx);
        });

        let mut selector = Self {
            terminal_view_id,
            button,
            menu,
            is_menu_open: false,
            menu_positioning_provider,
        };
        selector.refresh(ctx);
        #[cfg(not(target_family = "wasm"))]
        selector.request_acp_confirmation_if_needed(ctx);
        selector
    }

    #[cfg(not(target_family = "wasm"))]
    fn request_acp_confirmation_if_needed(&self, ctx: &mut ViewContext<Self>) {
        let AgentBackend::Acp(agent_id) = self.selected_backend(ctx) else {
            return;
        };
        let launch_settings = AISettings::as_ref(ctx).codex_acp_launch_config.value();
        let Some(config) =
            AcpAgentConfig::configured_with_launch_settings(&agent_id, launch_settings)
        else {
            return;
        };
        let fingerprint = config.launch_fingerprint();
        let is_confirmed = AISettings::as_ref(ctx)
            .confirmed_codex_acp_launch_config_hash
            .value()
            .as_deref()
            == Some(fingerprint.as_str());
        let is_ready = matches!(
            acp_client::executable_readiness(&config.executable),
            acp_client::AcpExecutableReadiness::Ready { .. }
        );
        if !is_confirmed || !is_ready {
            ctx.dispatch_typed_action_deferred(WorkspaceAction::ConfirmAcpLaunch {
                terminal_view_id: self.terminal_view_id,
            });
        }
    }

    fn selected_backend(&self, app: &AppContext) -> AgentBackend {
        BlocklistAIHistoryModel::as_ref(app)
            .active_conversation(self.terminal_view_id)
            .map(|conversation| match conversation.backend_identity() {
                PersistedAgentBackendIdentity::WarpHosted => AgentBackend::WarpHosted,
                PersistedAgentBackendIdentity::Acp { agent_id, .. } => {
                    AgentBackend::Acp(agent_id.clone())
                }
            })
            .unwrap_or_else(|| AgentBackendSelectionModel::selected_or_default(app))
    }

    fn refresh(&mut self, ctx: &mut ViewContext<Self>) {
        let selected = self.selected_backend(ctx);
        let label = backend_label(&selected);
        self.button.update(ctx, |button, ctx| {
            button.set_label(label, ctx);
        });
        self.refresh_menu(ctx);
        ctx.notify();
    }

    fn refresh_menu(&mut self, ctx: &mut ViewContext<Self>) {
        let appearance = Appearance::as_ref(ctx);
        let theme = appearance.theme();
        let hover_background: Fill = internal_colors::neutral_4(theme).into();
        let header_text_color = theme.disabled_text_color(theme.surface_2()).into_solid();
        let border = Border::all(1.).with_border_fill(theme.outline());
        let selected = self.selected_backend(ctx);
        let items = vec![
            MenuItem::Header {
                fields: MenuItemFields::new("Agent backend")
                    .with_override_text_color(header_text_color)
                    .with_padding_override(6., MENU_HORIZONTAL_PADDING)
                    .with_no_interaction_on_hover(),
                clickable: false,
                right_side_fields: None,
            },
            backend_menu_item(
                AgentBackend::Acp(AcpAgentConfig::codex().id),
                "Codex (local ACP)",
                "Runs the configured device-local Codex ACP adapter",
                hover_background,
            ),
            backend_menu_item(
                AgentBackend::WarpHosted,
                "Warp Agent",
                "Uses Warp's hosted Agent service; sign-in may be required",
                hover_background,
            ),
        ];
        self.menu.update(ctx, |menu, ctx| {
            menu.set_border(Some(border));
            menu.set_items(items, ctx);
            menu.set_selected_by_action(&AgentBackendSelectorAction::Select(selected), ctx);
        });
    }

    fn set_menu_visibility(&mut self, open: bool, ctx: &mut ViewContext<Self>) {
        if self.is_menu_open == open {
            return;
        }
        self.is_menu_open = open;
        if open {
            ctx.focus(&self.menu);
        }
        ctx.emit(AgentBackendSelectorEvent::MenuVisibilityChanged { open });
        ctx.notify();
    }

    fn menu_positioning(&self, app: &AppContext) -> OffsetPositioning {
        match self.menu_positioning_provider.menu_position(app) {
            MenuPositioning::BelowInputBox => OffsetPositioning::offset_from_parent(
                vec2f(0., 4.),
                ParentOffsetBounds::WindowByPosition,
                ParentAnchor::BottomLeft,
                ChildAnchor::TopLeft,
            ),
            MenuPositioning::AboveInputBox => OffsetPositioning::offset_from_parent(
                vec2f(0., -4.),
                ParentOffsetBounds::WindowByPosition,
                ParentAnchor::TopLeft,
                ChildAnchor::BottomLeft,
            ),
        }
    }
}

fn backend_label(backend: &AgentBackend) -> &'static str {
    match backend {
        AgentBackend::WarpHosted => "Warp Agent",
        AgentBackend::Acp(_) => "Codex",
    }
}

fn backend_menu_item(
    backend: AgentBackend,
    label: &'static str,
    tooltip: &'static str,
    hover_background: Fill,
) -> MenuItem<AgentBackendSelectorAction> {
    MenuItem::Item(
        MenuItemFields::new(label)
            .with_padding_override(MENU_VERTICAL_PADDING, MENU_HORIZONTAL_PADDING)
            .with_override_hover_background_color(hover_background)
            .with_tooltip(tooltip)
            .with_on_select_action(AgentBackendSelectorAction::Select(backend)),
    )
}

impl Entity for AgentBackendSelector {
    type Event = AgentBackendSelectorEvent;
}

impl TypedActionView for AgentBackendSelector {
    type Action = AgentBackendSelectorAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AgentBackendSelectorAction::ToggleMenu => {
                self.set_menu_visibility(!self.is_menu_open, ctx);
            }
            AgentBackendSelectorAction::Select(backend) => {
                self.set_menu_visibility(false, ctx);
                if self.selected_backend(ctx) != *backend {
                    ctx.dispatch_typed_action_deferred(WorkspaceAction::SelectAgentBackend {
                        terminal_view_id: self.terminal_view_id,
                        backend: backend.clone(),
                    });
                } else if matches!(backend, AgentBackend::Acp(_)) {
                    ctx.dispatch_typed_action_deferred(WorkspaceAction::ConfirmAcpLaunch {
                        terminal_view_id: self.terminal_view_id,
                    });
                }
            }
        }
    }
}

impl View for AgentBackendSelector {
    fn ui_name() -> &'static str {
        "AgentBackendSelector"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let mut stack = Stack::new().with_child(ChildView::new(&self.button).finish());
        if self.is_menu_open {
            stack.add_positioned_overlay_child(
                ChildView::new(&self.menu).finish(),
                self.menu_positioning(app),
            );
        }
        stack.finish()
    }
}
