//! Account verification uses a dedicated request path. No redirects, retries, or server
//! text in errors. Keep the confirmation header on this account and API only.
use super::*;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const HEADER: &str = "X-Fluxer-Sudo-Mode-JWT";
const OFFLINE: &str = "No reply. Check your connection and refresh the device list.";

pub struct Pass {
    pub until: Instant,
    session: u64,
    token: Zeroizing<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Methods {
    pub password: bool,
    pub webauthn: bool,
    pub totp: bool,
    pub backup_codes: bool,
    pub email_code: bool,
}

impl Pass {
    fn valid(&self, session: u64, now: Instant) -> bool {
        self.session == session && self.until > now
    }
}

pub struct Ticket {
    pub value: Zeroizing<String>,
    pub expires: i64,
    pub resend: i64,
}

#[derive(Clone)]
pub enum Purpose {
    Devices(Vec<String>),
    LeaveGroup { chan: Id, silent: bool },
}

pub enum Reply {
    Done(Option<Pass>),
    Challenge(Methods, bool),
    Sent(Ticket),
    Expired,
    Incorrect,
    Web,
    Failed(&'static str),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Method {
    Password,
    Authenticator,
    Backup,
    Email,
}

pub enum Proof {
    Start(Option<Pass>),
    SendEmail,
    Answer(Method, Zeroizing<String>, Option<Zeroizing<String>>),
}

#[derive(Serialize)]
struct Confirmation<'a> {
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    session_id_hashes: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mfa_method: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mfa_code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    email_code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    email_code_ticket: Option<&'a str>,
}

impl Proof {
    fn body(&self, ids: &[String]) -> Option<Zeroizing<Vec<u8>>> {
        if matches!(self, Self::SendEmail) {
            return Some(Zeroizing::new(b"{}".to_vec()));
        }
        let mut data = Confirmation {
            session_id_hashes: ids,
            password: None,
            mfa_method: None,
            mfa_code: None,
            email_code: None,
            email_code_ticket: None,
        };
        // At most six JSON bytes per input byte. Don't leave earlier allocations behind.
        let mut bytes = ids.iter().map(|s| s.len() + 1).sum::<usize>();
        if let Self::Answer(method, input, ticket) = self {
            bytes += input.len();
            match method {
                Method::Password => data.password = Some(input),
                Method::Authenticator | Method::Backup => {
                    data.mfa_method = Some("totp");
                    data.mfa_code = Some(input);
                }
                Method::Email => {
                    let ticket = ticket.as_ref()?;
                    bytes += ticket.len();
                    data.mfa_method = Some("email_code");
                    data.email_code_ticket = Some(ticket);
                    data.email_code = Some(input);
                }
            }
        }
        let mut buf = Zeroizing::new(Vec::with_capacity(256 + 6 * bytes));
        serde_json::to_writer(&mut *buf, &data).ok()?;
        Some(buf)
    }
}

impl Net {
    pub fn confirm(&self, at: Instant, purpose: Purpose, proof: Proof, headless: bool) {
        let session = self.http.session();
        self.side(move |h| {
            let offline = match purpose {
                Purpose::Devices(_) => OFFLINE,
                Purpose::LeaveGroup { .. } => "No reply. Check your groups before trying again.",
            };
            let result = h.confirm(session, &purpose, proof, headless).unwrap_or(Reply::Failed(offline));
            Some(Ev::Verified(at, result))
        });
    }
}

impl Http {
    fn confirm(&self, session: u64, purpose: &Purpose, proof: Proof, headless: bool) -> Option<Reply> {
        if !(self.api.starts_with("https://") || headless && self.api.starts_with("http://127.0.0.1:")) {
            return Some(Reply::Failed("This action requires a secure connection."));
        }
        let ids: &[String] = match purpose {
            Purpose::Devices(ids) if (1..=100).contains(&ids.len()) => ids,
            Purpose::Devices(_) => return Some(Reply::Failed("Refresh the device list and try again.")),
            Purpose::LeaveGroup { chan: 0, .. } => return Some(Reply::Failed("Group unavailable.")),
            Purpose::LeaveGroup { .. } => &[],
        };
        let token = {
            let auth = self.auth.lock().ok()?;
            if auth.1 != session || auth.0.is_empty() {
                return None;
            }
            Zeroizing::new(auth.0.clone())
        };
        let email = matches!(proof, Proof::SendEmail);
        let api = &self.api;
        let mut req = match purpose {
            _ if email => self.agent.post(format!("{api}/v1/users/@me/sudo/email-code")),
            Purpose::Devices(_) => self.agent.post(format!("{api}/v1/auth/sessions/logout")),
            Purpose::LeaveGroup { chan, silent } => {
                let quiet = if *silent { "&silent=true" } else { "" };
                self.agent.delete(format!("{api}/v1/channels/{chan}?delete_messages=true{quiet}")).force_send_body()
            }
        }
        .config()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .header(KNOW.0, KNOW.1)
        .header("Authorization", token.as_str())
        .header("Content-Type", "application/json");
        let body = proof.body(ids)?;
        let mut pass = match proof {
            Proof::Start(p) => p.filter(|p| p.valid(session, Instant::now())),
            other => {
                drop(other);
                None
            }
        };
        if let Some(p) = &pass {
            let mut value = ureq::http::HeaderValue::from_str(&p.token).ok()?;
            value.set_sensitive(true);
            req = req.header(HEADER, value);
        }
        let mut r = req.send(body.as_slice()).ok()?;
        drop(body);
        let status = r.status().as_u16();
        if status == 204 && !email {
            if let Some(jwt) = r.headers().get(HEADER).and_then(|v| v.to_str().ok()).filter(|s| !s.is_empty()) {
                // Echoing the same header doesn't extend its lifetime.
                if pass.as_ref().is_none_or(|p| p.token.as_str() != jwt) {
                    pass = Some(Pass {
                        token: Zeroizing::new(jwt.to_owned()),
                        session,
                        until: Instant::now() + Duration::from_secs(270),
                    });
                }
            }
            return Some(Reply::Done(pass));
        }
        if status == 429 {
            return Some(Reply::Failed("Too many tries. Wait a while before trying again."));
        }
        let bytes = Zeroizing::new(r.body_mut().with_config().limit(64 << 10).read_to_vec().ok()?);
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Answer {
            code: String,
            methods: Option<Methods>,
            ticket: String,
            code_expires_at: String,
            resend_available_at: String,
        }
        let a = serde_json::from_slice::<Answer>(&bytes).unwrap_or_default();
        if email && status == 200 && !a.ticket.is_empty() {
            return Some(Reply::Sent(Ticket {
                value: Zeroizing::new(a.ticket),
                expires: iso_secs(&a.code_expires_at)?,
                resend: iso_secs(&a.resend_available_at)?,
            }));
        }
        Some(match a.code.as_str() {
            "SUDO_MODE_REQUIRED" if !email => Reply::Challenge(a.methods.unwrap_or_default(), pass.is_some()),
            "INVALID_FORM_BODY" | "INVALID_SIGN_IN_CODE" if !email => Reply::Incorrect,
            "SIGN_IN_CODE_EXPIRED" | "UNKNOWN_SIGN_IN_TICKET" => Reply::Expired,
            "SUDO_SECOND_FACTOR_REQUIRED" | "PASSKEY_CONFIRMATION_REQUIRED" | "EMAIL_CODES_UNAVAILABLE" => Reply::Web,
            "UNAUTHORIZED" if status == 401 => {
                self.rejected(&token);
                Reply::Failed("Sign in again.")
            }
            _ if email => Reply::Failed("Could not send a code. Try again later."),
            _ if matches!(purpose, Purpose::LeaveGroup { .. }) => {
                Reply::Failed("Could not confirm leaving. Check your groups.")
            }
            _ => Reply::Failed("Could not confirm sign-out. Refresh devices and try again."),
        })
    }
}

#[test]
fn confirmation_only_lasts_for_this_session() {
    let now = Instant::now();
    let pass = Pass { session: 4, token: Zeroizing::new("mock".into()), until: now + Duration::from_secs(270) };
    assert!(pass.valid(4, now));
    assert!(!pass.valid(5, now));
    assert!(!pass.valid(4, pass.until));
}
