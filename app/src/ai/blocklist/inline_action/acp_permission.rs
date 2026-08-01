use warpui::elements::{
    Border, ChildView, Container, CornerRadius, CrossAxisAlignment, Flex, MainAxisSize, Padding,
    ParentElement as _, Radius, Text,
};
use warpui::{
    AppContext, Element, Entity, SingletonEntity, TypedActionView, View, ViewContext, ViewHandle,
};

use crate::ai::backend::local_acp::{
    AcpBackendPermissionId, AcpBackendPermissionOptionId, AcpBackendPermissionOptionKind,
    AcpBackendPermissionSnapshot, AcpBackendPermissionState, AcpSessionManager,
    AcpSessionManagerEvent,
};
use crate::appearance::Appearance;
use crate::view_components::action_button::{ActionButton, ButtonSize, NakedTheme, SecondaryTheme};

#[derive(Clone, Debug)]
pub(crate) enum AcpPermissionViewAction {
    Select(AcpBackendPermissionOptionId),
    Cancel,
}

pub(crate) struct AcpPermissionView {
    permission_id: AcpBackendPermissionId,
    option_buttons: Vec<ViewHandle<ActionButton>>,
    cancel_button: ViewHandle<ActionButton>,
}

impl AcpPermissionView {
    pub(crate) fn new(snapshot: AcpBackendPermissionSnapshot, ctx: &mut ViewContext<Self>) -> Self {
        let permission_id = snapshot.id;
        let option_buttons = snapshot
            .options
            .iter()
            .map(|option| {
                let option_id = option.id;
                let label = option.name.clone();
                let disabled = matches!(option.kind, AcpBackendPermissionOptionKind::Unknown);
                ctx.add_typed_action_view(move |ctx| {
                    let mut button = ActionButton::new(label, SecondaryTheme)
                        .with_size(ButtonSize::Small)
                        .on_click(move |ctx| {
                            ctx.dispatch_typed_action(AcpPermissionViewAction::Select(option_id));
                        });
                    button.set_disabled(disabled, ctx);
                    button
                })
            })
            .collect();
        let cancel_button = ctx.add_typed_action_view(move |_| {
            ActionButton::new("Cancel", NakedTheme)
                .with_size(ButtonSize::Small)
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(AcpPermissionViewAction::Cancel);
                })
        });
        ctx.subscribe_to_model(&AcpSessionManager::handle(ctx), move |_, _, event, ctx| {
            let changed_id = match event {
                AcpSessionManagerEvent::PermissionChanged(changed_id) => changed_id,
                AcpSessionManagerEvent::ConfigOptionsChanged(_)
                | AcpSessionManagerEvent::AvailableCommandsChanged(_) => return,
            };
            if *changed_id == permission_id {
                ctx.notify();
            }
        });
        Self {
            permission_id,
            option_buttons,
            cancel_button,
        }
    }

    pub(crate) fn matches(&self, permission_id: AcpBackendPermissionId) -> bool {
        self.permission_id == permission_id
    }

    fn snapshot(&self, app: &AppContext) -> Option<AcpBackendPermissionSnapshot> {
        AcpSessionManager::as_ref(app)
            .permission(self.permission_id)
            .cloned()
    }

    fn text(&self, text: String, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        Text::new(text, appearance.ui_font_family(), appearance.ui_font_size())
            .with_color(
                appearance
                    .theme()
                    .font_color(appearance.theme().surface_1())
                    .into_solid(),
            )
            .finish()
    }
}

impl Entity for AcpPermissionView {
    type Event = ();
}

impl TypedActionView for AcpPermissionView {
    type Action = AcpPermissionViewAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        AcpSessionManager::handle(ctx).update(ctx, |manager, ctx| match action {
            AcpPermissionViewAction::Select(option_id) => {
                manager.respond_to_permission(self.permission_id, *option_id, ctx);
            }
            AcpPermissionViewAction::Cancel => {
                manager.cancel_permission(self.permission_id, ctx);
            }
        });
    }
}

impl View for AcpPermissionView {
    fn ui_name() -> &'static str {
        "AcpPermissionView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let Some(snapshot) = self.snapshot(app) else {
            return self.text("Permission request expired".to_owned(), app);
        };
        match &snapshot.state {
            AcpBackendPermissionState::Pending => {
                let mut buttons = Flex::row()
                    .with_main_axis_size(MainAxisSize::Min)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(8.);
                for button in &self.option_buttons {
                    buttons.add_child(ChildView::new(button).finish());
                }
                buttons.add_child(ChildView::new(&self.cancel_button).finish());
                let appearance = Appearance::as_ref(app);
                Container::new(
                    Flex::column()
                        .with_spacing(8.)
                        .with_child(self.text(format!("Allow Codex to {}?", snapshot.title), app))
                        .with_child(buttons.finish())
                        .finish(),
                )
                .with_padding(Padding::uniform(12.))
                .with_background(appearance.theme().surface_1())
                .with_border(Border::all(1.).with_border_fill(appearance.theme().outline()))
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                .finish()
            }
            AcpBackendPermissionState::Allowed { option_name } => {
                self.text(format!("✓ {} — {option_name}", snapshot.title), app)
            }
            AcpBackendPermissionState::Denied { option_name } => {
                self.text(format!("× {} — {option_name}", snapshot.title), app)
            }
            AcpBackendPermissionState::Cancelled => {
                self.text(format!("○ {} — cancelled", snapshot.title), app)
            }
        }
    }
}
