//! Passkeys: the relying party, ceremonies, and finishing them, through
//! webauthn-rs.
//!
//! - **The relying party:** its ID is the public URL's host, lowercase; its origin is the public
//!   URL, with no subdomains and no other ports; its name is `Salsa`.
//! - **Registration options** are webauthn-rs's passkey options (user verification required, no
//!   attestation, ES256, ES384 and RS256), amended to ask for a discoverable credential:
//!   `residentKey: "required"` and `requireResidentKey: true`. Without that, a discoverable
//!   sign-in finds no credential.
//! - **Sign-in options** are a discoverable authentication's `publicKey` alone: webauthn-rs's
//!   `mediation: "conditional"` would make the browser wait for an autofill field.
//! - **A ceremony** (webauthn-rs's state, its kind, and its creation time) is held for
//!   [`CEREMONY_TTL_S`] in the instance's [`crate::shared::Shared`] (the store, sealed: its finish
//!   may reach any node), keyed by the SHA-256 of a 43-character random id. A
//!   finish takes it out before it checks anything, whatever the outcome. A registration ceremony
//!   is taken only by its own user; for anyone else it is unknown, and stays.
//! - **A sign-in** finds the passkey by its credential id, checks that it belongs to the user
//!   whose handle the authenticator returned, verifies the assertion, then stores the new
//!   counter. webauthn-rs refuses a counter that didn't increase.

use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use url::Url;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Uuid, Webauthn, WebauthnBuilder,
};
use zeroize::Zeroizing;

use crate::oidc::Clock;
use crate::pending::Pending;
use crate::store::Store;

#[cfg(any(test, feature = "test-support"))]
pub mod soft;
pub mod store;

pub use store::PasskeyInfo;

/// How long a ceremony lives, in seconds: webauthn-rs's `timeout`.
pub const CEREMONY_TTL_S: i64 = 300;
/// The most ceremonies live at once, every kind together.
pub const MAX_CEREMONIES: usize = 10_000;
/// How old a login session may be to add a passkey, in seconds.
pub const REGISTER_WINDOW_S: i64 = 600;

/// The relying party's name.
pub const RP_NAME: &str = "Salsa";

/// More than [`MAX_CEREMONIES`] ceremonies are in progress.
pub use crate::pending::TooMany as TooManyCeremonies;

/// A ceremony's state, by kind: held in the store between the ceremony's two requests, which may
/// reach two nodes.
#[derive(serde::Serialize, serde::Deserialize)]
enum Kind {
    Register {
        user_id: String,
        state: PasskeyRegistration,
    },
    SignIn(DiscoverableAuthentication),
    /// An admin's step-up: user `user_id` confirms it is them, with one of their
    /// own passkeys.
    StepUp {
        user_id: String,
        state: DiscoverableAuthentication,
    },
    /// First run's registration: the person's email and name, and the
    /// handle made for them.
    Setup {
        account: Account,
        state: PasskeyRegistration,
    },
    /// An invitation's registration: the invitation's id, and the account it
    /// makes, with the handle made for it.
    Invite {
        invitation: String,
        account: Account,
        state: PasskeyRegistration,
    },
}

/// A local account before it exists: first run's, or an invitation's.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Account {
    /// Lowercased.
    pub email: String,
    pub name: String,
    pub handle: [u8; store::HANDLE_LEN],
}

/// First run's registration ceremony, taken out.
pub struct Setup {
    pub account: Account,
    state: PasskeyRegistration,
}

/// An invitation's registration ceremony, taken out.
pub struct Invite {
    pub invitation: String,
    pub account: Account,
    state: PasskeyRegistration,
}

/// A registration ceremony, taken out.
pub struct Registration(PasskeyRegistration);

/// A sign-in ceremony, taken out.
pub struct SignIn(DiscoverableAuthentication);

/// A step-up ceremony, taken out: its user's.
pub struct StepUp(DiscoverableAuthentication);

/// The live ceremonies, by the SHA-256 of their id.
pub struct Ceremonies(Pending<Kind>);

impl Ceremonies {
    /// In this process alone: for tests.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self(Pending::new(clock, CEREMONY_TTL_S, MAX_CEREMONIES))
    }

    /// Held in `shared`: a ceremony one node began, another finishes.
    pub fn on(shared: Arc<dyn crate::shared::Shared>, clock: Arc<dyn Clock>) -> Self {
        Self(Pending::on(
            shared,
            "passkey",
            clock,
            CEREMONY_TTL_S,
            MAX_CEREMONIES,
        ))
    }

    /// Holds a new ceremony: its id.
    fn insert(&self, kind: Kind) -> Result<Zeroizing<String>, TooManyCeremonies> {
        self.0.insert(kind)
    }

    /// Takes the sign-in ceremony `id` names, if it is live.
    pub fn take_sign_in(&self, id: &str) -> Option<SignIn> {
        match self.0.take_if(id, |k| matches!(k, Kind::SignIn(_)))? {
            Kind::SignIn(state) => Some(SignIn(state)),
            Kind::Register { .. }
            | Kind::Setup { .. }
            | Kind::Invite { .. }
            | Kind::StepUp { .. } => None,
        }
    }

    /// Takes user `user_id`'s step-up ceremony `id` names, if it is live. Another user's stays.
    pub fn take_step_up(&self, id: &str, user_id: &str) -> Option<StepUp> {
        let mine = |k: &Kind| matches!(k, Kind::StepUp { user_id: u, .. } if u == user_id);
        match self.0.take_if(id, mine)? {
            Kind::StepUp { state, .. } => Some(StepUp(state)),
            Kind::SignIn(_) | Kind::Register { .. } | Kind::Setup { .. } | Kind::Invite { .. } => {
                None
            }
        }
    }

    /// Takes user `user_id`'s registration ceremony `id` names, if it is live. Another user's
    /// stays.
    pub fn take_registration(&self, id: &str, user_id: &str) -> Option<Registration> {
        let mine = |k: &Kind| matches!(k, Kind::Register { user_id: u, .. } if u == user_id);
        match self.0.take_if(id, mine)? {
            Kind::Register { state, .. } => Some(Registration(state)),
            Kind::SignIn(_) | Kind::Setup { .. } | Kind::Invite { .. } | Kind::StepUp { .. } => {
                None
            }
        }
    }

    /// Takes the first-run ceremony `id` names, whatever its kind:
    /// `None` when it isn't live or isn't first run's.
    pub fn take_setup(&self, id: &str) -> Option<Setup> {
        match self.0.take_if(id, |_| true)? {
            Kind::Setup { account, state } => Some(Setup { account, state }),
            Kind::SignIn(_) | Kind::Register { .. } | Kind::Invite { .. } | Kind::StepUp { .. } => {
                None
            }
        }
    }

    /// Takes the invitation's ceremony `id` names, whatever its kind: `None` when it isn't live
    /// or isn't an invitation's.
    pub fn take_invite(&self, id: &str) -> Option<Invite> {
        match self.0.take_if(id, |_| true)? {
            Kind::Invite {
                invitation,
                account,
                state,
            } => Some(Invite {
                invitation,
                account,
                state,
            }),
            Kind::SignIn(_) | Kind::Register { .. } | Kind::Setup { .. } | Kind::StepUp { .. } => {
                None
            }
        }
    }

    /// How many ceremonies are held.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A started ceremony: its id, and the options the browser passes to WebAuthn.
pub struct Started {
    pub ceremony: Zeroizing<String>,
    pub public_key: Value,
}

/// Why a registration didn't finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterFailure {
    /// The credential didn't verify: why.
    Unverified(String),
    /// Its credential id is registered already.
    AlreadyRegistered,
}

/// A passkey sign-in that verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIn {
    pub user_id: String,
    pub passkey_id: String,
}

/// The relying party and its ceremonies.
pub struct Passkeys {
    webauthn: Webauthn,
    rp_id: String,
    pub ceremonies: Ceremonies,
}

impl Passkeys {
    /// The relying party of `public_url`, whose host must be a domain name.
    pub fn new(public_url: &str, clock: Arc<dyn Clock>) -> Result<Self> {
        let origin = Url::parse(public_url).context("the public URL")?;
        let rp_id = origin
            .domain()
            .ok_or_else(|| anyhow!("the public URL {public_url} doesn't name a domain"))?
            .to_ascii_lowercase();
        let webauthn = WebauthnBuilder::new(&rp_id, &origin)
            .and_then(|b| b.rp_name(RP_NAME).build())
            .map_err(|e| anyhow!("the passkeys' relying party for {public_url}: {e}"))?;
        Ok(Self {
            webauthn,
            rp_id,
            ceremonies: Ceremonies::new(clock),
        })
    }

    /// Its ceremonies held in `shared`.
    pub fn shared(mut self, shared: Arc<dyn crate::shared::Shared>, clock: Arc<dyn Clock>) -> Self {
        self.ceremonies = Ceremonies::on(shared, clock);
        self
    }

    /// The relying party ID: the public URL's host.
    pub fn rp_id(&self) -> &str {
        &self.rp_id
    }

    /// A discoverable sign-in's options, without `mediation`.
    pub fn start_sign_in(&self) -> Result<Result<Started, TooManyCeremonies>> {
        let (options, state) = self
            .webauthn
            .start_discoverable_authentication()
            .map_err(|e| anyhow!("starting a passkey sign-in: {e}"))?;
        let public_key = serde_json::to_value(&options.public_key)?;
        Ok(self
            .ceremonies
            .insert(Kind::SignIn(state))
            .map(|ceremony| Started {
                ceremony,
                public_key,
            }))
    }

    /// User `user_id`'s step-up options: a sign-in's, with `allowCredentials`
    /// their own passkeys, so that the browser offers only those. `None` when they have none.
    pub fn start_step_up(
        &self,
        store: &Store,
        user_id: &str,
    ) -> Result<Option<Result<Started, TooManyCeremonies>>> {
        use base64::Engine as _;
        let ids = store.credential_ids(user_id)?;
        if ids.is_empty() {
            return Ok(None);
        }
        let (options, state) = self
            .webauthn
            .start_discoverable_authentication()
            .map_err(|e| anyhow!("starting a step-up: {e}"))?;
        let mut public_key = serde_json::to_value(&options.public_key)?;
        public_key["allowCredentials"] = ids
            .iter()
            .map(|id| {
                json!({
                    "type": "public-key",
                    "id": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id),
                })
            })
            .collect();
        Ok(Some(
            self.ceremonies
                .insert(Kind::StepUp {
                    user_id: user_id.to_owned(),
                    state,
                })
                .map(|ceremony| Started {
                    ceremony,
                    public_key,
                }),
        ))
    }

    /// Finishes user `user_id`'s step-up with the browser's `credential` (its `toJSON()`): the
    /// passkey must be one of theirs, and verify as a sign-in's does. A failure says why, for the
    /// log.
    pub fn finish_step_up(
        &self,
        store: &mut Store,
        user_id: &str,
        ceremony: StepUp,
        credential: Value,
        now: i64,
    ) -> Result<Result<SignedIn, String>> {
        let signed_in = match self.finish_sign_in(store, SignIn(ceremony.0), credential, now)? {
            Ok(s) => s,
            Err(why) => return Ok(Err(why)),
        };
        if signed_in.user_id != user_id {
            return Ok(Err("another person's passkey".into()));
        }
        Ok(Ok(signed_in))
    }

    /// User `user_id`'s registration options, for a discoverable credential. It makes their
    /// handle if they have none.
    pub fn start_registration(
        &self,
        store: &mut Store,
        user_id: &str,
    ) -> Result<Result<Started, TooManyCeremonies>> {
        let user = store
            .user(user_id)?
            .ok_or_else(|| anyhow!("no user {user_id}"))?;
        let handle = store
            .passkey_handle(user_id)?
            .ok_or_else(|| anyhow!("no user {user_id}"))?;
        let exclude = store.credential_ids(user_id)?;
        let user_name = user
            .email
            .as_deref()
            .or(user.name.as_deref())
            .unwrap_or(user_id);
        let display_name = user
            .name
            .as_deref()
            .or(user.email.as_deref())
            .unwrap_or(user_id);
        let (public_key, state) = self.registration_options(
            handle,
            user_name,
            display_name,
            (!exclude.is_empty()).then_some(exclude),
        )?;
        Ok(self
            .ceremonies
            .insert(Kind::Register {
                user_id: user_id.to_owned(),
                state,
            })
            .map(|ceremony| Started {
                ceremony,
                public_key,
            }))
    }

    /// Finishes user `user_id`'s registration with the browser's `credential` (its `toJSON()`),
    /// and stores the passkey.
    pub fn finish_registration(
        &self,
        store: &mut Store,
        user_id: &str,
        ceremony: Registration,
        credential: Value,
        now: i64,
    ) -> Result<Result<PasskeyInfo, RegisterFailure>> {
        let passkey = match self.verify_registration(&ceremony.0, credential) {
            Ok(p) => p,
            Err(why) => return Ok(Err(RegisterFailure::Unverified(why))),
        };
        let json = serde_json::to_string(&passkey)?;
        Ok(store
            .insert_passkey(user_id, passkey.cred_id().as_ref(), &json, now)?
            .ok_or(RegisterFailure::AlreadyRegistered))
    }

    /// Registration options for a discoverable credential, and the ceremony's state.
    fn registration_options(
        &self,
        handle: [u8; store::HANDLE_LEN],
        user_name: &str,
        display_name: &str,
        exclude: Option<Vec<webauthn_rs::prelude::CredentialID>>,
    ) -> Result<(Value, PasskeyRegistration)> {
        let (options, state) = self
            .webauthn
            .start_passkey_registration(Uuid::from_bytes(handle), user_name, display_name, exclude)
            .map_err(|e| anyhow!("starting a passkey registration: {e}"))?;
        let mut public_key = serde_json::to_value(&options.public_key)?;
        ask_for_a_discoverable_credential(&mut public_key);
        Ok((public_key, state))
    }

    /// The passkey the browser's `credential` (its `toJSON()`) registers in `state`'s ceremony,
    /// or why it doesn't.
    fn verify_registration(
        &self,
        state: &PasskeyRegistration,
        credential: Value,
    ) -> Result<Passkey, String> {
        let credential: RegisterPublicKeyCredential =
            serde_json::from_value(credential).map_err(|e| unreadable(&e))?;
        self.webauthn
            .finish_passkey_registration(&credential, state)
            .map_err(|e| e.to_string())
    }

    /// First run's registration options: `user.name` the email,
    /// `user.displayName` the name, a new handle, and no credential excluded.
    pub fn start_setup(
        &self,
        email: &str,
        name: &str,
    ) -> Result<Result<Started, TooManyCeremonies>> {
        let mut handle = [0u8; store::HANDLE_LEN];
        getrandom::fill(&mut handle).expect("the OS random number generator works");
        let (public_key, state) = self.registration_options(handle, email, name, None)?;
        let account = Account {
            email: email.to_owned(),
            name: name.to_owned(),
            handle,
        };
        Ok(self
            .ceremonies
            .insert(Kind::Setup { account, state })
            .map(|ceremony| Started {
                ceremony,
                public_key,
            }))
    }

    /// An invitation's registration options: as first run's, for the account
    /// invitation `invitation` makes, or with a sign-in link for the account whose `handle` it is.
    pub fn start_invite(
        &self,
        invitation: &str,
        email: &str,
        name: &str,
        handle: Option<[u8; store::HANDLE_LEN]>,
    ) -> Result<Result<Started, TooManyCeremonies>> {
        let handle = handle.unwrap_or_else(|| {
            let mut fresh = [0u8; store::HANDLE_LEN];
            getrandom::fill(&mut fresh).expect("the OS random number generator works");
            fresh
        });
        let (public_key, state) = self.registration_options(handle, email, name, None)?;
        let account = Account {
            email: email.to_owned(),
            name: name.to_owned(),
            handle,
        };
        Ok(self
            .ceremonies
            .insert(Kind::Invite {
                invitation: invitation.to_owned(),
                account,
                state,
            })
            .map(|ceremony| Started {
                ceremony,
                public_key,
            }))
    }

    /// Verifies an invitation's `credential` (its `toJSON()`) against its ceremony: the passkey
    /// [`Store::accept_invitation`] stores.
    pub fn verify_invite(
        &self,
        ceremony: &Invite,
        credential: Value,
    ) -> Result<Result<crate::invitations::NewPasskey, String>> {
        let passkey = match self.verify_registration(&ceremony.state, credential) {
            Ok(p) => p,
            Err(why) => return Ok(Err(why)),
        };
        let credential_id: &[u8] = passkey.cred_id().as_ref();
        Ok(Ok(crate::invitations::NewPasskey {
            handle: ceremony.account.handle,
            credential_id: credential_id.to_vec(),
            passkey: serde_json::to_string(&passkey)?,
        }))
    }

    /// Verifies first run's `credential` (its `toJSON()`) against its ceremony: the passkey's
    /// credential id and its `Passkey` JSON, for [`Store::complete_first_run`].
    pub fn verify_setup(
        &self,
        ceremony: &Setup,
        credential: Value,
    ) -> Result<Result<(Vec<u8>, String), String>> {
        let passkey = match self.verify_registration(&ceremony.state, credential) {
            Ok(p) => p,
            Err(why) => return Ok(Err(why)),
        };
        let credential_id: &[u8] = passkey.cred_id().as_ref();
        Ok(Ok((
            credential_id.to_vec(),
            serde_json::to_string(&passkey)?,
        )))
    }

    /// Finishes a sign-in with the browser's `credential` (its `toJSON()`): who signed in, with
    /// which passkey. A failure says why, for the log.
    pub fn finish_sign_in(
        &self,
        store: &mut Store,
        ceremony: SignIn,
        credential: Value,
        now: i64,
    ) -> Result<Result<SignedIn, String>> {
        let credential: PublicKeyCredential = match serde_json::from_value(credential) {
            Ok(c) => c,
            Err(e) => return Ok(Err(unreadable(&e))),
        };
        let (handle, credential_id) = match self
            .webauthn
            .identify_discoverable_authentication(&credential)
        {
            Ok(found) => found,
            Err(e) => return Ok(Err(format!("no user handle: {e}"))),
        };
        let Some(found) = store.passkey_for_sign_in(credential_id, handle.as_bytes())? else {
            return Ok(Err("an unknown passkey".into()));
        };
        let mut passkey: Passkey =
            serde_json::from_str(&found.passkey).context("a stored passkey")?;
        let result = match self.webauthn.finish_discoverable_authentication_v2(
            &credential,
            ceremony.0,
            &passkey,
        ) {
            Ok(r) => r,
            Err(e) => return Ok(Err(format!("the passkey didn't verify: {e}"))),
        };
        let changed = passkey.update_credential(&result) == Some(true);
        let json = changed
            .then(|| serde_json::to_string(&passkey))
            .transpose()?;
        store.passkey_used(&found.id, json.as_deref(), now)?;
        Ok(Ok(SignedIn {
            user_id: found.user_id,
            passkey_id: found.id,
        }))
    }
}

/// Why a credential didn't parse, for the log: serde's category alone, because its message can
/// quote the credential. webauthn-rs's own errors are fixed text.
fn unreadable(e: &serde_json::Error) -> String {
    format!("an unreadable credential ({:?})", e.classify())
}

/// Amends webauthn-rs's registration options to ask for a discoverable credential.
fn ask_for_a_discoverable_credential(public_key: &mut Value) {
    let selection = &mut public_key["authenticatorSelection"];
    if !selection.is_object() {
        *selection = json!({"userVerification": "required"});
    }
    selection["residentKey"] = json!("required");
    selection["requireResidentKey"] = json!(true);
}

#[cfg(test)]
mod tests;
