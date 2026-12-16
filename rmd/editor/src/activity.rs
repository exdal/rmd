use std::{collections::VecDeque, time::Instant};

use dear_imgui_rs::{Condition, StyleColor, StyleVar, Ui, WindowFlags, sys};
use net::{PeerId, PeerInfo};
use ui::widgets::dpi;

use crate::{
    coop::panel::{NICK_PLACEHOLDER, peer_color},
    environment::panel::DIAGNOSTIC_WARNING_COLOR,
    session::Session,
};

const MAX_ACTIVITY: usize = 8;

const NOTICE_SECONDS: f32 = 4.0;

const NOTICE_FADE: f32 = 1.0;

const NOTICE_INSET: f32 = 10.0;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Activity {
    Joined(PeerInfo),
    Left(PeerInfo),
    Unshared {
        path: String,
        by: PeerId,
        nick: Option<String>,
    },
    Saved {
        maps: String,
        is_auto: bool,
    },
    AutoSaveSkipped {
        maps: String,
    },
}

pub(crate) type ActivityLog = VecDeque<(Instant, Activity)>;

pub(crate) fn record(log: &mut ActivityLog, activity: Activity) {
    // saving over and over keeps one line on screen
    log.pop_back_if(|(_, last)| *last == activity);
    log.push_back((Instant::now(), activity));
    if log.len() > MAX_ACTIVITY {
        log.pop_front();
    }
}

impl Session {
    pub(crate) fn record_saved(&mut self, titles: &[String], is_auto: bool) {
        if let Some(maps) = map_names(titles) {
            record(&mut self.activity, Activity::Saved { maps, is_auto });
        }
    }

    pub(crate) fn record_auto_save_skipped(&mut self, titles: &[String]) {
        if let Some(maps) = map_names(titles) {
            record(&mut self.activity, Activity::AutoSaveSkipped { maps });
        }
    }
}

fn map_names(titles: &[String]) -> Option<String> {
    match titles {
        [] => None,
        [title] => Some(title.clone()),
        titles => Some(format!("{} maps", titles.len())),
    }
}

pub(crate) fn draw_activity(ui: &Ui, session: &Session) -> bool {
    let peers = session.coop().into_iter().flat_map(|coop| &coop.activity);
    let mut recent = peers
        .chain(&session.activity)
        .map(|(at, change)| (at.elapsed().as_secs_f32(), change))
        .filter(|(age, _)| *age < NOTICE_SECONDS)
        .collect::<Vec<_>>();
    recent.sort_by(|(a, _), (b, _)| b.total_cmp(a));
    let Some((newest, _)) = recent.last() else {
        return false;
    };

    let viewport = ui.main_viewport();
    let (pos, size) = (viewport.work_pos(), viewport.work_size());
    let inset = NOTICE_INSET * dpi(ui);
    unsafe {
        sys::igSetNextWindowPos(
            sys::ImVec2 {
                x: pos[0] + size[0] - inset,
                y: pos[1] + size[1] - inset,
            },
            Condition::Always as i32,
            sys::ImVec2 { x: 1.0, y: 1.0 },
        );
    }

    let flags = WindowFlags::NO_DECORATION
        | WindowFlags::NO_MOVE
        | WindowFlags::NO_SAVED_SETTINGS
        | WindowFlags::NO_DOCKING
        | WindowFlags::NO_FOCUS_ON_APPEARING
        | WindowFlags::ALWAYS_AUTO_RESIZE
        | WindowFlags::NO_NAV
        | WindowFlags::NO_INPUTS;
    let _alpha = ui.push_style_var(StyleVar::Alpha(
        ((NOTICE_SECONDS - newest) / NOTICE_FADE).clamp(0.0, 1.0),
    ));
    let _background = ui.push_style_color(StyleColor::WindowBg, ui.clone_style().color(StyleColor::PopupBg));
    ui.window("##activity").flags(flags).build(|| {
        unsafe { sys::igBringWindowToDisplayFront(sys::igGetCurrentWindow()) };

        for (index, (_, activity)) in recent.iter().enumerate() {
            if index > 0 {
                ui.spacing();
            }

            match activity {
                Activity::Joined(info) => {
                    ui.text_colored(peer_color(info.id), &info.nick);
                    ui.same_line();
                    ui.text_disabled("joined");
                },
                Activity::Left(info) => {
                    ui.text_colored(peer_color(info.id), &info.nick);
                    ui.same_line();
                    ui.text_disabled("left");
                },
                Activity::Unshared { path, by, nick } => {
                    ui.text_colored(peer_color(*by), nick.as_deref().unwrap_or(NICK_PLACEHOLDER));
                    ui.same_line();
                    ui.text_disabled("stopped sharing");
                    ui.same_line();
                    ui.text(path);
                },
                Activity::Saved { maps, is_auto } => {
                    ui.text(maps);
                    ui.same_line();
                    ui.text_disabled(if *is_auto { "auto saved" } else { "saved" });
                },
                Activity::AutoSaveSkipped { maps } => {
                    ui.text_colored(DIAGNOSTIC_WARNING_COLOR, maps);
                    ui.same_line();
                    ui.text_disabled("not auto saved, different on disk");
                },
            }
        }
    });

    true
}
