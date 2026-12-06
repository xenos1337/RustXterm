//! In-app dialogs: the session and settings editors, confirmations, prompts and the
//! backend question popups, all shown as centered modals (see [`modal`]).

pub mod modal;
pub mod question;
pub mod session_dialog;
pub mod settings_dialog;
pub mod settings_keyboard;
pub mod settings_terminal_extras;
pub mod widgets;

pub use session_dialog::{SessionDialog, SessionDialogOutcome};
pub use settings_dialog::{SettingsDialog, SettingsOutcome};

/// Decides whether Escape cancels a dialog. Escape is left alone when it closes an
/// open popup (e.g. a combo box list) or goes to a widget outside the dialog that
/// keeps keyboard focus.
struct EscapeToCancel {
    popup_was_open: bool,
    focused: Option<egui::Id>,
}

impl EscapeToCancel {
    /// Take the snapshot before showing the dialog contents, since Escape closes popups.
    fn before_show(ctx: &egui::Context) -> Self {
        EscapeToCancel {
            popup_was_open: egui::Popup::is_any_open(ctx),
            focused: ctx.memory(|m| m.focused()),
        }
    }

    /// Whether Escape was pressed and cancels the dialog drawn on `dialog_layer`.
    fn cancels(&self, ctx: &egui::Context, dialog_layer: egui::LayerId) -> bool {
        if self.popup_was_open || !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return false;
        }
        // egui drops focus on Escape unless the focused widget claims the key.
        match self.focused {
            None => true,
            Some(id) => ctx.read_response(id).is_some_and(|r| r.layer_id == dialog_layer),
        }
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use egui::{pos2, vec2, Event, Key, Modifiers, RawInput, Rect};

    pub fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// Input for one frame of a 1280x900 focused window.
    pub fn input(events: Vec<Event>) -> RawInput {
        RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 900.0))),
            focused: true,
            events,
            ..Default::default()
        }
    }
}
