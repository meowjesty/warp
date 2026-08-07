use std::sync::Arc;

use acp_client::{
    AcpSessionConfigOption, AcpSessionConfigOptionCategory, AcpSessionConfigOptionKind,
    AcpSessionConfigValue,
};
use pathfinder_geometry::vector::vec2f;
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

use crate::ai::backend::PersistedAgentBackendIdentity;
use crate::ai::backend::local_acp::{AcpSessionManager, AcpSessionManagerEvent};
use crate::ai::blocklist::BlocklistAIHistoryModel;
use crate::ai::blocklist::agent_view::agent_input_footer::AgentInputButtonTheme;
use crate::appearance::Appearance;
use crate::menu::{Event as MenuEvent, Menu, MenuItem, MenuItemFields};
use crate::terminal::input::{MenuPositioning, MenuPositioningProvider};
use crate::view_components::action_button::{ActionButton, ButtonSize};

const MENU_WIDTH: f32 = 260.;
const MENU_HORIZONTAL_PADDING: f32 = 16.;
const MENU_VERTICAL_PADDING: f32 = 8.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcpConfigSelectorAction {
    ToggleMenu,
    Set {
        config_id: String,
        value: AcpSessionConfigValue,
    },
}

pub enum AcpConfigSelectorEvent {
    MenuVisibilityChanged { open: bool },
}

pub struct AcpConfigSelector {
    terminal_view_id: EntityId,
    button: ViewHandle<ActionButton>,
    menu: ViewHandle<Menu<AcpConfigSelectorAction>>,
    is_menu_open: bool,
    menu_positioning_provider: Arc<dyn MenuPositioningProvider>,
}

impl AcpConfigSelector {
    pub fn new(
        terminal_view_id: EntityId,
        menu_positioning_provider: Arc<dyn MenuPositioningProvider>,
        ctx: &mut ViewContext<Self>,
    ) -> Self {
        let button = ctx.add_typed_action_view(|_| {
            ActionButton::new("ACP settings", AgentInputButtonTheme)
                .with_size(ButtonSize::AgentInputButton)
                .with_menu(true)
                .with_disabled_theme(AgentInputButtonTheme)
                .with_tooltip("Model and reasoning options advertised by the local ACP agent")
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(AcpConfigSelectorAction::ToggleMenu);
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
        if ctx.has_singleton_model::<AcpSessionManager>() {
            ctx.subscribe_to_model(
                &AcpSessionManager::handle(ctx),
                |selector, _, event, ctx| match event {
                    AcpSessionManagerEvent::ConfigOptionsChanged(conversation_id)
                        if selector.active_acp_conversation_id(ctx) == Some(*conversation_id) =>
                    {
                        selector.refresh_menu(ctx);
                        ctx.notify();
                    }
                    AcpSessionManagerEvent::PermissionChanged(_)
                    | AcpSessionManagerEvent::ConfigOptionsChanged(_)
                    | AcpSessionManagerEvent::AvailableCommandsChanged(_) => {}
                },
            );
        }
        ctx.subscribe_to_model(
            &BlocklistAIHistoryModel::handle(ctx),
            |selector, _, event, ctx| {
                if event
                    .terminal_surface_id()
                    .is_none_or(|terminal_view_id| terminal_view_id == selector.terminal_view_id)
                {
                    selector.refresh_menu(ctx);
                    ctx.notify();
                }
            },
        );
        ctx.subscribe_to_model(&Appearance::handle(ctx), |selector, _, _, ctx| {
            selector.refresh_menu(ctx);
        });

        let mut selector = Self {
            terminal_view_id,
            button,
            menu,
            is_menu_open: false,
            menu_positioning_provider,
        };
        selector.refresh_menu(ctx);
        selector
    }

    pub fn should_render(&self, app: &AppContext) -> bool {
        !self.supported_options(app).is_empty()
    }

    fn active_acp_conversation_id(
        &self,
        app: &AppContext,
    ) -> Option<crate::ai::agent::conversation::AIConversationId> {
        BlocklistAIHistoryModel::as_ref(app)
            .active_conversation(self.terminal_view_id)
            .filter(|conversation| {
                matches!(
                    conversation.backend_identity(),
                    PersistedAgentBackendIdentity::Acp { .. }
                )
            })
            .map(|conversation| conversation.id())
    }

    fn supported_options(&self, app: &AppContext) -> Vec<AcpSessionConfigOption> {
        let Some(conversation_id) = self.active_acp_conversation_id(app) else {
            return Vec::new();
        };
        if !app.has_singleton_model::<AcpSessionManager>() {
            return Vec::new();
        }
        AcpSessionManager::as_ref(app)
            .config_options(conversation_id)
            .iter()
            .filter(|option| {
                matches!(
                    option.category,
                    Some(AcpSessionConfigOptionCategory::Model)
                        | Some(AcpSessionConfigOptionCategory::ThoughtLevel)
                ) && !matches!(option.kind, AcpSessionConfigOptionKind::Unknown)
            })
            .cloned()
            .collect()
    }

    fn refresh_menu(&mut self, ctx: &mut ViewContext<Self>) {
        let appearance = Appearance::as_ref(ctx);
        let theme = appearance.theme();
        let hover_background: Fill = internal_colors::neutral_4(theme).into();
        let header_text_color = theme.disabled_text_color(theme.surface_2()).into_solid();
        let border = Border::all(1.).with_border_fill(theme.outline());
        let options = self.supported_options(ctx);
        let mut items = Vec::new();
        for option in options {
            let category = match option.category {
                Some(AcpSessionConfigOptionCategory::Model) => "Model",
                Some(AcpSessionConfigOptionCategory::ThoughtLevel) => "Reasoning",
                Some(AcpSessionConfigOptionCategory::Mode)
                | Some(AcpSessionConfigOptionCategory::ModelConfig)
                | Some(AcpSessionConfigOptionCategory::Other(_))
                | Some(AcpSessionConfigOptionCategory::Unknown)
                | None => continue,
            };
            items.push(MenuItem::Header {
                fields: MenuItemFields::new(format!("{category}: {}", option.name))
                    .with_override_text_color(header_text_color)
                    .with_padding_override(6., MENU_HORIZONTAL_PADDING)
                    .with_no_interaction_on_hover(),
                clickable: false,
                right_side_fields: None,
            });
            match option.kind {
                AcpSessionConfigOptionKind::Select {
                    current_value,
                    options,
                } => {
                    for value in options {
                        let label = if value.value == current_value {
                            format!("{} (current)", value.name)
                        } else {
                            value.name
                        };
                        let mut fields = MenuItemFields::new(label)
                            .with_padding_override(MENU_VERTICAL_PADDING, MENU_HORIZONTAL_PADDING)
                            .with_override_hover_background_color(hover_background)
                            .with_on_select_action(AcpConfigSelectorAction::Set {
                                config_id: option.id.clone(),
                                value: AcpSessionConfigValue::Select(value.value),
                            });
                        if let Some(description) = value.description.or(option.description.clone())
                        {
                            fields = fields.with_tooltip(description);
                        }
                        items.push(MenuItem::Item(fields));
                    }
                }
                AcpSessionConfigOptionKind::Boolean { current_value } => {
                    for (label, value) in [("Enabled", true), ("Disabled", false)] {
                        let label = if value == current_value {
                            format!("{label} (current)")
                        } else {
                            label.to_string()
                        };
                        items.push(MenuItem::Item(
                            MenuItemFields::new(label)
                                .with_padding_override(
                                    MENU_VERTICAL_PADDING,
                                    MENU_HORIZONTAL_PADDING,
                                )
                                .with_override_hover_background_color(hover_background)
                                .with_on_select_action(AcpConfigSelectorAction::Set {
                                    config_id: option.id.clone(),
                                    value: AcpSessionConfigValue::Boolean(value),
                                }),
                        ));
                    }
                }
                AcpSessionConfigOptionKind::Unknown => {}
            }
        }
        self.menu.update(ctx, |menu, ctx| {
            menu.set_border(Some(border));
            menu.set_items(items, ctx);
        });
    }

    fn set_menu_visibility(&mut self, open: bool, ctx: &mut ViewContext<Self>) {
        let open = open && self.should_render(ctx);
        if self.is_menu_open == open {
            return;
        }
        self.is_menu_open = open;
        if open {
            ctx.focus(&self.menu);
        }
        ctx.emit(AcpConfigSelectorEvent::MenuVisibilityChanged { open });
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

impl Entity for AcpConfigSelector {
    type Event = AcpConfigSelectorEvent;
}

impl TypedActionView for AcpConfigSelector {
    type Action = AcpConfigSelectorAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AcpConfigSelectorAction::ToggleMenu => {
                self.set_menu_visibility(!self.is_menu_open, ctx);
            }
            AcpConfigSelectorAction::Set { config_id, value } => {
                let Some(conversation_id) = self.active_acp_conversation_id(ctx) else {
                    self.set_menu_visibility(false, ctx);
                    return;
                };
                AcpSessionManager::handle(ctx).update(ctx, |manager, ctx| {
                    manager.set_config_option(
                        conversation_id,
                        config_id.clone(),
                        value.clone(),
                        ctx,
                    );
                });
                self.set_menu_visibility(false, ctx);
            }
        }
    }
}

impl View for AcpConfigSelector {
    fn ui_name() -> &'static str {
        "AcpConfigSelector"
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
