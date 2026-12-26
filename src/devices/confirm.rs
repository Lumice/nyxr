//! A short-lived, masked field. Paste reads text only. Nothing here goes
//! to the editor, its undo history or the system clipboard.
use super::*;
use crate::canvas::{Canvas, Rect};
use crate::net::verify::{Method, Methods, Proof, Purpose, Reply, Ticket};
use crate::view::Face;
use std::time::Instant;
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, Debug)]
pub enum Action {
    One(usize),
    Others,
    Continue,
    Choose(Method),
    SendEmail,
    Submit,
}

impl Method {
    fn label(self) -> &'static str {
        match self {
            Self::Password => "Password",
            Self::Authenticator => "Authenticator",
            Self::Backup => "Backup code",
            Self::Email => "Email code",
        }
    }
}

impl Methods {
    fn choices(&self) -> impl Iterator<Item = Method> {
        [
            (self.password, Method::Password),
            (self.totp, Method::Authenticator),
            (self.backup_codes, Method::Backup),
            (self.email_code, Method::Email),
        ]
        .into_iter()
        .filter_map(|(on, method)| on.then_some(method))
    }
}

pub struct Confirm {
    title: String,
    purpose: Purpose,
    waiting: Option<Instant>,
    challenge: Option<Methods>,
    method: Option<Method>,
    ticket: Option<Ticket>,
    paste: Option<Instant>,
    input: Zeroizing<String>,
    message: &'static str,
}

impl Confirm {
    fn new(title: String, purpose: Purpose) -> Self {
        Self {
            title,
            purpose,
            waiting: None,
            challenge: None,
            method: None,
            ticket: None,
            paste: None,
            input: Zeroizing::new(String::with_capacity(1024)),
            message: "",
        }
    }

    fn choose(&mut self, method: Method) {
        self.paste = None;
        self.input.zeroize();
        self.method = Some(method);
        self.message = "";
    }

    fn editing(&self) -> bool {
        self.waiting.is_none() && self.method.is_some() && (self.method != Some(Method::Email) || self.ticket.is_some())
    }

    fn type_key(&mut self, key: K, text: &str, ctrl: bool) {
        if !self.editing() {
            return;
        }
        self.paste = None;
        if ctrl && key == K::Back {
            self.input.zeroize();
        } else if key == K::Back {
            if let Some((i, _)) = self.input.char_indices().next_back() {
                self.input[i..].zeroize();
                self.input.truncate(i);
            }
        } else if key == K::Char && !ctrl {
            if text.chars().any(char::is_control) {
                return;
            }
            if self.input.len() + text.len() > 1024 {
                self.input.zeroize();
                self.message = "Too long. Enter it again.";
                return;
            }
            self.input.push_str(text);
        } else {
            return;
        }
        self.message = "";
    }

    fn answer(&mut self) -> Option<Proof> {
        let method = self.method?;
        let n = self.input.chars().count();
        let problem = match method {
            Method::Password if !(8..=256).contains(&n) => "Enter 8 to 256 characters.",
            Method::Email if n != 6 || !self.input.bytes().all(|c| c.is_ascii_digit()) => {
                "Enter the six digits from the email."
            }
            Method::Authenticator | Method::Backup if !(1..=32).contains(&n) => "Enter your code.",
            _ => "",
        };
        if !problem.is_empty() {
            self.message = problem;
            self.input.zeroize();
            return None;
        }
        let ticket = if method == Method::Email {
            let t = self.ticket.as_ref()?;
            if crate::now() >= t.expires {
                self.expired();
                return None;
            }
            Some(t.value.clone())
        } else {
            None
        };
        let input = std::mem::replace(&mut self.input, Zeroizing::new(String::with_capacity(1024)));
        Some(Proof::Answer(method, input, ticket))
    }

    fn expired(&mut self) {
        self.input.zeroize();
        self.ticket = None;
        self.message = "That code expired. Ask for a new one.";
    }
}

impl App {
    /// Closing to the tray keeps the app alive. Drop the field just as Cancel would.
    pub fn close_verification(&mut self) {
        if matches!(self.popup, Some(Popup::Verify(_))) {
            self.act(Act::Close);
        }
    }

    pub fn confirm_group_leave(&mut self, chan: Id, silent: bool) {
        if self.d.channels.get(&chan).is_some_and(|c| c.kind == 3) {
            let title = format!("Leave {}?", self.d.chan_name(chan));
            let purpose = Purpose::LeaveGroup { chan, silent };
            self.over(Popup::Verify(Box::new(Confirm::new(title, purpose))));
        }
    }

    pub fn verify_key(&mut self, e: KeyIn) {
        let Some(Popup::Verify(f)) = &mut self.popup else { return };
        match e.k {
            K::Char if e.ctrl && e.text.eq_ignore_ascii_case("v") && f.editing() => {
                let at = Instant::now();
                f.paste = Some(at);
                if !self.headless {
                    let tx = self.net.tx.clone();
                    crate::net::spawn("paste", move || tx(Ev::VerifyPaste(at, crate::os::private_text())));
                }
            }
            K::Char | K::Back => {
                let text = Zeroizing::new(e.text);
                f.type_key(e.k, &text, e.ctrl);
                self.keyboard_end();
                self.all();
            }
            K::Esc => self.act(Act::Close),
            _ if self.navigate(&e) => {}
            K::Enter => self.act(Act::EndDevice(Action::Submit)),
            _ => {}
        }
    }

    pub fn pending_paste(&self) -> Option<Instant> {
        let Some(Popup::Verify(f)) = &self.popup else { return None };
        f.paste
    }

    // A clipboard read may finish after cancelling, changing methods or submitting.
    pub fn verify_paste(&mut self, at: Instant, text: Option<Zeroizing<String>>) {
        let Some(Popup::Verify(f)) = &mut self.popup else { return };
        if f.paste != Some(at) || !f.editing() {
            return;
        }
        f.paste = None;
        match text {
            Some(s) if !s.is_empty() && !s.chars().any(char::is_control) => f.type_key(K::Char, &s, false),
            _ => f.message = "Paste a single line of text.",
        }
        self.keyboard_end();
        self.all();
    }

    pub fn end_device(&mut self, action: Action) {
        if matches!(action, Action::One(_) | Action::Others) {
            let Some(Ok(list)) = &self.devices else { return };
            let Some(ids) = super::targets(list, action) else { return };
            let title = match action {
                Action::One(i) => format!("Sign out {}?", list[i].name()),
                _ => format!("Sign out all {} other devices?", ids.len()),
            };
            return self.over(Popup::Verify(Box::new(Confirm::new(title, Purpose::Devices(ids)))));
        }
        let Some(Popup::Verify(f)) = &mut self.popup else { return };
        if f.waiting.is_some() {
            return;
        }
        f.paste = None;
        if let Purpose::LeaveGroup { chan, .. } = f.purpose {
            if !self.d.channels.get(&chan).is_some_and(|c| c.kind == 3) {
                return self.say("That group is no longer available.");
            }
        }
        let proof = match action {
            Action::Continue if f.challenge.is_none() => Proof::Start(match f.purpose {
                Purpose::Devices(_) => self.confirmed.take(),
                Purpose::LeaveGroup { .. } => None,
            }),
            Action::Choose(method) => {
                if f.challenge.as_ref().is_some_and(|m| m.choices().any(|x| x == method)) {
                    f.choose(method);
                }
                return;
            }
            Action::SendEmail if f.method == Some(Method::Email) => {
                if f.ticket.as_ref().is_some_and(|t| crate::now() < t.resend) {
                    f.message = "Wait a little before requesting another code.";
                    return;
                }
                f.input.zeroize();
                Proof::SendEmail
            }
            Action::Submit if f.editing() => {
                let Some(answer) = f.answer() else { return };
                answer
            }
            _ => return,
        };
        let at = Instant::now();
        f.waiting = Some(at);
        f.message = "";
        self.net.confirm(at, f.purpose.clone(), proof, self.headless);
    }

    pub fn verified(&mut self, at: Instant, reply: Reply) {
        let Some(Popup::Verify(f)) = &mut self.popup else { return };
        if f.waiting != Some(at) {
            return;
        }
        f.waiting = None;
        match reply {
            Reply::Done(_) if matches!(f.purpose, Purpose::LeaveGroup { .. }) => {
                self.act(Act::Close);
                self.say("Left the group. Your messages are queued for deletion.");
            }
            Reply::Done(pass) => {
                self.confirmed = pass;
                self.open_settings(crate::me::Page::Account);
                self.say("Signed out. This device is still signed in.");
            }
            Reply::Challenge(methods, expired) => {
                f.ticket = None;
                f.input.zeroize();
                f.method = methods.choices().next();
                let send = f.method == Some(Method::Email) && !methods.webauthn;
                f.challenge = Some(methods);
                if send {
                    self.end_device(Action::SendEmail);
                    return self.all();
                }
                if expired {
                    f.message = "Confirmation expired. Confirm again.";
                }
            }
            Reply::Web => {
                f.method = None;
                f.ticket = None;
                f.challenge = Some(Methods::default());
            }
            Reply::Sent(ticket) => {
                f.ticket = Some(ticket);
                f.message = "Check your email for a six-digit code.";
            }
            Reply::Expired => f.expired(),
            Reply::Incorrect => {
                f.message = match f.method {
                    Some(Method::Password) => "Incorrect password. Try again.",
                    Some(_) => "Incorrect code. Try again.",
                    None => "Close and try again.",
                }
            }
            Reply::Failed(message) => f.message = message,
        }
        self.all();
    }

    pub fn verify_view(&mut self, cv: &mut Canvas, f: &Confirm) {
        let c = self.theme.colors.clone();
        let p = self.px(16.0);
        let w = self.px(500.0).min(self.size.0 - 2 * p);
        let h = self.px(238.0).min(self.size.1 - 2 * p);
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        self.panel(cv, r);
        let x = r.x + p;
        let width = w - 2 * p;
        let row = |i| r.y + p + (h - 2 * p) * i / 10;
        self.txt(cv, &f.title, x, row(1), width, Face::Name, c.bright);
        let height = self.px(32.0);
        let button = |start, end| Rect::new(start, row(8), end - start, height);
        let end = r.right() - p;
        let action = Act::EndDevice;
        let label = match f.purpose {
            Purpose::Devices(_) => "Sign out",
            Purpose::LeaveGroup { .. } => "Delete & leave",
        };
        let mut submit = None;
        if f.waiting.is_some() {
            self.txt(cv, "Waiting for Fluxer…", x, row(4), width, Face::Ui, c.muted);
        } else if let Some(methods) = &f.challenge {
            if let Some(method) = f.method {
                let mut left = x;
                for choice in methods.choices() {
                    let label = choice.label();
                    let tw = (self.tw(label, Face::Ui) + p).min(end - left);
                    let b = Rect::new(left, row(2), tw, self.px(30.0));
                    let current = choice == method;
                    let act = if current { Act::Block } else { action(Action::Choose(choice)) };
                    self.tab(cv, b, label, act, current);
                    left += tw;
                }
                if f.editing() {
                    let dots = "•".repeat(f.input.chars().count());
                    self.field(cv, Rect::new(x, row(4), width, self.px(36.0)), &dots, "");
                    submit = Some((label, action(Action::Submit)));
                    if method == Method::Email {
                        self.button(cv, button(x, x + self.px(94.0)), "Resend", action(Action::SendEmail), false);
                    }
                } else {
                    self.txt(cv, "Send a code to your account email.", x, row(5), width, Face::Ui, c.text);
                    submit = Some(("Send code", action(Action::SendEmail)));
                }
            } else {
                self.txt(cv, "Finish verification in Fluxer’s security settings.", x, row(4), width, Face::Ui, c.text);
                submit = Some(("Open Fluxer", Act::Url(self.net.http.web.clone())));
            }
        } else {
            let (first, second) = match f.purpose {
                Purpose::Devices(_) => ("You’ll need to sign in again there.", "This device will stay signed in."),
                Purpose::LeaveGroup { silent, .. } => (
                    "Permanently delete all my messages in this group.",
                    if silent { "Leave without a notice." } else { "Everyone will see that I left." },
                ),
            };
            self.txt(cv, first, x, row(3), width, Face::Ui, c.text);
            self.txt(cv, second, x, row(5), width, Face::Ui, c.muted);
            submit = Some((label, action(Action::Continue)));
        }
        self.txt(cv, f.message, x, row(7), width, Face::Small, c.muted);
        let split = end - self.px(118.0);
        self.button(
            cv,
            button(split - self.px(90.0), split - self.px(6.0)),
            if f.waiting.is_some() { "Close" } else { "Cancel" },
            Act::Close,
            false,
        );
        if let Some((label, act)) = submit {
            self.button(cv, button(split, end), label, act, true);
        }
    }
}

#[cfg(test)]
impl App {
    /// Opens the field as if the server had asked for a password.
    pub fn ask_password(&mut self) {
        let mut f = Confirm::new(String::new(), Purpose::Devices(vec![]));
        f.choose(Method::Password);
        self.popup = Some(Popup::Verify(Box::new(f)));
    }

    pub fn typed_secret(&self) -> &str {
        let Some(Popup::Verify(f)) = &self.popup else { panic!() };
        &f.input
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_methods_and_submission_clear_the_field() {
        let mut f = Confirm::new(String::new(), Purpose::Devices(vec![]));
        f.choose(Method::Password);
        f.type_key(K::Char, "test-only", false);
        f.type_key(K::Char, "é", false);
        f.type_key(K::Back, "", false);
        assert!(f.input.as_str() == "test-only");
        f.choose(Method::Backup);
        assert!(f.input.is_empty());
        f.type_key(K::Char, "sample", false);
        assert!(matches!(f.answer(), Some(Proof::Answer(Method::Backup, _, None))));
        assert!(f.input.is_empty());
        f.choose(Method::Password);
        f.type_key(K::Char, "short", false);
        assert!(f.answer().is_none());
        assert!(f.input.is_empty());
    }

    #[test]
    fn all_device_sign_out_choices_fit_their_labels() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::load(), 1.5);
        a.headless = true;
        a.resize(800, 600, 1.5);
        let mut f = Confirm::new(String::new(), Purpose::Devices(vec![]));
        f.challenge =
            Some(Methods { password: true, totp: true, backup_codes: true, email_code: true, webauthn: false });
        f.choose(Method::Password);
        let mut pixels = vec![0; 800 * 600];
        for theme in ["wired", "print"] {
            a.set_theme(theme);
            a.hits.clear();
            a.verify_view(&mut Canvas { buf: &mut pixels, w: 800, clip: Rect::new(0, 0, 800, 600) }, &f);
            for hit in std::mem::take(&mut a.hits) {
                if let Act::EndDevice(Action::Choose(method)) = hit.act {
                    assert!(a.tw(method.label(), Face::Ui) <= hit.r.w, "{theme} {method:?}");
                }
            }
        }
    }
}
