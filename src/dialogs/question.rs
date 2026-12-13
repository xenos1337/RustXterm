//! Popups for questions from session backends (host keys, TLS certificates,
//! saving passwords): what happened, the details to check,
//! and Accept / Accept once / Decline buttons.
//!
//! These popups appear on their own (while the user may be typing), so input is
//! ignored for a short moment after they appear: a stray Enter or click can never
//! accept a host key.

use egui::{pos2, vec2, Color32, Context, Frame, Id, Key, Label, Margin, Rect, RichText, Sense, Stroke, Ui};

use super::{modal, widgets};
use crate::backend::{Answer, Question};
use crate::theme;

/// Input is ignored for this long after the popup appears.
const ARM_DELAY: f64 = 0.35;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Badge {
    Warning,
    Lock,
}

struct Content {
    title: &'static str,
    tone: Color32,
    badge: Badge,
    paragraphs: Vec<String>,
    details: Vec<(&'static str, String)>,
    /// Buttons from left to right: (label, answer, tooltip).
    buttons: Vec<(&'static str, Answer, &'static str)>,
    /// The button Enter activates (and that has keyboard focus).
    default: Answer,
    /// The button drawn as the main action, and its style.
    main: Answer,
    main_is_danger: bool,
    backdrop: modal::Backdrop,
}

fn host_key_buttons() -> Vec<(&'static str, Answer, &'static str)> {
    vec![
        ("Decline", Answer::Decline, "Do not connect"),
        ("Accept once", Answer::Once, "Connect without saving the key"),
        ("Accept", Answer::Always, "Save the key and connect"),
    ]
}

fn content(question: &Question) -> Content {
    match question {
        Question::UnknownHostKey { host, algorithm, fingerprint } => Content {
            title: "Unknown host key",
            tone: theme::WARN(),
            badge: Badge::Warning,
            paragraphs: vec![
                format!("RustXterm has not connected to {host} before, so it cannot confirm the server's identity."),
                "Check that the fingerprint matches the server's host key before you accept.".into(),
            ],
            details: vec![("Host", host.clone()), ("Key type", algorithm.clone()), ("Fingerprint", fingerprint.clone())],
            buttons: host_key_buttons(),
            default: Answer::Always,
            main: Answer::Always,
            main_is_danger: false,
            backdrop: modal::Backdrop::Ignored,
        },
        Question::UnverifiableHostKey { host, algorithm, fingerprint } => Content {
            title: "Host key cannot be verified",
            tone: theme::WARN(),
            badge: Badge::Warning,
            paragraphs: vec![
                format!(
                    "A saved host key entry for {host} exists but could not be read (unsupported key type or \
                     malformed line), so the server cannot be checked automatically."
                ),
                "Accept only if this fingerprint matches the server's host key.".into(),
            ],
            details: vec![("Host", host.clone()), ("Key type", algorithm.clone()), ("Fingerprint", fingerprint.clone())],
            buttons: host_key_buttons(),
            default: Answer::Decline,
            main: Answer::Always,
            main_is_danger: false,
            backdrop: modal::Backdrop::Ignored,
        },
        Question::ChangedHostKey { host, algorithm, fingerprint } => Content {
            title: "Host key changed",
            tone: theme::BAD(),
            badge: Badge::Warning,
            paragraphs: vec![
                format!(
                    "The host key of {host} does not match the key saved for this server. Someone could be \
                     intercepting the connection (man-in-the-middle attack), or the server was reinstalled \
                     or got a new key."
                ),
                "Accept only if you know the key was changed: Accept replaces the saved key, \
                 Accept once connects without saving it."
                    .into(),
            ],
            details: vec![
                ("Host", host.clone()),
                ("Key type", algorithm.clone()),
                ("New fingerprint", fingerprint.clone()),
            ],
            buttons: host_key_buttons(),
            default: Answer::Decline,
            main: Answer::Always,
            main_is_danger: true,
            backdrop: modal::Backdrop::Ignored,
        },
        Question::UntrustedCertificate { host, error, fingerprint } => Content {
            title: "Untrusted certificate",
            tone: theme::WARN(),
            badge: Badge::Warning,
            paragraphs: vec![
                format!("{} does not trust the TLS certificate of {host}.", crate::util::OS_NAME),
                "Accept only if you know this server uses a self-signed or private certificate.".into(),
            ],
            details: vec![("Server", host.clone()), ("Problem", error.clone()), ("SHA-256", fingerprint.clone())],
            buttons: vec![
                ("Decline", Answer::Decline, "Do not connect"),
                ("Accept once", Answer::Once, "Trust it for this session only"),
                ("Accept", Answer::Always, "Remember this certificate and connect"),
            ],
            default: Answer::Decline,
            main: Answer::Always,
            main_is_danger: false,
            backdrop: modal::Backdrop::Ignored,
        },
        Question::RemoteClipboard { session, bytes } => Content {
            title: "Allow clipboard writes?",
            tone: theme::WARN(),
            badge: Badge::Warning,
            paragraphs: vec![
                "A program in this terminal wants to replace the contents of your clipboard.".into(),
                "Your choice applies to all clipboard writes until this session ends.".into(),
            ],
            details: vec![("Session", session.clone()), ("Text size", format!("{bytes} bytes"))],
            buttons: vec![
                ("Block", Answer::Decline, "Ignore clipboard writes for this session"),
                ("Allow for session", Answer::Once, "Allow this and future writes for this session"),
            ],
            default: Answer::Decline,
            main: Answer::Once,
            main_is_danger: false,
            backdrop: modal::Backdrop::Cancels,
        },
        Question::SaveSecret { what, target } => Content {
            title: if what == "password" { "Save password?" } else { "Save secret?" },
            tone: theme::ACCENT(),
            badge: Badge::Lock,
            paragraphs: vec![
                format!("Save the {what} for {target}?"),
                crate::secrets::PROTECTION_NOTE.into(),
            ],
            details: Vec::new(),
            buttons: vec![("Not now", Answer::Decline, ""), ("Save", Answer::Always, "")],
            default: Answer::Always,
            main: Answer::Always,
            main_is_danger: false,
            backdrop: modal::Backdrop::Cancels,
        },
    }
}

/// Whether the popup `key` has been visible long enough to accept input.
fn armed(ctx: &Context, key: &str) -> bool {
    let now = ctx.input(|i| i.time);
    let id = Id::unique(("question-shown", key));
    let shown = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now));
    let armed = now - shown >= ARM_DELAY;
    if !armed {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(ARM_DELAY - (now - shown) + 0.01));
    }
    armed
}

/// Focus the default button once, when the popup becomes armed.
fn focus_default_once(ctx: &Context, key: &str) -> bool {
    let id = Id::unique(("question-focused", key));
    let done = ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(id), true));
    !done
}

fn badge(ui: &mut Ui, tone: Color32, badge: Badge) {
    let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, theme::RADIUS_CARD, tone.gamma_multiply(0.16));
    let c = rect.center();
    let stroke = Stroke::new(1.75, tone);
    match badge {
        Badge::Warning => {
            let (top, left, right) = (pos2(c.x, c.y - 8.5), pos2(c.x - 9.5, c.y + 7.5), pos2(c.x + 9.5, c.y + 7.5));
            painter.add(egui::Shape::closed_line(vec![top, right, left], stroke));
            painter.line_segment([pos2(c.x, c.y - 3.0), pos2(c.x, c.y + 1.5)], stroke);
            painter.circle_filled(pos2(c.x, c.y + 4.5), 1.1, tone);
        }
        Badge::Lock => {
            let body = Rect::from_center_size(pos2(c.x, c.y + 3.0), vec2(14.0, 10.0));
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Middle);
            // Shackle: two short legs joined by a half circle above the body.
            let (r, legs_top) = (4.0, body.top() - 2.0);
            let mut shackle = vec![pos2(c.x - r, body.top())];
            shackle.extend((0..=12).map(|i| {
                let a = std::f32::consts::PI * (1.0 - i as f32 / 12.0);
                pos2(c.x + r * a.cos(), legs_top - r * a.sin())
            }));
            shackle.push(pos2(c.x + r, body.top()));
            painter.add(egui::Shape::line(shackle, stroke));
        }
    }
}

fn details_box(ui: &mut Ui, details: &[(&'static str, String)]) {
    Frame::new()
        .fill(theme::BG_BASE())
        .stroke(Stroke::new(1.0, theme::BORDER()))
        .corner_radius(theme::RADIUS_CONTROL)
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("question-details").num_columns(2).spacing([12.0, 5.0]).show(ui, |ui| {
                for (label, value) in details {
                    ui.label(RichText::new(*label).size(theme::FONT_SMALL).color(theme::TEXT_MUTED()));
                    let value = RichText::new(value).monospace().size(theme::FONT_BODY).color(theme::TEXT());
                    ui.add(Label::new(value).selectable(true).wrap());
                    ui.end_row();
                }
            });
        });
}

/// Show one frame of the popup for `question`; `key` must be unique per question.
/// Returns the answer once the user picks one.
pub fn show(ctx: &Context, key: &str, question: &Question) -> Option<Answer> {
    let c = content(question);
    let armed = armed(ctx, key);
    let shown = modal::show(ctx, key, c.title, modal::Size::Fit(500.0), c.backdrop, |ui, _frame| {
        ui.horizontal_top(|ui| {
            badge(ui, c.tone, c.badge);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for (i, p) in c.paragraphs.iter().enumerate() {
                    let color = if i == 0 { theme::TEXT() } else { theme::TEXT_DIM() };
                    ui.add(Label::new(RichText::new(p).color(color)).wrap());
                }
            });
        });
        if !c.details.is_empty() {
            ui.add_space(6.0);
            details_box(ui, &c.details);
        }
        ui.add_space(4.0);
        let mut picked = None;
        let focus_now = armed && focus_default_once(ui.ctx(), key);
        let mut any_focused = false;
        widgets::footer(ui, |ui| {
            // The footer fills from the right: add the buttons in reverse order.
            for (label, answer, tip) in c.buttons.iter().rev() {
                let response = if *answer == c.main && c.main_is_danger {
                    widgets::danger_button(ui, label)
                } else if *answer == c.main {
                    widgets::primary_button(ui, label)
                } else {
                    widgets::secondary_button(ui, label)
                };
                let response = if tip.is_empty() { response } else { response.on_hover_text(*tip) };
                if focus_now && *answer == c.default {
                    response.request_focus();
                }
                any_focused |= response.has_focus();
                if response.clicked() {
                    picked = Some(*answer);
                }
            }
        });
        let enter = ui.input(|i| i.key_pressed(Key::Enter)) && !egui::Popup::is_any_open(ui.ctx());
        if picked.is_none() && enter && !any_focused {
            picked = Some(c.default);
        }
        picked
    });
    if shown.cancelled {
        return Some(Answer::Decline);
    }
    shown.inner.filter(|_| armed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::test_util::{input, key};
    use egui::{Event, RawInput};

    fn host(question: fn(String, String, String) -> Question) -> Question {
        question("[192.0.2.10]:2222".into(), "ssh-ed25519".into(), "SHA256:abc".into())
    }

    fn unknown() -> Question {
        host(|host, algorithm, fingerprint| Question::UnknownHostKey { host, algorithm, fingerprint })
    }

    fn changed() -> Question {
        host(|host, algorithm, fingerprint| Question::ChangedHostKey { host, algorithm, fingerprint })
    }

    /// Run frames at the given (time, events) and return the first answer.
    fn run(question: &Question, frames: Vec<(f64, Vec<Event>)>) -> Option<Answer> {
        let ctx = Context::default();
        let mut answer = None;
        for (time, events) in frames {
            ctx.run_ui(RawInput { time: Some(time), ..input(events) }, |ui| {
                let a = show(ui.ctx(), "test-question", question);
                modal::end_frame(ui.ctx());
                answer = answer.or(a);
            })
            .drop_without_applying_deltas();
        }
        answer
    }

    #[test]
    fn without_input_the_popup_waits_forever() {
        for q in [unknown(), changed()] {
            let frames = (0..60).map(|i| (i as f64 * 0.05, vec![])).collect();
            assert_eq!(run(&q, frames), None);
        }
    }

    #[test]
    fn a_stray_enter_right_after_the_popup_appears_is_ignored() {
        let enter = || vec![key(Key::Enter)];
        assert_eq!(run(&unknown(), vec![(0.0, enter()), (0.1, enter()), (0.3, enter())]), None);
    }

    #[test]
    fn enter_accepts_an_unknown_key_once_armed() {
        let frames = vec![(0.0, vec![]), (0.4, vec![]), (0.5, vec![key(Key::Enter)])];
        assert_eq!(run(&unknown(), frames), Some(Answer::Always));
    }

    #[test]
    fn enter_declines_a_changed_key_by_default() {
        let frames = vec![(0.0, vec![]), (0.4, vec![]), (0.5, vec![key(Key::Enter)])];
        assert_eq!(run(&changed(), frames), Some(Answer::Decline));
    }

    #[test]
    fn escape_declines() {
        assert_eq!(run(&changed(), vec![(0.0, vec![]), (0.05, vec![key(Key::Escape)])]), Some(Answer::Decline));
        let save = Question::SaveSecret { what: "password".into(), target: "me@host".into() };
        assert_eq!(run(&save, vec![(0.0, vec![]), (0.5, vec![key(Key::Escape)])]), Some(Answer::Decline));
    }

    #[test]
    fn every_question_offers_a_decline_button() {
        let cert = Question::UntrustedCertificate { host: "h:990".into(), error: "self-signed".into(), fingerprint: "AA".into() };
        let save = Question::SaveSecret { what: "secret key".into(), target: "AKIA on s3".into() };
        let unverifiable =
            host(|host, algorithm, fingerprint| Question::UnverifiableHostKey { host, algorithm, fingerprint });
        for q in [unknown(), changed(), unverifiable, cert, save] {
            let c = content(&q);
            assert!(c.buttons.iter().any(|b| b.1 == Answer::Decline), "{}", c.title);
            assert!(c.buttons.iter().any(|b| b.1 == c.default), "{}: default has no button", c.title);
            assert!(c.buttons.iter().any(|b| b.1 == c.main), "{}: main has no button", c.title);
        }
    }
}
