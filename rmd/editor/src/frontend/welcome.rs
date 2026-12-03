use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

use dear_imgui_rs::{Key, StyleColor, Ui};
use ui::{
    icons::materialdesignicons::{ICON_ALERT, ICON_ALERT_CIRCLE, ICON_CLOSE_THICK, ICON_WEB},
    widgets::{dpi, focus_window_on_hover},
};

use super::{
    CloseFocus, OpenRequest, SAVE_ERROR_COLOR, UiState,
    about::{draw_app_title, draw_build_info},
    welcome_selection::MapSelection,
};
use crate::coop::panel::shared_maps;
use crate::{
    app::update::{Release, UpdateCheck},
    environment::{
        panel::{DIAGNOSTIC_WARNING_COLOR, DiagnosticsState},
        session::DiagnosticSeverity,
    },
    fuzzy::{
        Query,
        paths::{build_maps, rank_paths},
    },
    session::Session,
    settings::Settings,
};

const WELCOME_CONTENT_WIDTH: f32 = 640.0;

const WELCOME_MIN_INDENT: f32 = 24.0;

const WELCOME_MAP_PREVIEW: usize = 10;

const UPDATE_AVAILABLE_COLOR: [f32; 4] = [0.3, 0.68, 0.36, 1.0];

const SELECT_HINT: &str = "Ctrl+click to select, Shift+click for a range";

const SELECTION_TOOLTIP_LIMIT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ForgetRequest {
    Codebase(PathBuf),
    Map(PathBuf),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct WelcomeOutput {
    pub(super) open: Option<OpenRequest>,
    pub(super) new_map_dialog: bool,
    pub(super) forget: Option<ForgetRequest>,
    pub(super) start_update: bool,
    pub(super) restart: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RecentEntry {
    open: bool,
    share: bool,
    forget: bool,
}

fn draw_release_link(ui: &Ui, release: &Release) {
    let _color = ui.push_style_color(StyleColor::TextLink, UPDATE_AVAILABLE_COLOR);
    ui.text_link_open_url(format!("{} available", release.version), &release.url);
}

fn draw_update_separator(ui: &Ui) {
    ui.same_line();
    ui.text_disabled("\u{2022}");
    ui.same_line();
}

fn draw_update_status(ui: &Ui, update: Option<&UpdateCheck>, out: &mut WelcomeOutput) {
    match update {
        Some(UpdateCheck::Available(release)) => {
            draw_release_link(ui, release);
            if release.asset.is_some() {
                ui.same_line();
                let _color = ui.push_style_color(StyleColor::TextLink, UPDATE_AVAILABLE_COLOR);
                if ui.text_link("Update") {
                    out.start_update = true;
                }
            }
        },

        Some(UpdateCheck::Downloading { release, progress, .. }) => {
            let size = release.asset.as_ref().map_or(0, |asset| asset.size).max(1);
            let percent = (progress.load(Ordering::Relaxed) * 100 / size).min(100);
            ui.text_disabled(format!("Downloading {}... {percent}%", release.version));
        },

        Some(UpdateCheck::Installed(release)) => {
            let _color = ui.push_style_color(StyleColor::TextLink, UPDATE_AVAILABLE_COLOR);
            if ui.text_link(format!("Restart to update to {}", release.version)) {
                out.restart = true;
            }
        },

        Some(UpdateCheck::Failed { release, error }) => {
            ui.text_colored(SAVE_ERROR_COLOR, "Update failed");
            if ui.is_item_hovered() {
                ui.tooltip_text(error);
            }

            ui.same_line();
            draw_release_link(ui, release);
        },

        Some(UpdateCheck::Idle | UpdateCheck::Checking(_) | UpdateCheck::Current) | None => return,
    }

    draw_update_separator(ui);
}

fn draw_welcome_subtitle(ui: &Ui, update: Option<&UpdateCheck>, out: &mut WelcomeOutput) {
    draw_update_status(ui, update, out);

    draw_build_info(ui);

    ui.same_line();
    ui.text_disabled("\u{2022}");
    ui.same_line();
    ui.text_disabled("A map editor for Space Station 13");
}

/// `selected` is `None` for entries that cannot be multi-selected, like codebases
fn draw_recent_entry(
    ui: &Ui, label: &str, id: &str, share: Option<&str>, forget: bool, selected: Option<bool>,
) -> RecentEntry {
    let spacing = ui.clone_style().item_spacing()[0];
    if selected == Some(true) {
        let min = ui.cursor_screen_pos();
        let size = ui.calc_text_size(label);
        ui.get_window_draw_list()
            .add_rect(
                min,
                [min[0] + size[0], min[1] + size[1]],
                ui.style_color(StyleColor::Header),
            )
            .filled(true)
            .build();
    }

    let mut entry = RecentEntry {
        open: ui.text_link(format!("{label}##{id}")),
        ..RecentEntry::default()
    };

    let mut hovered = ui.is_item_hovered();
    if hovered && selected.is_some() {
        ui.tooltip_text(SELECT_HINT);
    }

    let height = ui.item_rect_size()[1];
    let buttons = [
        share.map(|tooltip| (ICON_WEB, "share", tooltip, &mut entry.share)),
        forget.then_some((ICON_CLOSE_THICK, "forget", "Remove from this list", &mut entry.forget)),
    ];

    let mut icons = Vec::new();
    for (icon, name, tooltip, clicked) in buttons.into_iter().flatten() {
        let icon = icon.to_string();
        // a real item spanning the gap and the icon, so a disabled scope locks it like any widget
        ui.same_line_with_spacing(0.0, 0.0);
        *clicked = ui.invisible_button(
            format!("##{name}-{id}"),
            [spacing + ui.calc_text_size(&icon)[0], height],
        );

        let icon_hovered = ui.is_item_hovered();
        if icon_hovered {
            ui.tooltip_text(tooltip);
        }

        hovered |= icon_hovered;
        let min = ui.item_rect_min();
        icons.push((icon, [min[0] + spacing, min[1] + 2.0], icon_hovered));
    }

    if hovered {
        let draw = ui.get_window_draw_list();
        for (icon, pos, icon_hovered) in icons {
            let color = if icon_hovered {
                StyleColor::Text
            } else {
                StyleColor::TextDisabled
            };

            draw.add_text(pos, ui.style_color(color), &icon);
        }
    }

    entry
}

fn share_tooltip(session: &Session, map: &Path) -> Option<&'static str> {
    if !session.can_share_coop_maps() {
        return None;
    }

    Some(if session.is_coop_shared_file(map) {
        "Open the shared map"
    } else {
        "Share in co-op"
    })
}

pub(crate) fn codebase_relative(base: &Path, path: &Path) -> String {
    path.strip_prefix(base).unwrap_or(path).display().to_string()
}

impl UiState {
    pub(super) fn draw_welcome(
        &mut self, ui: &Ui, session: &Session, settings: &Settings, loading: bool, out: &mut WelcomeOutput,
    ) {
        if !self.show_welcome {
            return;
        }

        let focus = self.close_focus == Some(CloseFocus::Welcome);
        if focus {
            self.close_focus = None;
        }
        let focus_requested = self.panel_focus_requested;
        let show_welcome = &mut self.show_welcome;
        let central_node = &mut self.central_node;
        let map_filter = &mut self.welcome_map_filter;
        let maps_expanded = &mut self.welcome_maps_expanded;
        let selection = &mut self.welcome_map_selection;
        let diagnostics = &mut self.diagnostics;
        let codebase = session.environment_path();
        let update = settings.check_for_updates.then_some(&self.update_check);
        let window = ui.window(&self.welcome_window).opened(show_welcome).focused(focus);
        window.build(|| {
            if settings.focus_windows_on_hover && !focus_requested {
                focus_window_on_hover(ui);
            }
            let dock = ui.get_window_dock_id();
            if dock.raw() != 0 {
                *central_node = Some(dock);
            }

            // everything below stays locked until the codebase finishes loading
            let _disabled = ui.begin_disabled_with_cond(loading);
            let scale = dpi(ui);
            let min_indent = WELCOME_MIN_INDENT * scale;
            let indent = ((ui.content_region_avail()[0] - WELCOME_CONTENT_WIDTH * scale) / 2.0).max(min_indent);
            ui.dummy([0.0, min_indent]);
            ui.indent_by(indent);

            selection.follow_codebase(codebase);
            if !selection.is_empty() && keys_enabled(ui) && ui.is_key_pressed(Key::Escape) {
                selection.clear();
            }

            draw_welcome_title(ui, codebase, update, out);

            ui.dummy([0.0, min_indent]);

            draw_load_diagnostics(ui, diagnostics, min_indent);

            match codebase {
                None => {
                    draw_recent_codebases(ui, settings, min_indent, out);
                },

                Some(codebase) => {
                    let base = session.codebase_dir().unwrap_or(codebase);

                    ui.text("Start");
                    if ui.text_link("New map...") {
                        out.new_map_dialog = true;
                    }
                    if ui.text_link("Open map...") {
                        out.open = Some(OpenRequest::PickMap);
                    }
                    draw_selection_actions(ui, base, selection, out);

                    ui.dummy([0.0, min_indent]);
                    draw_recent_maps(ui, session, settings, codebase, base, selection, out);

                    draw_shared_maps(ui, session, base, min_indent, out);

                    draw_map_filter(ui, session, min_indent, scale, map_filter);

                    draw_map_list(ui, session, base, map_filter, maps_expanded, selection, out);
                },
            }
        });
    }
}

fn draw_welcome_title(ui: &Ui, codebase: Option<&Path>, update: Option<&UpdateCheck>, out: &mut WelcomeOutput) {
    draw_app_title(ui);

    match codebase {
        Some(codebase) => ui.text_disabled(codebase.display().to_string()),
        None => draw_welcome_subtitle(ui, update, out),
    }
}

fn draw_load_diagnostics(ui: &Ui, diagnostics: &mut DiagnosticsState, min_indent: f32) {
    let warnings = diagnostics.count(DiagnosticSeverity::Warning);
    if warnings > 0 {
        let _color = ui.push_style_color(StyleColor::TextLink, DIAGNOSTIC_WARNING_COLOR);
        let label = if warnings == 1 { "warning" } else { "warnings" };
        if ui.text_link(format!("{ICON_ALERT} {warnings} {label}##load-warnings")) {
            diagnostics.open = Some(DiagnosticSeverity::Warning);
        }
    }
    let errors = diagnostics.count(DiagnosticSeverity::Error);
    if errors > 0 {
        if warnings > 0 {
            ui.same_line();
        }
        let _color = ui.push_style_color(StyleColor::TextLink, SAVE_ERROR_COLOR);
        let label = if errors == 1 { "error" } else { "errors" };
        if ui.text_link(format!("{ICON_ALERT_CIRCLE} {errors} {label}##load-errors")) {
            diagnostics.open = Some(DiagnosticSeverity::Error);
        }
    }
    if warnings + errors > 0 {
        ui.dummy([0.0, min_indent]);
    }
}

fn draw_recent_codebases(ui: &Ui, settings: &Settings, min_indent: f32, out: &mut WelcomeOutput) {
    ui.text("Start");
    if ui.text_link("Open codebase...") {
        out.open = Some(OpenRequest::PickCodebase);
    }

    ui.dummy([0.0, min_indent]);
    ui.text("Recent codebases");
    if settings.recent_codebases.is_empty() {
        ui.text_disabled("No recent codebases");
    }
    for (index, recent) in settings.recent_codebases.iter().enumerate() {
        let entry = draw_recent_entry(
            ui,
            &recent.display().to_string(),
            &format!("codebase-{index}"),
            None,
            true,
            None,
        );
        if entry.open {
            out.open = Some(OpenRequest::Codebase(recent.clone()));
        }
        if entry.forget {
            out.forget = Some(ForgetRequest::Codebase(recent.clone()));
        }
    }
}

// typing in the filter box must keep Escape and Ctrl+A for itself
fn keys_enabled(ui: &Ui) -> bool {
    ui.is_window_focused() && !ui.io().want_text_input()
}

fn draw_selection_actions(ui: &Ui, base: &Path, selection: &mut MapSelection, out: &mut WelcomeOutput) {
    let count = selection.paths().len();
    if count == 0 {
        return;
    }

    let noun = if count == 1 { "map" } else { "maps" };
    let open = ui.text_link(format!("Open {count} {noun}"));
    if ui.is_item_hovered() {
        let mut tooltip: Vec<String> = selection
            .paths()
            .iter()
            .take(SELECTION_TOOLTIP_LIMIT)
            .map(|path| codebase_relative(base, path))
            .collect();
        if count > SELECTION_TOOLTIP_LIMIT {
            tooltip.push(format!("...and {} more", count - SELECTION_TOOLTIP_LIMIT));
        }

        ui.tooltip_text(tooltip.join("\n"));
    }
    ui.same_line();
    let clear = ui.text_link("Clear");

    if open {
        out.open = Some(OpenRequest::Maps(selection.paths().to_vec()));
    }
    if open || clear {
        selection.clear();
    }
}

fn open_or_select(ui: &Ui, selection: &mut MapSelection, list: &[&Path], map: &Path, out: &mut WelcomeOutput) {
    let io = ui.io();
    if io.key_shift() {
        selection.extend_to(list, map);
    } else if io.key_ctrl() {
        selection.toggle(map);
    } else {
        out.open = Some(OpenRequest::Map(map.to_path_buf()));
    }
}

fn draw_recent_maps(
    ui: &Ui, session: &Session, settings: &Settings, codebase: &Path, base: &Path, selection: &mut MapSelection,
    out: &mut WelcomeOutput,
) {
    ui.text("Recent maps");
    let recents: Vec<_> = settings.recent_maps_for(codebase).collect();
    let paths: Vec<&Path> = recents.iter().map(|recent| recent.map.as_path()).collect();
    for (index, recent) in recents.iter().enumerate() {
        let entry = draw_recent_entry(
            ui,
            &codebase_relative(base, &recent.map),
            &format!("recent-{index}"),
            share_tooltip(session, &recent.map),
            true,
            Some(selection.contains(&recent.map)),
        );
        if entry.open {
            open_or_select(ui, selection, &paths, &recent.map, out);
        }

        if entry.share {
            out.open = Some(OpenRequest::ShareMap(recent.map.clone()));
        }

        if entry.forget {
            out.forget = Some(ForgetRequest::Map(recent.map.clone()));
        }
    }

    if recents.is_empty() {
        ui.text_disabled("No recent maps in this codebase");
    }
}

fn draw_shared_maps(ui: &Ui, session: &Session, base: &Path, min_indent: f32, out: &mut WelcomeOutput) {
    let shared = session.coop().map(shared_maps).unwrap_or_default();
    if !shared.is_empty() {
        ui.dummy([0.0, min_indent]);
        ui.text("Shared maps");
        for (index, (path, note)) in shared.iter().enumerate() {
            if ui.text_link(format!("{path} {note}##shared-{index}")) {
                out.open = Some(OpenRequest::Map(base.join(path)));
            }
        }
    }
}

fn draw_map_filter(ui: &Ui, session: &Session, min_indent: f32, scale: f32, map_filter: &mut String) {
    ui.dummy([0.0, min_indent]);
    ui.text("Maps");
    if session.maps().is_empty() {
        ui.text_disabled("No maps found in this codebase");
    } else {
        ui.set_next_item_width(WELCOME_CONTENT_WIDTH * scale);
        ui.input_text("##welcome-map-filter", map_filter)
            .hint("Filter maps")
            .build();
    }
}

fn draw_map_list(
    ui: &Ui, session: &Session, base: &Path, map_filter: &str, maps_expanded: &mut bool, selection: &mut MapSelection,
    out: &mut WelcomeOutput,
) {
    let maps = build_maps(session);
    let matching = rank_paths(&maps, &Query::parse(map_filter));
    let limit = if *maps_expanded {
        usize::MAX
    } else {
        WELCOME_MAP_PREVIEW
    };

    // Ctrl+A takes every match, even the ones still behind "Show more"
    if keys_enabled(ui) && ui.io().key_ctrl() && ui.is_key_pressed(Key::A) {
        let all: Vec<&Path> = matching.iter().map(|&index| maps[index].path.as_path()).collect();
        selection.select_all(&all);
    }

    let visible: Vec<&Path> = matching
        .iter()
        .take(limit)
        .map(|&index| maps[index].path.as_path())
        .collect();
    let mut shown = 0;
    for &index in matching.iter().take(limit) {
        let map = &maps[index].path;
        shown += 1;
        let entry = draw_recent_entry(
            ui,
            &codebase_relative(base, map),
            &format!("map-{index}"),
            share_tooltip(session, map),
            false,
            Some(selection.contains(map)),
        );
        if entry.open {
            open_or_select(ui, selection, &visible, map, out);
        }

        if entry.share {
            out.open = Some(OpenRequest::ShareMap(map.clone()));
        }
    }

    if shown == 0 && !session.maps().is_empty() {
        ui.text_disabled("No maps match the filter");
    }
    let hidden = matching.len().saturating_sub(shown);
    if hidden > 0 {
        if ui.text_link(format!("Show more... ({hidden})")) {
            *maps_expanded = true;
        }
    } else if *maps_expanded && shown > WELCOME_MAP_PREVIEW && ui.text_link("Show less") {
        *maps_expanded = false;
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::codebase_relative;

    #[test]
    fn a_map_reads_as_its_path_inside_the_codebase() {
        let base = Path::new("/tg");
        let map = PathBuf::from("/tg/_maps/map_files/station.dmm");

        assert_eq!(
            codebase_relative(base, &map),
            Path::new("_maps/map_files/station.dmm").display().to_string()
        );
    }

    #[test]
    fn a_map_outside_the_codebase_keeps_its_full_path() {
        let outside = PathBuf::from("/elsewhere/station.dmm");

        assert_eq!(
            codebase_relative(Path::new("/tg"), &outside),
            outside.display().to_string()
        );
    }
}
