use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::snippet::{Snippet, SnippetVariable, command_text, render_snippet_template};

use crate::app::CloseOverlay;
use crate::theme::tokens::{RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column,
    components::{ActionButton, ButtonSize, ButtonVariant, ControlStyle as _},
    icon, icon_button, mono, row, separator,
};

struct VariableField {
    variable: SnippetVariable,
    input: Entity<InputState>,
    _subscription: Subscription,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct SnippetPromptTarget {
    pub execute: bool,
    pub broadcast: bool,
    pub target_panes: usize,
}

pub(super) struct SnippetPromptModal {
    snippet_name: String,
    template: String,
    execute: bool,
    broadcast: bool,
    target_panes: usize,
    fields: Vec<VariableField>,
    workspace: WeakEntity<WorkspaceMain>,
}

impl SnippetPromptModal {
    pub fn new(
        snippet: &Snippet,
        variables: Vec<SnippetVariable>,
        target: SnippetPromptTarget,
        workspace: WeakEntity<WorkspaceMain>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let SnippetPromptTarget {
            execute,
            broadcast,
            target_panes,
        } = target;
        let mut fields = Vec::with_capacity(variables.len());
        for variable in variables {
            let default_value = variable.default.clone().unwrap_or_default();
            let placeholder = match &variable.default {
                Some(default) if !default.is_empty() => format!("Default: {default}"),
                _ => format!("Enter value for {}", variable.name),
            };
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(default_value)
                    .placeholder(placeholder)
            });
            let subscription =
                cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                });
            fields.push(VariableField {
                variable,
                input,
                _subscription: subscription,
            });
        }

        Self {
            snippet_name: snippet.name.clone(),
            template: snippet.command.clone(),
            execute,
            broadcast,
            target_panes,
            fields,
            workspace,
        }
    }

    pub fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.fields
            .first()
            .map(|field| field.input.read(cx).focus_handle(cx))
    }

    fn current_values(&self, cx: &App) -> BTreeMap<String, String> {
        self.fields
            .iter()
            .map(|field| {
                (
                    field.variable.name.clone(),
                    field.input.read(cx).value().to_string(),
                )
            })
            .collect()
    }

    fn resolved_command(&self, cx: &App) -> String {
        render_snippet_template(&self.template, &self.current_values(cx))
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rendered = self.resolved_command(cx);
        let execute = self.execute;
        let broadcast = self.broadcast;
        let _ = self.workspace.update(cx, |workspace, cx| {
            workspace.deliver_snippet_command(rendered, execute, broadcast, window, cx);
        });
    }

    fn action_label(&self) -> String {
        let verb = if self.execute { "Run" } else { "Paste" };
        if self.broadcast && self.target_panes > 1 {
            format!("{verb} on {} Panes", self.target_panes)
        } else {
            verb.to_owned()
        }
    }
}

impl Render for SnippetPromptModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let preview = command_text(&self.resolved_command(cx));
        let action_label = self.action_label();
        let subtitle = if self.broadcast && self.target_panes > 1 {
            format!(
                "Fill in snippet parameters before {} across {} connected panes.",
                if self.execute { "executing" } else { "pasting" },
                self.target_panes
            )
        } else if self.execute {
            "Fill in snippet parameters before executing in the active terminal.".to_owned()
        } else {
            "Fill in snippet parameters before pasting into the active terminal.".to_owned()
        };

        column()
            .id("SnippetPromptModal")
            .occlude()
            .w(px(520.0))
            .max_w_full()
            .max_h(relative(0.85))
            .rounded(RADIUS_LG)
            .border(HAIRLINE)
            .border_color(theme.border)
            .bg(theme.group_box)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .px(SPACE_LG)
                    .py(SPACE_MD)
                    .gap(SPACE_SM)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(icon(IconName::CodeXml, theme.primary))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(self.snippet_name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.secondary_foreground)
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        icon_button(
                            "CloseSnippetPrompt",
                            IconName::X,
                            theme.secondary_foreground,
                            cx,
                        )
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(CloseOverlay), cx)
                        }),
                    ),
            )
            .child(
                column()
                    .id("SnippetPromptBody")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(SPACE_LG)
                    .gap(SPACE_MD)
                    .children(self.fields.iter().enumerate().map(|(index, field)| {
                        column()
                            .id(("SnippetVarField", index))
                            .gap(SPACE_XS)
                            .child(
                                row()
                                    .gap(SPACE_XS)
                                    .child(
                                        mono(cx)
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(field.variable.name.clone()),
                                    )
                                    .when_some(
                                        field
                                            .variable
                                            .default
                                            .as_ref()
                                            .filter(|value| !value.is_empty()),
                                        |line, default| {
                                            line.child(
                                                mono(cx)
                                                    .text_size(px(10.5))
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("default: {default}")),
                                            )
                                        },
                                    ),
                            )
                            .child(Input::new(&field.input).control_md())
                    }))
                    .child(separator(cx))
                    .child(
                        column()
                            .gap(SPACE_XS)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.secondary_foreground)
                                    .child("Command Preview"),
                            )
                            .child(
                                mono(cx)
                                    .id("SnippetPromptPreview")
                                    .w_full()
                                    .max_h(px(120.0))
                                    .overflow_y_scroll()
                                    .px(SPACE_SM)
                                    .py(SPACE_SM)
                                    .rounded(RADIUS_SM)
                                    .border(HAIRLINE)
                                    .border_color(theme.border)
                                    .bg(theme.background)
                                    .text_size(px(11.5))
                                    .text_color(theme.foreground)
                                    .child(if preview.is_empty() {
                                        "(empty command)".to_owned()
                                    } else {
                                        preview
                                    }),
                            ),
                    ),
            )
            .child(
                row()
                    .px(SPACE_LG)
                    .py(SPACE_MD)
                    .gap(SPACE_SM)
                    .justify_between()
                    .border_t(HAIRLINE)
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.muted_foreground)
                            .child("Enter to submit · Esc to cancel"),
                    )
                    .child(
                        row()
                            .gap(SPACE_SM)
                            .child(
                                ActionButton::element("CancelSnippetPrompt", "Cancel", false, cx)
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(CloseOverlay), cx)
                                    }),
                            )
                            .child(
                                ActionButton::styled(
                                    "SubmitSnippetPrompt",
                                    action_label,
                                    None,
                                    if self.broadcast && self.target_panes > 1 {
                                        ButtonVariant::Danger
                                    } else {
                                        ButtonVariant::Primary
                                    },
                                    ButtonSize::Standard,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.submit(window, cx);
                                    },
                                )),
                            ),
                    ),
            )
    }
}
