//! Tickets: one SWP connection's authorization for one attachment, as
//! PASETO v4.public signed by a key that lives only in this process, bound to the client's P-256
//! key, valid for 60 s and spent at first use. Launch codes hand them to the page.
//!
//! A ticket is checked in a fixed order, and nothing in it is trusted before its signature
//! verifies.

pub mod paseto;
pub mod pop;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use crate::Principal;
use crate::keyring::{KeyRing, Unverified};
#[cfg(test)]
use crate::keyring::{Keys, public};
use crate::oidc::Clock;
use crate::pending::{Pending, TooMany};
use crate::replay::ReplaySet;
use crate::shared::{Memory, Shared};
use crate::store::{parse_rfc3339, rfc3339};

pub use pop::{Jwk, POP_V1, TRANSPORT_WEBTRANSPORT, TRANSPORT_WSS, pop_input};

/// How long a ticket lives.
pub const TICKET_TTL_S: i64 = 60;
/// How often the signing key is replaced.
pub const TICKET_KEY_ROTATION_S: i64 = 3600;
/// How long a launch code lives.
pub const LAUNCH_CODE_TTL_S: i64 = 30;
/// Launch codes held at once.
pub const MAX_LAUNCHES: usize = 10_000;
/// The longest ticket, in bytes.
pub const MAX_TICKET_LEN: usize = 4096;
/// The implicit assertion every ticket is signed with.
pub const IMPLICIT: &[u8] = b"salsa-ticket-v1";
/// How far in the future `iat` may be.
pub const IAT_SKEW_S: i64 = 5;
/// The longest `target`, `sid` or `vid`, and launch value, in bytes.
pub const MAX_NAME_LEN: usize = 128;

/// What a ticket lets its connection attach to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Attachment {
    /// Open a session on a target.
    Open { target: String },
    /// Join a session as a viewer.
    Join { session: String },
    /// Resume a viewer slot.
    Resume { session: String, viewer: String },
    /// Watch an agent's desktop session from a live view: minted only by the app-only
    /// MCP tool `live_view_ticket`, for the agent's own principal, and good only at `/swp/live`;
    /// or, as an embed ticket (the embed kit), by `POST /api/v1/embed/tickets` for a session the
    /// principal's agent drives, and good only where embed tickets are.
    View { session: String },
}

impl Attachment {
    /// The ticket's `act`.
    pub fn act(&self) -> &'static str {
        match self {
            Self::Open { .. } => "open",
            Self::Join { .. } => "join",
            Self::Resume { .. } => "resume",
            Self::View { .. } => "view",
        }
    }
}

/// Why a ticket was refused, in the order the checks run, plus a failed proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Missing,
    Malformed,
    Signature,
    Claims,
    Expired,
    Audience,
    Replayed,
    /// Its use couldn't be recorded, or another node's key may have signed it and the store
    /// couldn't say: the store is away. The same ticket may pass once it is back.
    StoreAway,
    /// Its use couldn't be recorded: the store failed otherwise.
    Unrecorded,
    Proof,
    /// The ticket's act isn't the endpoint's: a `view` ticket anywhere but
    /// `/swp/live`, or any other there.
    Endpoint,
    /// An embed ticket from an origin `[embed] origins` doesn't list, or another ticket from one
    /// it lists.
    EmbedOrigin,
    /// An embed ticket of a principal that is killed: at the handshake, or
    /// at the attachment of a connection welcomed before the kill.
    Killed,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Malformed => "malformed",
            Self::Signature => "signature",
            Self::Claims => "claims",
            Self::Expired => "expired",
            Self::Audience => "audience",
            Self::Replayed => "replayed",
            Self::StoreAway => "store_away",
            Self::Unrecorded => "unrecorded",
            Self::Proof => "proof",
            Self::Endpoint => "endpoint",
            Self::EmbedOrigin => "embed_origin",
            Self::Killed => "killed",
        }
    }
}

/// A refusal: its reason, and the `jti` once the signature has verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub reason: Reason,
    pub jti: Option<String>,
}

impl Refused {
    fn new(reason: Reason) -> Self {
        Self { reason, jti: None }
    }
}

/// A ticket that passed every check, and is now spent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub principal: Principal,
    pub attachment: Attachment,
    pub jwk: Jwk,
    pub jti: String,
    pub expires_at: i64,
    /// An embed ticket's `embed.user`: the embedder's user, for whom its
    /// service principal attaches. None for every other ticket.
    pub embed: Option<String>,
    /// Its `embed.control`: its slot, a view's or a view's resume's, may take the session over
    /// (`agent_session_lease`). False for every other ticket: a view watches.
    pub embed_control: bool,
    /// Its `aud`: the edge that signed it, which the connection's proof is made for, whichever
    /// node of the cluster it reaches.
    pub edge: String,
    /// Its `login`: the id of the sign-in (`ls-…`, [`crate::sessions::login_session_id`]) whose
    /// launch made it, in a person's ticket from the app. Its connection lasts as long as that
    /// sign-in does. None for every other ticket.
    pub login: Option<String>,
    /// Its `unlisted` (invisible monitoring): a join by an admin whose slot isn't listed in the
    /// session's participant list. False for every other ticket.
    pub unlisted: bool,
}

/// A ticket just minted. No `Debug`: it holds the ticket.
pub struct Minted {
    pub ticket: Zeroizing<String>,
    pub jti: String,
    /// The thumbprint of the key it is bound to.
    pub jkt: String,
    pub expires_at: i64,
}

/// This edge's tickets: its id, its signing keys and the `jti`s spent. No `Debug`: it holds the
/// signing key, which is never written, logged or sent.
pub struct Tickets {
    edge: String,
    /// `--dev`: tickets are the dev user's.
    dev: bool,
    clock: Arc<dyn Clock>,
    /// Rotated hourly; a replaced key verifies for a ticket's life.
    keys: KeyRing,
    /// Spent `jti`s, until their `exp`: the cluster's.
    spent: ReplaySet,
}

impl Tickets {
    /// A new edge id and signing key, in this process alone: for tests. `dev` says which kind of
    /// `sub` its tickets carry.
    pub fn new(clock: Arc<dyn Clock>, dev: bool) -> Self {
        Self::on(Arc::new(Memory::default()), clock, dev)
    }

    /// [`Self::new`], its key published to `shared` and its `jti`s spent there, so that every
    /// node of the cluster takes its tickets once.
    pub fn on(shared: Arc<dyn Shared>, clock: Arc<dyn Clock>, dev: bool) -> Self {
        let edge = salsa_ipc::random_id::<12>("e-");
        Self {
            keys: KeyRing::new(
                shared.clone(),
                &edge,
                clock.clone(),
                "ticket",
                TICKET_KEY_ROTATION_S,
                TICKET_TTL_S,
            ),
            edge,
            dev,
            clock,
            spent: ReplaySet::new(shared, "jti"),
        }
    }

    /// This edge's id: `e-` + 24 hex, new at every start. A ticket names the edge that signed it
    /// as its audience; any node of the cluster takes it.
    pub fn edge(&self) -> &str {
        &self.edge
    }

    /// The keys, rotated first when they are due: for tests.
    #[cfg(test)]
    fn keys(&self) -> std::sync::MutexGuard<'_, Keys> {
        self.keys.keys()
    }

    /// Rotates the signing key when it is due, and forgets the spent `jti`s that have expired:
    /// the edge calls this now and then, so that a key doesn't outlive its hour by much when no
    /// ticket is minted.
    pub fn tidy(&self) {
        self.keys.tidy();
        self.spent.tidy(self.clock.now());
    }

    /// Signs `claims` with the current key.
    fn sign(&self, claims: &Value) -> String {
        self.keys.sign(claims.to_string().as_bytes(), IMPLICIT)
    }

    /// A ticket for `principal` to make `attachment`, bound to `jwk`.
    pub fn mint(&self, principal: &Principal, attachment: &Attachment, jwk: &Jwk) -> Minted {
        self.mint_with(principal, attachment, jwk, None, None, false)
    }

    /// A ticket a launch made: [`Self::mint`]'s, with the launch's sign-in as its `login` when it
    /// has one (a person's, in login mode; [`login_id`]'s form).
    pub fn mint_launched(&self, launch: &Launch, jwk: &Jwk) -> Minted {
        let login = launch
            .login
            .as_deref()
            .filter(|l| login_id(l) && matches!(launch.principal, Principal::User(_)));
        // Only a person's join is unlisted (invisible monitoring).
        let unlisted = launch.unlisted
            && matches!(launch.attachment, Attachment::Join { .. })
            && matches!(launch.principal, Principal::User(_));
        self.mint_with(
            &launch.principal,
            &launch.attachment,
            jwk,
            None,
            login,
            unlisted,
        )
    }

    /// An embed ticket: `principal`'s, for the embedder's `user`, to open,
    /// resume or view (the embed kit), with `control` of what a view or its resume shows, if the
    /// embedder gives it. `None` for a join, an open with `control`, or a user that `embed_user`
    /// refuses: none would pass `accept`.
    pub fn mint_embed(
        &self,
        principal: &Principal,
        attachment: &Attachment,
        jwk: &Jwk,
        user: &str,
        control: bool,
    ) -> Option<Minted> {
        if !embeds(attachment, control) || !embed_user(user) {
            return None;
        }
        let embed = Some((user, control));
        Some(self.mint_with(principal, attachment, jwk, embed, None, false))
    }

    fn mint_with(
        &self,
        principal: &Principal,
        attachment: &Attachment,
        jwk: &Jwk,
        embed: Option<(&str, bool)>,
        login: Option<&str>,
        unlisted: bool,
    ) -> Minted {
        let iat = self.clock.now();
        let exp = iat + TICKET_TTL_S;
        let jti = crate::oauth::new_jti();
        let mut claims = json!({
            "aud": self.edge,
            "sub": principal.id(),
            "jti": jti,
            "iat": rfc3339(iat),
            "exp": rfc3339(exp),
            "act": attachment.act(),
        });
        let object = claims.as_object_mut().expect("claims are an object");
        match attachment {
            Attachment::Open { target } => {
                object.insert("target".into(), target.as_str().into());
            }
            Attachment::Join { session } | Attachment::View { session } => {
                object.insert("sid".into(), session.as_str().into());
            }
            Attachment::Resume { session, viewer } => {
                object.insert("sid".into(), session.as_str().into());
                object.insert("vid".into(), viewer.as_str().into());
            }
        }
        object.insert("cnf".into(), json!({ "jwk": jwk.to_value() }));
        if let Some((user, control)) = embed {
            let mut embed = json!({ "user": user });
            if control {
                embed["control"] = true.into();
            }
            object.insert("embed".into(), embed);
        }
        if let Some(login) = login {
            object.insert("login".into(), login.into());
        }
        if unlisted {
            object.insert("unlisted".into(), true.into());
        }
        Minted {
            ticket: Zeroizing::new(self.sign(&claims)),
            jti,
            jkt: jwk.thumbprint(),
            expires_at: exp,
        }
    }

    /// Signs `claims` as a ticket, whatever they are: for tests of the checks.
    #[cfg(any(test, feature = "test-support"))]
    pub fn sign_claims(&self, claims: &Value) -> String {
        self.sign(claims)
    }

    /// Checks a `Hello`'s ticket in order, and spends it when it passes. The first
    /// failure is the reason.
    pub fn accept(&self, ticket: Option<&str>) -> Result<Ticket, Refused> {
        let token = ticket.ok_or(Refused::new(Reason::Missing))?;
        let (message, signer) = self.verify(token)?;
        let claims = self.claims(&message).ok_or(Refused::new(Reason::Claims))?;
        let ticket = claims.ticket;
        let refused = |reason| Refused {
            reason,
            jti: Some(ticket.jti.clone()),
        };
        let now = self.clock.now();
        if now >= ticket.expires_at {
            return Err(refused(Reason::Expired));
        }
        if claims.aud != signer {
            return Err(refused(Reason::Audience));
        }
        match self
            .spent
            .first_use(ticket.jti.as_bytes(), ticket.expires_at)
        {
            Ok(true) => {}
            Ok(false) => return Err(refused(Reason::Replayed)),
            Err(crate::replay::Unrecorded::Away) => return Err(refused(Reason::StoreAway)),
            Err(crate::replay::Unrecorded::Failed) => return Err(refused(Reason::Unrecorded)),
        }
        Ok(ticket)
    }

    /// The session a ticket joins, resumes or views, when it is a good one not yet expired:
    /// where its connection goes. Neither spent nor checked against replay: the
    /// node the connection is carried to checks the whole ticket, and spends it.
    pub fn session_of(&self, ticket: &str) -> Option<String> {
        match self.attachment_of(ticket)? {
            Attachment::Open { .. } => None,
            Attachment::Join { session }
            | Attachment::Resume { session, .. }
            | Attachment::View { session } => Some(session),
        }
    }

    /// What `ticket` attaches to, its signature and expiry checked, not spent: an open's target,
    /// which a full node hands to one with room, or a session.
    pub fn attachment_of(&self, ticket: &str) -> Option<Attachment> {
        let (message, signer) = self.verify(ticket).ok()?;
        let claims = self.claims(&message)?;
        if claims.aud != signer || self.clock.now() >= claims.ticket.expires_at {
            return None;
        }
        Some(claims.ticket.attachment)
    }

    /// Steps 2 and 3: the token's form, and its signature by a key of this edge's or another
    /// node's: with whose.
    fn verify(&self, token: &str) -> Result<(Vec<u8>, String), Refused> {
        self.keys
            .verify(token, MAX_TICKET_LEN, IMPLICIT)
            .map_err(|e| {
                Refused::new(match e {
                    Unverified::Malformed => Reason::Malformed,
                    Unverified::Signature => Reason::Signature,
                    Unverified::StoreAway => Reason::StoreAway,
                })
            })
    }

    /// Step 4: exactly the claims for the `act`, with `sub` of this mode's kind, a P-256
    /// `cnf.jwk`, `exp` − `iat` of at most 60 s, and `iat` at most 5 s ahead.
    fn claims(&self, message: &[u8]) -> Option<Claims> {
        let Value::Object(claims) = serde_json::from_slice(message).ok()? else {
            return None;
        };
        let text = |name: &str| claims.get(name)?.as_str();
        let name = |member: &str| name_in(&claims, member);
        let (attachment, members): (_, &[&str]) = match text("act")? {
            "open" => (
                Attachment::Open {
                    target: name("target")?,
                },
                &["target"],
            ),
            "join" => (
                Attachment::Join {
                    session: name("sid")?,
                },
                &["sid"],
            ),
            "resume" => (
                Attachment::Resume {
                    session: name("sid")?,
                    viewer: name("vid")?,
                },
                &["sid", "vid"],
            ),
            "view" => (
                Attachment::View {
                    session: name("sid")?,
                },
                &["sid"],
            ),
            _ => return None,
        };
        const COMMON: [&str; 7] = ["aud", "sub", "jti", "iat", "exp", "act", "cnf"];
        // An embed ticket has one more claim, `embed: {user}`, and only an
        // open, a resume or a view (the embed kit) has it; with `control: true` beside the user, a
        // resume or a view alone.
        let embed = match claims.get("embed") {
            None => None,
            Some(Value::Object(embed)) => {
                let user = embed.get("user")?.as_str()?;
                let control = match embed.get("control") {
                    None => false,
                    Some(Value::Bool(true)) => true,
                    Some(_) => return None,
                };
                if embed.len() != 1 + usize::from(control)
                    || !embed_user(user)
                    || !embeds(&attachment, control)
                {
                    return None;
                }
                Some((user.to_owned(), control))
            }
            Some(_) => return None,
        };
        // A person's ticket from the app has one more,
        // `login`, the sign-in that launched it (`ls-` and 16 hex digits); no other ticket has it.
        let login = match claims.get("login") {
            None => None,
            Some(Value::String(login)) if login_id(login) && embed.is_none() && !self.dev => {
                Some(login.clone())
            }
            Some(_) => return None,
        };
        // Invisible monitoring: an admin's unlisted join has one more, `unlisted: true`; only a
        // person's join in login mode has it.
        let unlisted = match claims.get("unlisted") {
            None => false,
            Some(Value::Bool(true))
                if matches!(attachment, Attachment::Join { .. })
                    && embed.is_none()
                    && !self.dev =>
            {
                true
            }
            Some(_) => return None,
        };
        let extra =
            usize::from(embed.is_some()) + usize::from(login.is_some()) + usize::from(unlisted);
        if claims.len() != COMMON.len() + members.len() + extra
            || !COMMON
                .iter()
                .chain(members)
                .all(|m| claims.contains_key(*m))
        {
            return None;
        }
        let view = matches!(attachment, Attachment::View { .. });
        let principal = match text("sub")? {
            "dev" if self.dev => Principal::Dev,
            // An embed ticket is a service principal's, never a person's.
            id if !self.dev && embed.is_some() => {
                if !crate::is_id(id, "sp-") {
                    return None;
                }
                Principal::Service(id.to_owned())
            }
            id if !self.dev && !view && crate::is_id(id, "u-") => Principal::User(id.to_owned()),
            // A sign-in by Guacamole's encrypted JSON opens as a person does,
            // and always names its sign-in.
            id if !self.dev
                && !view
                && login.as_deref() == Some(id)
                && crate::guacamole::json::is_sign_in(id) =>
            {
                Principal::User(id.to_owned())
            }
            // Only a person's ticket names a sign-in, or is unlisted.
            _ if login.is_some() || unlisted => return None,
            // A view ticket's principal is the agent's that owns the session: a service
            // principal's id, or a hosted client's or connector token's composite. It is carried by
            // its id alone, which is all a live view's connection compares and lists.
            id if !self.dev && view && agent_id(id) => Principal::Service(id.to_owned()),
            _ => return None,
        };
        let jti = text("jti")?;
        if jti.len() != 22 || URL_SAFE_NO_PAD.decode(jti).is_err() {
            return None;
        }
        let iat = parse_rfc3339(text("iat")?)?;
        let exp = parse_rfc3339(text("exp")?)?;
        if !(1..=TICKET_TTL_S).contains(&(exp - iat)) || iat > self.clock.now() + IAT_SKEW_S {
            return None;
        }
        let cnf = claims.get("cnf")?.as_object()?;
        if cnf.len() != 1 {
            return None;
        }
        let aud = text("aud")?.to_owned();
        Some(Claims {
            ticket: Ticket {
                edge: aud.clone(),
                principal,
                attachment,
                jwk: Jwk::from_value(cnf.get("jwk")?)?,
                jti: jti.to_owned(),
                expires_at: exp,
                embed_control: embed.as_ref().is_some_and(|(_, control)| *control),
                embed: embed.map(|(user, _)| user),
                login,
                unlisted,
            },
            aud,
        })
    }
}

/// Whether an embed ticket may be for `attachment`: anything but a join; and with `control`, a view
/// or a resume alone (an open's slot has the session's control anyway).
fn embeds(attachment: &Attachment, control: bool) -> bool {
    match attachment {
        Attachment::Join { .. } => false,
        Attachment::Open { .. } => !control,
        Attachment::Resume { .. } | Attachment::View { .. } => true,
    }
}

/// An embed ticket's user: 1–128 bytes of UTF-8 with no control
/// character (U+0000–U+001F, U+007F–U+009F).
pub fn embed_user(user: &str) -> bool {
    (1..=MAX_NAME_LEN).contains(&user.len()) && !user.chars().any(char::is_control)
}

/// A sign-in's id as a ticket's `login` names it: `ls-` and 16 lowercase hex digits
/// ([`crate::sessions::login_session_id`]), or a sign-in by Guacamole's encrypted JSON's, `gj-`
/// and 24.
pub fn login_id(login: &str) -> bool {
    if crate::is_id(login, crate::guacamole::json::TARGET_PREFIX) {
        return true;
    }
    login.len() == 19
        && login.starts_with("ls-")
        && login[3..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An agent principal's id in login mode: `sp-…`, or `mc-…/for:u-…` or `ct-…/for:u-…`.
fn agent_id(id: &str) -> bool {
    if crate::is_id(id, "sp-") {
        return true;
    }
    salsa_ipc::keys::split_composite(id).is_some_and(|(actor, user)| {
        (crate::is_id(actor, "mc-") || crate::is_id(actor, "ct-")) && crate::is_id(user, "u-")
    })
}

/// The checked claims, before expiry, audience and replay.
struct Claims {
    aud: String,
    ticket: Ticket,
}

/// A ticket's claims, its message without the signature, unchecked: for tests.
#[cfg(any(test, feature = "test-support"))]
pub fn claims_unverified(ticket: &str) -> Value {
    let body = ticket
        .strip_prefix(paseto::HEADER)
        .expect("a v4.public token without a footer");
    let raw = URL_SAFE_NO_PAD.decode(body).expect("base64url");
    serde_json::from_slice(&raw[..raw.len() - 64]).expect("JSON claims")
}

/// `fields`' `member`, if it is a string of 1–128 bytes: a target, session or viewer.
pub fn name_in(fields: &Map<String, Value>, member: &str) -> Option<String> {
    fields
        .get(member)?
        .as_str()
        .filter(|v| (1..=MAX_NAME_LEN).contains(&v.len()))
        .map(str::to_owned)
}

/// A launch in progress: who launched what.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Launch {
    pub principal: Principal,
    pub attachment: Attachment,
    /// The sign-in (`ls-…`) of the request that made it, when a person's browser did: its ticket
    /// carries it. None for any other launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    /// A join an admin asked to make unlisted (invisible monitoring): its ticket says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlisted: bool,
}

/// Launch codes: 43 base64url characters, single use, for 30 s, at most 10,000 at once.
pub struct Launches {
    pending: Pending<Launch>,
    clock: Arc<dyn Clock>,
}

impl Launches {
    /// Launch codes in this process alone: for tests.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::on(Arc::new(Memory::default()), clock)
    }

    /// Launch codes held in `shared`: a code one node issued, another redeems.
    pub fn on(shared: Arc<dyn Shared>, clock: Arc<dyn Clock>) -> Self {
        Self {
            pending: Pending::on(
                shared,
                "launch",
                clock.clone(),
                LAUNCH_CODE_TTL_S,
                MAX_LAUNCHES,
            ),
            clock,
        }
    }

    /// A code for `launch`, and when it expires.
    pub fn issue(&self, launch: Launch) -> Result<(Zeroizing<String>, i64), TooMany> {
        let expires_at = self.clock.now() + LAUNCH_CODE_TTL_S;
        Ok((self.pending.insert(launch)?, expires_at))
    }

    /// The launch `code` names, if it is live. It is taken out either way.
    pub fn redeem(&self, code: &str) -> Option<Launch> {
        self.pending.take(code)
    }
}
