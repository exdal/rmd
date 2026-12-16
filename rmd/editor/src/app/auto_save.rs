use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use dear_imgui_rs::MouseButton;

use super::App;
use crate::{document::MapDocument, environment::panel::LoadNotice};

const BLOCKED_RETRY: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub(super) struct AutoSaver {
    unsaved_since: Option<Instant>,
    /// Shown already, so the same failure stays quiet on the next try
    error: Option<(PathBuf, String)>,
}

impl App {
    /// Saves when the interval is up, returns when to check again
    pub(super) fn poll_auto_save(&mut self, now: Instant) -> Option<Instant> {
        let has_unsaved = self.session.state.documents().iter().any(MapDocument::is_dirty);
        if !self.settings.auto_save || !has_unsaved {
            self.auto_saver.unsaved_since = None;

            return None;
        }

        let interval = Duration::from_secs(u64::from(self.settings.auto_save_minutes) * 60);
        let due = *self.auto_saver.unsaved_since.get_or_insert(now) + interval;
        if now < due {
            return Some(due);
        }

        // saving now would answer the close prompt or keep a half finished drag
        if self.ui.is_confirming_close() || self.is_mouse_held() {
            return Some(now + BLOCKED_RETRY);
        }

        let error = self.session.auto_save().error;
        if error != self.auto_saver.error
            && let Some((path, message)) = &error
        {
            log::error!("auto saving {}: {message}", path.display());
            self.ui
                .set_load_notice(Some(LoadNotice::failed("Auto save", path, message.as_str())));
        }

        self.auto_saver.error = error;
        self.auto_saver.unsaved_since = Some(now);
        self.pacer.activity(now);

        Some(now + interval)
    }

    fn is_mouse_held(&self) -> bool {
        self.imgui
            .as_ref()
            .is_some_and(|imgui| imgui.io().mouse_down(MouseButton::Left))
    }
}
