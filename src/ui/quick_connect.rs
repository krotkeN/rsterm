use crate::ui::components::ControlStyle as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    input::{Input, InputState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsterm::domain::{
    host::{Host, RecordId},
    quick_connect::{fuzzy_score, parse_destination_with_default_port},
};
use rsterm::storage::vault::VaultSnapshot;

use crate::app::{
    CloseOverlay, CompleteQuickConnect, NextQuickConnectResult, PreviousQuickConnectResult,
    QUICK_CONNECT_CONTEXT,
};
use crate::theme::metrics::CHROME_BAR_HEIGHT;
use crate::theme::tokens::{RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::ui::{
    HAIRLINE, WorkspaceMain, column,
    components::{ActionButton, ButtonVariant},
    icon, mono, row, tag,
};

#[derive(Clone)]
pub(super) enum PaletteChoice {
    SavedHost(RecordId),
    AdHoc(Box<Host>),
    Snippet(RecordId),
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum Section {
    QuickConnect,
    Recent,
    Hosts,
    Snippets,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::QuickConnect => "QUICK CONNECT",
            Self::Recent => "RECENT HOSTS",
            Self::Hosts => "SAVED HOSTS",
            Self::Snippets => "SAVED SNIPPETS",
        }
    }
}

pub(super) struct PaletteResult {
    section: Section,
    id: usize,
    pub label: String,
    detail: String,
    tag: Option<String>,
    pub choice: PaletteChoice,
}

pub(super) struct QuickConnectPalette;

impl QuickConnectPalette {
    pub fn results(query: &str, vault: &VaultSnapshot, default_port: u16) -> Vec<PaletteResult> {
        let mut results = Vec::new();
        if let Some(host) = parse_destination_with_default_port(query, default_port) {
            results.push((
                (0, 0),
                0,
                PaletteResult {
                    section: Section::QuickConnect,
                    id: 0,
                    label: host.alias.clone(),
                    detail: host.endpoint(),
                    tag: None,
                    choice: PaletteChoice::AdHoc(Box::new(host)),
                },
            ));
        }
        let recent = vault
            .recent
            .iter()
            .take(6)
            .enumerate()
            .map(|(index, id)| (*id, index))
            .collect::<std::collections::HashMap<_, _>>();
        for entry in &vault.hosts {
            let host = &entry.value.host;
            let endpoint = host.endpoint();
            let labels = vault.tag_names(&entry.value.tags);
            let tag = labels.clone().next().map(str::to_owned);
            let best = [host.alias.as_str(), endpoint.as_str()]
                .into_iter()
                .chain(labels)
                .filter_map(|text| fuzzy_score(query, text))
                .min();
            if let Some(score) = best {
                let (section, rank) = recent
                    .get(&entry.id)
                    .map_or((Section::Hosts, 0), |index| (Section::Recent, *index));
                results.push((
                    score,
                    rank,
                    PaletteResult {
                        section,
                        id: entry.id as usize,
                        label: host.alias.clone(),
                        detail: endpoint,
                        tag,
                        choice: PaletteChoice::SavedHost(entry.id),
                    },
                ));
            }
        }
        for entry in &vault.snippets {
            let snippet = &entry.value;
            let score = [
                snippet.name.as_str(),
                snippet.command.as_str(),
                snippet.description.as_str(),
            ]
            .into_iter()
            .chain(snippet.tags.iter().map(String::as_str))
            .filter_map(|text| fuzzy_score(query, text))
            .min();
            if let Some(score) = score {
                results.push((
                    score,
                    0,
                    PaletteResult {
                        section: Section::Snippets,
                        id: entry.id as usize,
                        label: snippet.name.clone(),
                        detail: snippet.command.clone(),
                        tag: None,
                        choice: PaletteChoice::Snippet(entry.id),
                    },
                ));
            }
        }
        if query.trim().is_empty() {
            results.sort_by_key(|(_, rank, result)| (result.section, *rank));
        } else {
            results.sort_by_key(|(score, rank, result)| (*score, result.section, *rank));
        }
        results.into_iter().map(|(_, _, result)| result).collect()
    }

    pub fn element(
        input: &Entity<InputState>,
        results: Vec<PaletteResult>,
        selected: usize,
        scroll: &ScrollHandle,
        cx: &Context<WorkspaceMain>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let selection = selected.min(results.len().saturating_sub(1));
        let empty = results.is_empty();
        let show_sections = input.read(cx).value().trim().is_empty();
        let mut previous = None;
        let mut list = column()
            .id("PaletteResults")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .p(SPACE_SM)
            .gap(SPACE_XS);
        let counts = [Section::Recent, Section::Hosts, Section::Snippets].map(|section| {
            (
                section,
                results
                    .iter()
                    .filter(|result| result.section == section)
                    .count(),
            )
        });
        for (index, result) in results.into_iter().enumerate() {
            if show_sections && previous != Some(result.section) {
                let count = counts
                    .iter()
                    .find(|(section, _)| *section == result.section)
                    .map_or(0, |(_, count)| *count);
                let heading = Self::group(result.section.label(), count, cx).when(
                    previous.is_some(),
                    |heading| {
                        heading
                            .border_t(HAIRLINE)
                            .border_color(theme.border)
                            .pt(SPACE_XS)
                    },
                );
                list = list.child(heading);
                previous = Some(result.section);
            }
            list = list.child(Self::result(result, index == selection, cx));
        }
        column()
            .id("QuickConnectPalette")
            .key_context(QUICK_CONNECT_CONTEXT)
            .w(px(560.0))
            .max_w_full()
            .h(px(391.0))
            .max_h_full()
            .occlude()
            .bg(theme.group_box)
            .rounded(RADIUS_LG)
            .border(HAIRLINE)
            .border_color(theme.ring)
            .overflow_hidden()
            .on_action(
                cx.listener(|workspace, _: &PreviousQuickConnectResult, _, cx| {
                    workspace.move_palette_selection(false, cx);
                }),
            )
            .on_action(cx.listener(|workspace, _: &NextQuickConnectResult, _, cx| {
                workspace.move_palette_selection(true, cx);
            }))
            .on_action(
                cx.listener(|workspace, _: &CompleteQuickConnect, window, cx| {
                    workspace.complete_palette_selection(window, cx);
                }),
            )
            .child(
                row()
                    .id("CommandInput")
                    .h(px(48.0))
                    .flex_shrink_0()
                    .gap(SPACE_SM)
                    .px(SPACE_LG)
                    .border_b(HAIRLINE)
                    .border_color(theme.border)
                    .child(icon(IconName::Search, theme.primary))
                    .child(
                        mono(cx).flex_1().min_w_0().child(
                            Input::new(input)
                                .control_md()
                                .appearance(false)
                                .focus_bordered(false)
                                .text_size(px(13.0))
                                .p_0(),
                        ),
                    )
                    .child(
                        ActionButton::compact(
                            "ClosePalette",
                            "Esc",
                            None,
                            ButtonVariant::Secondary,
                            cx,
                        )
                        .tooltip(|window, cx| Tooltip::new("Close (Esc)").build(window, cx))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(CloseOverlay), cx)
                        }),
                    ),
            )
            .child(list.children(empty.then(|| {
                div()
                    .px(SPACE_SM)
                    .py(SPACE_XS)
                    .text_color(theme.muted_foreground)
                    .child("No matching hosts or snippets")
            })))
            .child(
                row()
                    .id("KeyboardHints")
                    .h(CHROME_BAR_HEIGHT)
                    .flex_shrink_0()
                    .gap(SPACE_MD)
                    .px(SPACE_MD)
                    .bg(theme.sidebar)
                    .border_t(HAIRLINE)
                    .border_color(theme.border)
                    .children(
                        [
                            ("Enter", "Open / insert"),
                            ("Tab", "Complete"),
                            ("Esc", "Close"),
                        ]
                        .map(|(key, label)| {
                            row()
                                .gap(SPACE_XS)
                                .text_color(theme.secondary_foreground)
                                .child(Self::key(key, cx))
                                .child(label)
                        }),
                    ),
            )
    }

    pub fn scroll_index(results: &[PaletteResult], selected: usize, show_sections: bool) -> usize {
        if !show_sections {
            return selected;
        }
        let mut previous = None;
        let mut headings = 0;
        for result in results.iter().take(selected + 1) {
            if previous != Some(result.section) {
                previous = Some(result.section);
                headings += 1;
            }
        }
        selected + headings
    }

    fn group(label: &'static str, count: usize, cx: &App) -> Div {
        row()
            .px(SPACE_SM)
            .justify_between()
            .child(
                div()
                    .text_color(cx.theme().secondary_foreground)
                    .child(label),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(count.to_string()),
            )
    }

    fn result(result: PaletteResult, active: bool, cx: &Context<WorkspaceMain>) -> Stateful<Div> {
        let theme = cx.theme();
        let snippet = matches!(result.choice, PaletteChoice::Snippet(_));
        let glyph = if snippet {
            IconName::CodeXml
        } else {
            IconName::Terminal
        };
        let hover = theme.popover;
        let choice = result.choice;
        row()
            .id((result.section.label(), result.id))
            .h(px(44.0))
            .flex_shrink_0()
            .min_w_0()
            .px(SPACE_SM)
            .gap(SPACE_SM)
            .rounded(RADIUS_SM)
            .when(active, |row| row.bg(theme.popover))
            .hover(move |style| style.bg(hover))
            .cursor_pointer()
            .child(icon(
                glyph,
                if active {
                    theme.primary
                } else {
                    theme.secondary_foreground
                },
            ))
            .child(
                column()
                    .flex_1()
                    .gap(SPACE_XS)
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .when(!snippet, |title| {
                                title.font_family(theme.mono_font_family.clone())
                            })
                            .child(result.label),
                    )
                    .child(
                        mono(cx)
                            .truncate()
                            .text_color(theme.secondary_foreground)
                            .child(result.detail),
                    ),
            )
            .children(result.tag.map(|label| {
                tag(label, cx)
                    .h(px(20.0))
                    .max_w(px(112.0))
                    .overflow_hidden()
            }))
            .children(snippet.then(|| div().text_color(theme.muted_foreground).child("snippet")))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                workspace.activate_palette(choice.clone(), window, cx)
            }))
    }

    fn key(label: &'static str, cx: &App) -> Div {
        mono(cx)
            .px(SPACE_XS)
            .h(px(20.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .rounded(RADIUS_SM)
            .bg(cx.theme().popover)
            .border(HAIRLINE)
            .border_color(cx.theme().border)
            .text_color(cx.theme().secondary_foreground)
            .child(label)
    }
}
