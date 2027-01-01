//! E-mail notifications: a person with no browser subscribed to
//! notifications ([`crate::push`]) gets each of their runs' news ([`crate::notify`]) by e-mail, at
//! their account's email, for the kinds they chose.
//!
//! - **The mail server** is `[smtp]`'s ([`crate::config::Smtp`]), or when the config names none,
//!   the one an admin set in the app
//!   ([`crate::mail_api`]), read at each mail with its password from the vault ([`server`]): a
//!   change needs no restart. The dialer dials it, and only it, by the targets' destination
//!   policy, as an LLM provider is: the operator named it ([`Egress::mail`]). `starttls` (the default) says `STARTTLS` before anything else and refuses
//!   a server that doesn't offer it; `tls` is TLS from the first byte; `none` is plain SMTP, for a
//!   relay on this machine, and never with a user. TLS trusts the web PKI's roots. With a user,
//!   Salsa signs in with `AUTH PLAIN`, over TLS alone.
//! - **To whom:** the run's owner's email, when the identity provider said it is verified, and
//!   only a plain address ([`Recipient::parse`]): no header or command can be made of it. A
//!   service principal, and `--dev`'s person, have none, and get no mail.
//! - **What a mail says:** the note's title as its subject, and its body: the run's name, its
//!   target, what it needs, and the link to where it is answered, at the server's public URL. The
//!   same words as the push ([`Note`]): never a held action's words, a secret or a screenshot.
//!   Plain text, UTF-8, base64.
//! - **The server's own news** ([`crate::notify::server`], its disk near its end) goes to every admin
//!   and sysadmin, with a browser or without.
//! - **Nothing is retried**, and nothing is queued: a server that refuses or isn't there within
//!   [`TIMEOUT`] is logged (`notification not mailed`), never with the address.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

use crate::AppState;
use crate::config::{Recipient, Smtp, SmtpSecurity};
use crate::notify::Note;
use crate::oauth::cimd::Egress;

/// How long one mail may take, the dial and every exchange.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(20);
/// The longest reply the edge reads from the server, every line of it.
const MAX_REPLY: usize = 16 * 1024;

/// The mail server mail goes out through now: `[smtp]`'s when the config names one, else the
/// one an admin set in the app, with its password from the vault; `None` for neither. The error
/// says why the app's can't be used (never with the password).
pub(crate) async fn server(state: &AppState) -> Result<Option<Smtp>, String> {
    if let Some(smtp) = &state.config.targets.smtp {
        return Ok(Some(smtp.clone()));
    }
    let row = state
        .db
        .run(|s| s.mail_server())
        .await
        .map_err(|e| format!("reading the mail server: {e:#}"))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let settings = row.settings;
    let security = SmtpSecurity::parse(&settings.security).ok_or_else(|| {
        format!(
            "the mail server's security {:?} is none of starttls, tls and none",
            settings.security
        )
    })?;
    let password = match &settings.user {
        None => None,
        Some(_) => match state.keys.mail_password().await {
            Ok(Some(p)) => Some(std::sync::Arc::new(salsa_control::oidc::ClientSecret::new(
                p.expose().to_vec(),
            ))),
            Ok(None) => return Err("the vault holds no password for the mail server's user".into()),
            Err(e) => return Err(format!("the mail server's password: {e}")),
        },
    };
    Ok(Some(Smtp {
        host: settings.host,
        port: settings.port,
        security,
        user: settings.user,
        password,
        from: settings.from,
    }))
}

/// The verified, plain email address of the person `id`, if they have one.
async fn verified_email(state: &AppState, id: &str) -> anyhow::Result<Option<String>> {
    let who = id.to_owned();
    let user = state.db.run(move |s| s.user(&who)).await?;
    Ok(user
        .filter(|u| u.email_verified)
        .and_then(|u| u.email)
        .filter(|e| matches!(Recipient::parse(e), Some(Recipient::Address(_)))))
}

/// Mails `note` to `owner`, if a mail server is set up and they have a verified email.
pub(crate) async fn notify(state: &AppState, owner: &str, note: &Note) {
    let smtp = match server(state).await {
        Ok(Some(smtp)) => smtp,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(owner, kind = note.kind, "notification not mailed: {e}");
            return;
        }
    };
    let to = match verified_email(state, owner).await {
        Ok(to) => to,
        Err(e) => {
            tracing::warn!(owner, kind = note.kind, "notify: reading the person: {e:#}");
            return;
        }
    };
    let Some(to) = to else {
        tracing::debug!(
            owner,
            kind = note.kind,
            "notify: no browser subscribed, and no verified email to mail"
        );
        return;
    };
    let Some(egress) = state.runs.egress.clone() else {
        tracing::warn!(owner, "notify: this edge has no egress to mail through");
        return;
    };
    let public = state.public_url();
    let host = hello_name(public);
    // An address's literal (`[127.0.0.1]`, `[IPv6:::1]`) is a Message-ID's right side as it is.
    let id = format!("<{}@{host}>", salsa_ipc::random_id::<16>(""));
    let message = message(
        &smtp.from,
        &to,
        &note.title,
        &text_of(note, public),
        salsa_control::store::now(),
        &id,
    );
    let sent = tokio::time::timeout(
        TIMEOUT,
        deliver(egress.as_ref(), &smtp, &[], &host, &to, &message),
    )
    .await
    .unwrap_or_else(|_| Err(format!("no answer within {} s", TIMEOUT.as_secs())));
    match sent {
        Ok(()) => tracing::info!(owner, kind = note.kind, "notification mailed"),
        Err(e) => {
            let e = without_address(&e, &to);
            tracing::warn!(owner, kind = note.kind, "notification not mailed: {e}")
        }
    }
}

/// What [`test`] did: whether the mail server took the mail, to whom, and what to tell the admin.
pub(crate) struct Tested {
    pub(crate) sent: bool,
    pub(crate) to: Option<String>,
    pub(crate) message: String,
}

/// The subject of a test mail.
pub(crate) const TEST_SUBJECT: &str = "A test mail from Salsa";

/// Mails a test mail to `principal`'s own verified email now, through the mail server in use
/// ([`server`]), and says what came of it: the server's refusal, a TLS failure, or why none was
/// sent (no mail server, no verified email). Logged, never with the address.
pub(crate) async fn test(state: &AppState, principal: &salsa_control::Principal) -> Tested {
    let failed = |to: Option<String>, message: String| {
        tracing::info!(admin = principal.id(), "test mail not sent: {message}");
        Tested {
            sent: false,
            to,
            message,
        }
    };
    let smtp = match server(state).await {
        Ok(Some(smtp)) => smtp,
        Ok(None) => {
            return failed(
                None,
                "No mail server is set up: set one here, or [smtp] in the server's config.".into(),
            );
        }
        Err(e) => return failed(None, format!("The mail server can't be used: {e}.")),
    };
    let to = match principal {
        salsa_control::Principal::User(id) => match verified_email(state, id).await {
            Ok(to) => to,
            Err(e) => return failed(None, format!("Reading your account: {e:#}.")),
        },
        _ => None,
    };
    let Some(to) = to else {
        return failed(
            None,
            "You have no verified email to send it to: your identity provider gives Salsa your \
             email, and says whether it is verified."
                .into(),
        );
    };
    let Some(egress) = state.runs.egress.clone() else {
        return failed(
            Some(to),
            "This server has no egress to mail through.".into(),
        );
    };
    let public = state.public_url();
    let host = hello_name(public);
    let id = format!("<{}@{host}>", salsa_ipc::random_id::<16>(""));
    let text = format!(
        "This is a test mail from Salsa at {public}, sent from its admin settings.\n\n\
         Mail through {}:{} works: a person with no browser that shows notifications gets \
         their runs' news this way.\n",
        smtp.host, smtp.port
    );
    let message = message(
        &smtp.from,
        &to,
        TEST_SUBJECT,
        &text,
        salsa_control::store::now(),
        &id,
    );
    let sent = tokio::time::timeout(
        TIMEOUT,
        deliver(egress.as_ref(), &smtp, &[], &host, &to, &message),
    )
    .await
    .unwrap_or_else(|_| Err(format!("no answer within {} s", TIMEOUT.as_secs())));
    match sent {
        Ok(()) => {
            tracing::info!(admin = principal.id(), "test mail sent");
            Tested {
                sent: true,
                message: format!(
                    "Sent to {to} through {}:{}: the mail server took it.",
                    smtp.host, smtp.port
                ),
                to: Some(to),
            }
        }
        Err(e) => {
            tracing::info!(
                admin = principal.id(),
                "test mail not sent: {}",
                without_address(&e, &to)
            );
            Tested {
                sent: false,
                message: format!("Not sent: {e}."),
                to: Some(to),
            }
        }
    }
}

/// `error` without the address `to`, as given or lowercase: a server's refusal often says the
/// recipient (`550 5.1.1 <alice@example.com>: no such user`), and the log never does.
fn without_address(error: &str, to: &str) -> String {
    const SHOWN: &str = "<the person's address>";
    error
        .replace(to, SHOWN)
        .replace(&to.to_ascii_lowercase(), SHOWN)
}

/// A mail's text: the note's body, the link to where it is answered, and why Salsa mailed it: the
/// person chose it, or (the server's disk, [`crate::notify::server`]) they administer the server.
pub(crate) fn text_of(note: &Note, public: &str) -> String {
    let why = if note.kind == "server" {
        "you are an admin of this server"
    } else {
        "you chose it in Preferences, and no browser of yours has notifications on"
    };
    format!(
        "{}\n\nOpen it in Salsa: {}{}\n\n-- \nSalsa mails you this because {why}.\n",
        note.body,
        public.trim_end_matches('/'),
        note.url
    )
}

/// The name this server says `EHLO` with: its public URL's host, an address as a literal.
fn hello_name(public: &str) -> String {
    match url::Url::parse(public)
        .ok()
        .and_then(|u| u.host().map(|h| h.to_owned()))
    {
        Some(url::Host::Domain(d)) => d,
        Some(url::Host::Ipv4(ip)) => format!("[{ip}]"),
        Some(url::Host::Ipv6(ip)) => format!("[IPv6:{ip}]"),
        None => "localhost".into(),
    }
}

/// The message (RFC 5322), its lines ending CRLF: plain UTF-8 text, base64, so that no line of it
/// is a lone `.` or longer than 78 characters.
pub(crate) fn message(
    from: &str,
    to: &str,
    subject: &str,
    text: &str,
    now: i64,
    id: &str,
) -> Vec<u8> {
    let subject = if subject.is_ascii() && !subject.contains(['\r', '\n']) {
        subject.to_owned()
    } else {
        format!("=?utf-8?B?{}?=", STANDARD.encode(subject))
    };
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let body = STANDARD.encode(text);
    let mut out = format!(
        "From: Salsa <{from}>\r\nTo: <{to}>\r\nSubject: {subject}\r\nDate: {}\r\nMessage-ID: {id}\r\n\
         MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Transfer-Encoding: base64\r\nAuto-Submitted: auto-generated\r\n\r\n",
        date(now)
    );
    for line in body.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(line).unwrap_or_default());
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// `now` (Unix seconds) as RFC 5322 has a date: `Tue, 01 Dec 2026 09:05:03 +0000`.
fn date(now: i64) -> String {
    // `YYYY-MM-DDTHH:MM:SSZ`, by the calendar the store's times use.
    let t = salsa_ipc::time::rfc3339(now);
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month: usize = t[5..7].parse().unwrap_or(1);
    format!(
        "{}, {} {} {} {} +0000",
        DAYS[now.div_euclid(86_400).rem_euclid(7) as usize],
        &t[8..10],
        MONTHS[month - 1],
        &t[..4],
        &t[11..19]
    )
}

/// Sends `message` to `to` through `smtp`'s server, dialed by `egress`, saying `EHLO hello`.
/// TLS trusts the web PKI's roots and `extra_roots` (a test's).
pub(crate) async fn deliver(
    egress: &dyn Egress,
    smtp: &Smtp,
    extra_roots: &[CertificateDer<'static>],
    hello: &str,
    to: &str,
    message: &[u8],
) -> Result<(), String> {
    let tcp = egress.mail().await.map_err(|r| {
        format!(
            "the dialer refused the mail server ({}): {}",
            r.reason, r.detail
        )
    })?;
    let tls = || -> Result<_, String> {
        let config = salsa_control::oidc::http::tls_client_config(extra_roots)
            .map_err(|e| format!("TLS: {e}"))?;
        let name = ServerName::try_from(smtp.host.clone())
            .map_err(|e| format!("the mail server's host: {e}"))?;
        Ok((
            tokio_rustls::TlsConnector::from(std::sync::Arc::new(config)),
            name,
        ))
    };
    let shown = format!("{}:{}", smtp.host, smtp.port);
    match smtp.security {
        SmtpSecurity::None => session(Wire::new(tcp), smtp, hello, to, message, false).await,
        SmtpSecurity::Tls => {
            let (connector, name) = tls()?;
            let stream = connector
                .connect(name, tcp)
                .await
                .map_err(|e| format!("TLS with {shown}: {e}"))?;
            session(Wire::new(stream), smtp, hello, to, message, false).await
        }
        SmtpSecurity::Starttls => {
            let mut wire = Wire::new(tcp);
            wire.expect(None, &[220], "its greeting").await?;
            let offers = wire
                .expect(Some(&format!("EHLO {hello}")), &[250], "EHLO")
                .await?;
            if !offers.iter().any(|l| l.eq_ignore_ascii_case("STARTTLS")) {
                return Err(format!("{shown} doesn't offer STARTTLS"));
            }
            wire.expect(Some("STARTTLS"), &[220], "STARTTLS").await?;
            // What came after the 220 came before TLS: a man in the middle's, never to be read
            // as the server's.
            if !wire.buf.is_empty() {
                return Err(format!("{shown} said more before TLS began"));
            }
            let (connector, name) = tls()?;
            let stream = connector
                .connect(name, wire.stream)
                .await
                .map_err(|e| format!("TLS with {shown}: {e}"))?;
            session(Wire::new(stream), smtp, hello, to, message, true).await
        }
    }
}

/// The SMTP session after the connection (and TLS): the greeting unless `greeted`, `EHLO`, the
/// sign-in, the envelope, the message and `QUIT`.
async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    mut wire: Wire<S>,
    smtp: &Smtp,
    hello: &str,
    to: &str,
    message: &[u8],
    greeted: bool,
) -> Result<(), String> {
    if !greeted {
        wire.expect(None, &[220], "its greeting").await?;
    }
    wire.expect(Some(&format!("EHLO {hello}")), &[250], "EHLO")
        .await?;
    if let (Some(user), Some(password)) = (&smtp.user, &smtp.password) {
        let mut plain =
            Zeroizing::new(Vec::with_capacity(user.len() + password.expose().len() + 2));
        plain.push(0);
        plain.extend_from_slice(user.as_bytes());
        plain.push(0);
        plain.extend_from_slice(password.expose());
        let line = Zeroizing::new(format!("AUTH PLAIN {}", STANDARD.encode(&*plain)));
        wire.expect(Some(&line), &[235], "AUTH PLAIN (the sign-in)")
            .await?;
    }
    wire.expect(
        Some(&format!("MAIL FROM:<{}>", smtp.from)),
        &[250],
        "MAIL FROM",
    )
    .await?;
    wire.expect(Some(&format!("RCPT TO:<{to}>")), &[250, 251], "RCPT TO")
        .await?;
    wire.expect(Some("DATA"), &[354], "DATA").await?;
    wire.write(message).await?;
    wire.expect(Some("."), &[250], "the message").await?;
    // The mail is the server's now: its answer to QUIT changes nothing.
    let _ = wire.expect(Some("QUIT"), &[221], "QUIT").await;
    Ok(())
}

/// One side of an SMTP conversation: commands out, replies in.
struct Wire<S> {
    stream: S,
    /// What was read and not yet taken as a reply's line.
    buf: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Wire<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.stream
            .write_all(bytes)
            .await
            .map_err(|e| format!("writing to the mail server: {e}"))
    }

    /// Sends `command` (if any), and reads the reply: its lines' text after the code, when its
    /// code is one of `codes`.
    async fn expect(
        &mut self,
        command: Option<&str>,
        codes: &[u16],
        what: &str,
    ) -> Result<Vec<String>, String> {
        if let Some(command) = command {
            let line = Zeroizing::new(format!("{command}\r\n"));
            self.write(line.as_bytes()).await?;
            self.stream
                .flush()
                .await
                .map_err(|e| format!("writing to the mail server: {e}"))?;
        }
        let (code, lines) = self.reply().await?;
        if codes.contains(&code) {
            Ok(lines)
        } else {
            let said: String = lines.join(" ").chars().take(200).collect();
            Err(format!(
                "the mail server answered {what} with {code} {said}"
            ))
        }
    }

    /// One reply: lines `NNN-text`, then `NNN text`.
    async fn reply(&mut self) -> Result<(u16, Vec<String>), String> {
        let mut lines = Vec::new();
        let mut read = 0;
        loop {
            let Some(end) = self.buf.iter().position(|&b| b == b'\n') else {
                if read + self.buf.len() > MAX_REPLY {
                    return Err("the mail server's reply is too long".into());
                }
                let mut chunk = [0u8; 1024];
                let n = self
                    .stream
                    .read(&mut chunk)
                    .await
                    .map_err(|e| format!("reading from the mail server: {e}"))?;
                if n == 0 {
                    return Err("the mail server closed the connection".into());
                }
                self.buf.extend_from_slice(&chunk[..n]);
                continue;
            };
            let line: Vec<u8> = self.buf.drain(..=end).collect();
            read += line.len();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\r', '\n']);
            let code = line
                .get(..3)
                .and_then(|c| c.parse::<u16>().ok())
                .filter(|c| (200..600).contains(c))
                .ok_or_else(|| {
                    let shown: String = line.chars().take(80).collect();
                    format!("the mail server said {shown:?}, not a reply")
                })?;
            let more = line.as_bytes().get(3) == Some(&b'-');
            lines.push(line.get(4..).unwrap_or("").to_owned());
            if !more {
                return Ok((code, lines));
            }
        }
    }
}

#[cfg(test)]
mod tests;
