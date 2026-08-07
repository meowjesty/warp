use std::path::PathBuf;

use acp_client::{AcpExecutableReadiness, executable_readiness};
use warpui::elements::{
    ChildView, Container, CrossAxisAlignment, Element, Flex, MainAxisAlignment, MainAxisSize,
    ParentElement, Text,
};
use warpui::{AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext, ViewHandle};

use crate::appearance::Appearance;
use crate::view_components::action_button::{ActionButton, NakedTheme, PrimaryTheme};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcpLaunchConfirmationAction {
    Confirm,
    Cancel,
}

pub enum AcpLaunchConfirmationEvent {
    Confirmed { fingerprint: String },
    Cancelled,
}

pub struct AcpLaunchConfirmationView {
    executable: PathBuf,
    args: Vec<String>,
    fingerprint: String,
    readiness: AcpExecutableReadiness,
    cancel_button: ViewHandle<ActionButton>,
    confirm_button: ViewHandle<ActionButton>,
}

impl AcpLaunchConfirmationView {
    pub fn new(
        executable: PathBuf,
        args: Vec<String>,
        fingerprint: String,
        ctx: &mut ViewContext<Self>,
    ) -> Self {
        let readiness = executable_readiness(&executable);
        let cancel_button = ctx.add_typed_action_view(|_| {
            ActionButton::new("Cancel", NakedTheme).on_click(|ctx| {
                ctx.dispatch_typed_action(AcpLaunchConfirmationAction::Cancel);
            })
        });
        let executable_is_ready = matches!(readiness, AcpExecutableReadiness::Ready { .. });
        let confirm_button = ctx.add_typed_action_view(|ctx| {
            let mut button = ActionButton::new("Launch Codex", PrimaryTheme).on_click(|ctx| {
                ctx.dispatch_typed_action(AcpLaunchConfirmationAction::Confirm);
            });
            button.set_disabled(!executable_is_ready, ctx);
            button
        });
        Self {
            executable,
            args,
            fingerprint,
            readiness,
            cancel_button,
            confirm_button,
        }
    }
}

impl Entity for AcpLaunchConfirmationView {
    type Event = AcpLaunchConfirmationEvent;
}

impl TypedActionView for AcpLaunchConfirmationView {
    type Action = AcpLaunchConfirmationAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AcpLaunchConfirmationAction::Confirm
                if matches!(self.readiness, AcpExecutableReadiness::Ready { .. }) =>
            {
                ctx.emit(AcpLaunchConfirmationEvent::Confirmed {
                    fingerprint: self.fingerprint.clone(),
                });
            }
            AcpLaunchConfirmationAction::Confirm => {}
            AcpLaunchConfirmationAction::Cancel => {
                ctx.emit(AcpLaunchConfirmationEvent::Cancelled);
            }
        }
    }
}

impl View for AcpLaunchConfirmationView {
    fn ui_name() -> &'static str {
        "AcpLaunchConfirmationView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font = appearance.ui_font_family();
        let normal = theme.nonactive_ui_text_color().into();
        let muted = theme.disabled_text_color(theme.surface_2()).into();

        let mut content = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_child(
                Container::new(
                    Text::new(
                        "Warp will start this device-local Agent process. Review the executable and every argument before continuing.",
                        font,
                        14.,
                    )
                    .with_color(normal)
                    .soft_wrap(true)
                    .finish(),
                )
                .with_margin_bottom(16.)
                .finish(),
            )
            .with_child(
                Text::new("Executable", font, 12.)
                    .with_color(muted)
                    .finish(),
            )
            .with_child(
                Container::new(
                    Text::new(
                        self.executable.to_string_lossy().into_owned(),
                        font,
                        14.,
                    )
                    .with_color(normal)
                    .soft_wrap(true)
                    .finish(),
                )
                .with_margin_bottom(12.)
                .finish(),
            );

        content = content.with_child(Text::new("Arguments", font, 12.).with_color(muted).finish());
        if self.args.is_empty() {
            content = content.with_child(
                Container::new(Text::new("None", font, 14.).with_color(normal).finish())
                    .with_margin_bottom(12.)
                    .finish(),
            );
        } else {
            for (index, argument) in self.args.iter().enumerate() {
                content = content.with_child(
                    Container::new(
                        Text::new(format!("{}: {argument}", index + 1), font, 14.)
                            .with_color(normal)
                            .soft_wrap(true)
                            .finish(),
                    )
                    .with_margin_bottom(4.)
                    .finish(),
                );
            }
        }

        let readiness_message = match &self.readiness {
            AcpExecutableReadiness::Ready { resolved_path } => format!(
                "Ready: {}. Codex authentication is managed by `codex login`; Warp will not start a hidden login process.",
                resolved_path.display()
            ),
            AcpExecutableReadiness::NotFound =>
                "Executable not found. Install it with `npm install -g @agentclientprotocol/codex-acp` or update `agents.acp.codex` in Warp settings, then authenticate with `codex login`."
                    .to_string(),
        };
        content = content.with_child(
            Container::new(
                Text::new(readiness_message, font, 13.)
                    .with_color(normal)
                    .soft_wrap(true)
                    .finish(),
            )
            .with_margin_top(12.)
            .with_margin_bottom(20.)
            .finish(),
        );

        let buttons = Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_main_axis_alignment(MainAxisAlignment::End)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(ChildView::new(&self.cancel_button).finish())
            .with_child(
                Container::new(ChildView::new(&self.confirm_button).finish())
                    .with_margin_left(12.)
                    .finish(),
            )
            .finish();
        content.with_child(buttons).finish()
    }
}
