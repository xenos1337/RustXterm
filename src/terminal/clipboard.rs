//! OSC 52 writes. The emulator never requests clipboard reads. Only the UI
//! thread can take an approved write or present the session's question.
use tokio::sync::oneshot;

use super::{Feeder, Ordering, Terminal};
use crate::backend::{Answer, PendingQuestion, Question};
use crate::config::RemoteClipboard;

const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;

/// Session decisions live here, separate from the saved preference.
#[derive(Default)]
pub(super) enum Clipboard {
    #[default]
    Ask,
    Waiting { text: String, answer: Option<oneshot::Receiver<Answer>> },
    Allow(Option<String>),
    Block,
    Disconnected,
}

impl From<RemoteClipboard> for Clipboard {
    fn from(policy: RemoteClipboard) -> Self {
        match policy {
            RemoteClipboard::Ask => Self::Ask,
            RemoteClipboard::Allow => Self::Allow(None),
            RemoteClipboard::Block => Self::Block,
        }
    }
}

impl Clipboard {
    /// Both the feeder and UI may run first after the user responds.
    fn poll_consent(&mut self) {
        let Self::Waiting { text, answer: Some(rx) } = self else { return };
        match rx.try_recv() {
            Ok(Answer::Once) => *self = Self::Allow(Some(std::mem::take(text))),
            Err(oneshot::error::TryRecvError::Empty) => {}
            _ => *self = Self::Block,
        }
    }

    pub(super) fn store(&mut self, text: String) {
        if text.len() > MAX_CLIPBOARD_BYTES {
            return;
        }
        self.poll_consent();
        match self {
            Self::Ask if text.is_empty() => {}
            Self::Ask => *self = Self::Waiting { text, answer: None },
            Self::Allow(ready) => *ready = Some(text),
            // Preserve the first request while the user is deciding.
            Self::Waiting { .. } | Self::Block | Self::Disconnected => {}
        }
    }
}

impl Terminal {
    pub fn take_clipboard_question(&self, session: impl FnOnce() -> String) -> Option<PendingQuestion> {
        let mut events = self.events.lock();
        let Clipboard::Waiting { text, answer: answer @ None } = &mut events.clipboard else { return None };
        let (tx, rx) = oneshot::channel();
        *answer = Some(rx);
        Some(PendingQuestion {
            question: Question::RemoteClipboard { session: session(), bytes: text.len() },
            reply: Some(tx),
        })
    }

    pub fn take_clipboard_write(&self) -> Option<String> {
        let mut events = self.events.lock();
        events.clipboard.poll_consent();
        match &mut events.clipboard {
            Clipboard::Allow(ready) => ready.take(),
            _ => None,
        }
    }
}

impl Feeder {
    /// Discard any queued write and abandon the popup on disconnect. An old
    /// backend finishing after a restart must leave the new session alone.
    pub fn end_clipboard_session(&self) {
        let mut events = self.events.lock();
        if self.gate.load(Ordering::Relaxed) {
            events.clipboard = Clipboard::Disconnected;
        }
    }
}
