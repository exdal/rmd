use dear_imgui_rs::{Key, MouseButton, Ui};
use ui::keybind::KeyBinding;

use super::ViewFrame;
use crate::{
    frontend::{TOOL_KEYS, UiState},
    session::Session,
    settings::Settings,
    tool::Tool,
};

/// aka Alternate tool
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MomentaryTool {
    binding: KeyBinding,
    tool: Tool,
    previous: Tool,
    used: bool,
}

fn has_modifiers(ui: &Ui) -> bool {
    let io = ui.io();

    io.key_ctrl() || io.key_shift() || io.key_alt() || io.key_super()
}

impl UiState {
    pub(super) fn release_momentary_tool(&mut self, ui: &Ui, session: &mut Session, is_hovered: bool) {
        let Some(momentary) = self.momentary_tool.as_mut() else {
            return;
        };

        momentary.used |= is_hovered && ui.is_mouse_clicked(MouseButton::Left);
        if !momentary.binding.is_key_held(ui) {
            if momentary.used && session.tool() == momentary.tool {
                session.set_tool(momentary.previous);
            }

            self.momentary_tool = None;
        }
    }

    pub(crate) fn choose_tool_on_key(&mut self, ui: &Ui, session: &mut Session, settings: &Settings) {
        for (action, tool) in TOOL_KEYS {
            let binding = settings.keybindings.get(action);
            if binding.is_pressed(ui) && session.tool() != tool {
                let previous = session.tool();
                session.set_tool(tool);
                self.momentary_tool = (session.tool() == tool).then_some(MomentaryTool {
                    binding,
                    tool,
                    previous,
                    used: false,
                });
            }
        }
    }

    pub(super) fn toggle_focus_on_key(
        &mut self, ui: &Ui, session: &mut Session, settings: &Settings, frame: &ViewFrame<'_>,
    ) {
        if frame.is_hovered
            && !ui.io().want_text_input()
            && !has_modifiers(ui)
            && !settings.keybindings.is_any_pressed(ui)
            && ui.is_key_pressed(Key::F)
        {
            session.toggle_focus_at(frame.coord);
            self.placement_stroke = None;
        }
    }
}
