//! CredSSP in the adapter, for every rdp login, NTLM included: it drives
//! sspi's `CredSspClient` itself, in place of IronRDP's `CredsspSequence`, so that it chooses
//! the mechanism, the service principal and the mode, and answers Kerberos's KDC requests through
//! the dialer ([`super::kdc`]).
//!
//! - **Kerberos** is Negotiate with the package list `kerberos,!ntlm`: Kerberos and nothing else,
//!   so a Kerberos failure never becomes an NTLM attempt. The KDC is the target's alone, and the
//!   service principal `TERMSRV/<spn_host>`.
//! - **NTLM** is a target's opt-in (`auth = "ntlm"`): sspi's NTLM, as IronRDP did.
//! - **Restricted Admin** asks for `RESTRICTED_ADMIN_MODE_REQUIRED` in the X.224 request
//!   ([`restricted_admin_x224`]) and runs CredSSP credential-less: the host gets no password. A
//!   host that doesn't confirm the mode fails closed before TLS.
//! - **The password** reaches sspi by a move, never a copy, into its `Secret`, and nowhere else:
//!   not IronRDP's `Config`, a log line or the dev stats. It drops, zeroized, when CredSSP ends,
//!   on success and on failure. ARC and redirection keep it for the session when
//!   they need it, and zeroize it at the session's end.

use std::time::{Duration, Instant};

use ironrdp_connector::sspi::credssp::{
    ClientMode, ClientState, CredSspClient, CredSspMode, EarlyUserAuthResult, TsRequest,
};
use ironrdp_connector::sspi::generator::GeneratorState;
use ironrdp_connector::sspi::{self, AuthIdentity, Username};
use ironrdp_core::{WriteBuf, decode};
use ironrdp_pdu::x224::X224;
use ironrdp_pdu::{PduHint, nego};
use ironrdp_tokio::{FramedRead, FramedWrite};
use salsa_ipc::{FailCode, RdpAuth, RdpLogon, RdpTarget};

use super::kdc::{DialKdc, KdcClient};
use crate::{Failure, fail};

/// The package list of a Kerberos target's Negotiate: Kerberos, and never NTLM.
pub const KERBEROS_ONLY: &str = "kerberos,!ntlm";

/// The client's computer name in Negotiate and Kerberos.
const COMPUTER_NAME: &str = super::connect::CLIENT_NAME;

/// A password on its way to sspi: its `Secret`, which zeroizes on drop. No `Debug` but a
/// redacting one.
pub struct Password {
    secret: sspi::Secret<String>,
    #[cfg(test)]
    live: live::Guard,
}

impl Password {
    /// The password from `secret`'s bytes, moved: `None` (and the bytes zeroized) when they
    /// aren't UTF-8.
    pub fn from_secret(secret: salsa_ipc::Secret) -> Option<Self> {
        secret.into_utf8().map(|text| Self {
            secret: sspi::Secret::new(text),
            #[cfg(test)]
            live: live::Guard::new(),
        })
    }

    /// The password's text, moved out for a sign-in without NLA (xrdp hosts), which IronRDP
    /// sends in the Client Info PDU: its holder zeroizes it once that went
    /// ([`super::connect::connect`]).
    pub fn into_text(mut self) -> String {
        std::mem::take(self.secret.as_mut())
    }

    /// A copy, for a broker target's session host: the second CredSSP of
    /// a redirected session. A `Secret` of its own, zeroized when it drops.
    pub fn duplicate(&self) -> Self {
        Self {
            secret: sspi::Secret::new(self.secret.as_ref().clone()),
            #[cfg(test)]
            live: live::Guard::new(),
        }
    }

    /// A test's password.
    #[cfg(test)]
    pub fn new(text: &str) -> Self {
        Self {
            secret: sspi::Secret::new(text.to_owned()),
            live: live::Guard::new(),
        }
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(…)")
    }
}

/// Its `Secret` zeroizes itself when dropped.
impl zeroize::ZeroizeOnDrop for Password {}

/// The account a login authenticates: its user (without a realm or a domain), its domain (a
/// Kerberos target's realm; an NTLM account's domain, or `""`), and its password.
///
/// Its `Debug` shows the user and domain, never the password: [`Password`]'s redacts it.
#[derive(Debug)]
pub struct Account {
    pub user: String,
    pub domain: String,
    pub password: Password,
}

impl Account {
    /// A vault target's account: the session's user and domain, and the vault's password,
    /// moved; `auth_failed` when it isn't UTF-8.
    pub fn vault(target: &RdpTarget, password: salsa_ipc::Secret) -> Result<Self, Failure> {
        let password = Password::from_secret(password)
            .ok_or_else(|| fail(FailCode::AuthFailed, "the target's password isn't UTF-8"))?;
        Ok(Self {
            user: target.user.clone(),
            domain: target.domain.clone(),
            password,
        })
    }
}

/// Its password zeroizes itself when dropped.
impl zeroize::ZeroizeOnDrop for Account {}

impl Account {
    /// A copy, its password's own ([`Password::duplicate`]).
    pub fn duplicate(&self) -> Self {
        Self {
            user: self.user.clone(),
            domain: self.domain.clone(),
            password: self.password.duplicate(),
        }
    }
}

/// How a session logs in: the mechanism and the logon from `OpenRdp.login`,
/// and the account. Dropped, with its password, when CredSSP ends.
#[derive(Debug)]
pub struct Login {
    pub auth: RdpAuth,
    pub logon: RdpLogon,
    pub account: Account,
}

impl zeroize::ZeroizeOnDrop for Login {}

impl Login {
    /// The login of a broker target's session host, kept from before the
    /// broker's CredSSP until the host's: the same account (its password a copy), and a Kerberos
    /// login's service principal `TERMSRV/<host>`, the name the broker redirected to.
    pub fn spare(&self) -> Spare {
        Spare(Self {
            auth: self.auth.clone(),
            logon: self.logon,
            account: self.account.duplicate(),
        })
    }

    /// `kerberos` or `ntlm`.
    pub fn mechanism(&self) -> &'static str {
        mechanism(&self.auth)
    }
}

/// A login kept for a session host ([`Login::spare`]), dropped (its password zeroized) when the
/// session opens without a redirect, or fails; or for an ARC reconnect, until the session ends.
#[derive(Debug)]
pub struct Spare(Login);

impl Spare {
    /// Another copy, for one more connection: an ARC reconnect's ([`super::reconnect`]), whose
    /// session keeps its spare until it ends.
    pub fn copy(&self) -> Self {
        self.0.spare()
    }

    /// The login as it was kept, for the same host.
    pub fn into_login(self) -> Login {
        self.0
    }

    /// The login for the session host `host`: a Kerberos login's service principal is its own.
    pub fn for_host(self, host: &str) -> Login {
        let Self(mut login) = self;
        if let RdpAuth::Kerberos(k) = &mut login.auth {
            host.clone_into(&mut k.spn_host);
        }
        login
    }
}

pub fn mechanism(auth: &RdpAuth) -> &'static str {
    match auth {
        RdpAuth::Kerberos(_) => "kerberos",
        RdpAuth::Ntlm => "ntlm",
        RdpAuth::Tls => "tls",
    }
}

/// The service principal: `TERMSRV/<spn_host>` for Kerberos, `TERMSRV/<host>` for NTLM.
pub fn service_principal(auth: &RdpAuth, target: &RdpTarget) -> String {
    match auth {
        RdpAuth::Kerberos(k) => format!("TERMSRV/{}", k.spn_host),
        RdpAuth::Ntlm | RdpAuth::Tls => format!("TERMSRV/{}", target.host),
    }
}

/// sspi's client mode: Negotiate with Kerberos alone and the target's KDC, or NTLM.
pub fn client_mode(auth: &RdpAuth) -> Result<ClientMode, Failure> {
    match auth {
        RdpAuth::Ntlm => Ok(ClientMode::Ntlm(sspi::ntlm::NtlmConfig::default())),
        RdpAuth::Tls => Err(fail(
            FailCode::Internal,
            "a tls target signs in without CredSSP",
        )),
        RdpAuth::Kerberos(k) => {
            let kdc_url = url::Url::parse(&k.kdc).map_err(|e| {
                fail(
                    FailCode::Internal,
                    format!("the target's KDC {:?}: {e}", k.kdc),
                )
            })?;
            Ok(ClientMode::Negotiate(sspi::NegotiateConfig {
                protocol_config: Box::new(sspi::KerberosConfig {
                    kdc_url: Some(kdc_url),
                    client_computer_name: COMPUTER_NAME.to_owned(),
                }),
                package_list: Some(KERBEROS_ONLY.to_owned()),
                client_computer_name: COMPUTER_NAME.to_owned(),
            }))
        }
    }
}

/// CredSSP's mode: credential-less for Restricted Admin.
pub fn credssp_mode(logon: RdpLogon) -> CredSspMode {
    match logon {
        RdpLogon::Delegate => CredSspMode::WithCredentials,
        RdpLogon::RestrictedAdmin => CredSspMode::CredentialLess,
    }
}

/// sspi's identity for `account`, its password moved in. A Kerberos account's principal is
/// `USER@REALM` (its domain).
fn identity(account: Account) -> Result<(AuthIdentity, Keep), Failure> {
    let Account {
        user,
        domain,
        password,
    } = account;
    let username =
        Username::new(&user, (!domain.is_empty()).then_some(domain.as_str())).map_err(|e| {
            fail(
                FailCode::AuthFailed,
                format!("the user {user:?} isn't a user sspi takes: {e}"),
            )
        })?;
    let (secret, guard) = password.into_parts();
    Ok((
        AuthIdentity {
            username,
            password: secret,
        },
        guard,
    ))
}

/// What lives as long as a password's `Secret` does: its test guard, and nothing outside tests.
#[cfg(test)]
type Keep = live::Guard;
#[cfg(not(test))]
type Keep = ();

impl Password {
    fn into_parts(self) -> (sspi::Secret<String>, Keep) {
        #[cfg(test)]
        {
            (self.secret, self.live)
        }
        #[cfg(not(test))]
        {
            (self.secret, ())
        }
    }
}

/// Live passwords, counted per thread, for the zeroization test.
#[cfg(test)]
pub(crate) mod live {
    use std::cell::Cell;

    thread_local! {
        static LIVE: Cell<usize> = const { Cell::new(0) };
    }

    /// One live password.
    pub struct Guard(());

    impl Guard {
        pub fn new() -> Self {
            LIVE.with(|n| n.set(n.get() + 1));
            Self(())
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            LIVE.with(|n| n.set(n.get() - 1));
        }
    }

    /// How many passwords this thread holds.
    pub fn count() -> usize {
        LIVE.with(Cell::get)
    }
}

/// What a successful CredSSP reports: the KDC requests it made, and how long it took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CredsspReport {
    pub kdc_requests: u32,
    pub credssp_ms: u64,
}

/// A TsRequest's length, from its BER header.
#[derive(Debug)]
struct TsRequestHint;

impl PduHint for TsRequestHint {
    fn find_size(&self, bytes: &[u8]) -> ironrdp_core::DecodeResult<Option<(bool, usize)>> {
        match TsRequest::read_length(bytes) {
            Ok(length) => Ok(Some((true, length))),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(e) => Err(ironrdp_core::other_err!("TsRequestHint", source: e)),
        }
    }
}

/// The Early User Authorization Result: four bytes.
#[derive(Debug)]
struct EarlyResultHint;

impl PduHint for EarlyResultHint {
    fn find_size(&self, _: &[u8]) -> ironrdp_core::DecodeResult<Option<(bool, usize)>> {
        Ok(Some((true, sspi::credssp::EARLY_USER_AUTH_RESULT_PDU_SIZE)))
    }
}

/// The KDC dialer of an NTLM login, which makes no KDC request.
pub struct NoKdc;

impl DialKdc for NoKdc {
    type Stream = tokio::io::DuplexStream;
    async fn dial_kdc(&mut self) -> Result<Self::Stream, Failure> {
        Err(fail(
            FailCode::Internal,
            "an NTLM login makes no KDC request",
        ))
    }
}

/// CredSSP on `framed`, after the TLS handshake whose server key is `public_key`:
/// sspi's client, its KDC requests answered by `kdc` (a Kerberos login's), until its final
/// message, and with `HYBRID_EX` the server's Early User Authorization Result. `login` drops,
/// zeroizing its password, before this returns, whatever the result.
pub async fn perform<S, D>(
    framed: &mut ironrdp_tokio::Framed<S>,
    public_key: Vec<u8>,
    target: &RdpTarget,
    login: Login,
    mut kdc: Option<KdcClient<D>>,
    hybrid_ex: bool,
) -> Result<CredsspReport, Failure>
where
    S: FramedRead + FramedWrite,
    D: DialKdc,
{
    let started = Instant::now();
    let Login {
        auth,
        logon,
        account,
    } = login;
    let mode = client_mode(&auth)?;
    let spn = service_principal(&auth, target);
    let (identity, _live) = identity(account)?;
    let mut client = CredSspClient::new(
        public_key,
        sspi::Credentials::AuthIdentity(identity),
        credssp_mode(logon),
        mode,
        spn,
    )
    .map_err(|e| sspi_failure(&e))?;
    let result = drive(framed, &mut client, kdc.as_mut(), hybrid_ex).await;
    // The client holds the identity: it goes, zeroizing the password, as CredSSP ends.
    drop(client);
    let kdc_requests = kdc.as_ref().map_or(0, |k| k.requests());
    result.map(|()| CredsspReport {
        kdc_requests,
        credssp_ms: started.elapsed().as_millis() as u64,
    })
}

async fn drive<S, D>(
    framed: &mut ironrdp_tokio::Framed<S>,
    client: &mut CredSspClient,
    mut kdc: Option<&mut KdcClient<D>>,
    hybrid_ex: bool,
) -> Result<(), Failure>
where
    S: FramedRead + FramedWrite,
    D: DialKdc,
{
    let mut request = TsRequest::default();
    loop {
        let state = resolve(&mut client.process(request), kdc.as_deref_mut()).await?;
        let (message, last) = match state {
            ClientState::ReplyNeeded(m) => (m, false),
            ClientState::FinalMessage(m) => (m, true),
        };
        write_ts_request(framed, &message).await?;
        if last {
            if hybrid_ex {
                let bytes = framed.read_by_hint(&EarlyResultHint).await.map_err(|e| {
                    fail(
                        FailCode::AuthFailed,
                        format!("the RDP server ended CredSSP without its result: {e}"),
                    )
                })?;
                match EarlyUserAuthResult::from_buffer(&bytes[..]) {
                    Ok(EarlyUserAuthResult::Success) => {}
                    Ok(EarlyUserAuthResult::AccessDenied) => {
                        return Err(fail(
                            FailCode::AuthFailed,
                            "the RDP server refused the login: access denied",
                        ));
                    }
                    Err(e) => {
                        return Err(fail(
                            FailCode::TargetProtocol,
                            format!("the RDP server's Early User Authorization Result: {e}"),
                        ));
                    }
                }
            }
            return Ok(());
        }
        let bytes = framed.read_by_hint(&TsRequestHint).await.map_err(|e| {
            fail(
                FailCode::AuthFailed,
                format!("the RDP server refused the login: it ended CredSSP: {e}"),
            )
        })?;
        request = TsRequest::from_buffer(&bytes).map_err(|e| {
            fail(
                FailCode::TargetProtocol,
                format!("the RDP server's CredSSP message: {e}"),
            )
        })?;
        request.check_error().map_err(|e| {
            fail(
                FailCode::AuthFailed,
                format!("the RDP server refused the login: {e}"),
            )
        })?;
    }
}

/// sspi's network requests during one `process`.
pub type Process<'a> = sspi::generator::Generator<
    'a,
    sspi::generator::NetworkRequest,
    sspi::Result<Vec<u8>>,
    sspi::Result<ClientState>,
>;

/// Runs one `process` to its end, each KDC request answered by `kdc`. Its failure
/// is the KDC client's own when one failed (with that failure's code), else sspi's
/// ([`sspi_failure`]). sspi hears a KDC failure as an error it never falls back on.
pub async fn resolve<D: DialKdc>(
    generator: &mut Process<'_>,
    mut kdc: Option<&mut KdcClient<D>>,
) -> Result<ClientState, Failure> {
    let mut step = generator.start();
    let state = loop {
        match step {
            GeneratorState::Suspended(network) => {
                let reply = match kdc.as_deref_mut() {
                    Some(kdc) => kdc.send(&network).await.map_err(|(_, message)| {
                        sspi::Error::new(sspi::ErrorKind::InternalError, message)
                    }),
                    None => Err(sspi::Error::new(
                        sspi::ErrorKind::InternalError,
                        "an NTLM login makes no KDC request",
                    )),
                };
                step = generator.resume(reply);
            }
            GeneratorState::Completed(state) => break state,
        }
    };
    state.map_err(|e| {
        kdc.and_then(KdcClient::take_failure)
            .unwrap_or_else(|| sspi_failure(&e))
    })
}

async fn write_ts_request<S: FramedWrite>(
    framed: &mut ironrdp_tokio::Framed<S>,
    message: &TsRequest,
) -> Result<(), Failure> {
    let length = message
        .buffer_len()
        .map_err(|e| fail(FailCode::Internal, format!("a CredSSP message: {e}")))?;
    let mut buf = vec![0u8; usize::from(length)];
    message
        .encode_ts_request(&mut buf[..])
        .map_err(|e| fail(FailCode::Internal, format!("a CredSSP message: {e}")))?;
    framed.write_all(&buf).await.map_err(|e| {
        fail(
            FailCode::TargetProtocol,
            format!("writing to the RDP server: {e}"),
        )
    })
}

/// sspi's refusal as a failure: a KRB-ERROR (pre-authentication failed, a revoked or unknown
/// client, an unknown service, an expired password, skew) or the server's refusal is
/// `auth_failed`, with sspi's text, which names the error and never a secret.
pub fn sspi_failure(e: &sspi::Error) -> Failure {
    use sspi::ErrorKind as K;
    match e.error_type {
        K::NoAuthenticatingAuthority => {
            fail(FailCode::TargetUnreachable, format!("no KDC answered: {e}"))
        }
        K::InternalError | K::InsufficientMemory | K::UnsupportedFunction => {
            fail(FailCode::Internal, format!("CredSSP: {e}"))
        }
        _ => fail(FailCode::AuthFailed, format!("the login failed: {e}")),
    }
}

/// How long the X.224 confirm may take, within the open's own deadline.
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(10);

/// X.224 with Restricted Admin: the connector's own request, with
/// `RESTRICTED_ADMIN_MODE_REQUIRED` added; then the server's confirm, which must be a `Response`
/// with `RESTRICTED_ADMIN_MODE_SUPPORTED`. A confirm without it, or a connection that ends before
/// one, fails `target_unsupported` before any TLS byte. The connector then takes the confirm as
/// its own, and the caller goes on as after `connect_begin`.
pub async fn restricted_admin_x224<S>(
    framed: &mut ironrdp_tokio::Framed<S>,
    connector: &mut ironrdp_connector::ClientConnector,
    host: &str,
) -> Result<(), Failure>
where
    S: FramedRead + FramedWrite,
{
    use ironrdp_connector::Sequence as _;
    let refused = || {
        fail(
            FailCode::TargetUnsupported,
            format!(
                "{host} doesn't allow Restricted Admin: allow it on the host \
                 (DisableRestrictedAdmin = 0), or let the target delegate (--logon delegate)"
            ),
        )
    };
    let mut buf = WriteBuf::new();
    let written = connector
        .step_no_input(&mut buf)
        .map_err(|e| fail(FailCode::Internal, format!("the X.224 request: {e}")))?;
    let n = written
        .size()
        .ok_or_else(|| fail(FailCode::Internal, "the connector wrote no X.224 request"))?;
    let request = with_restricted_admin(&buf.filled()[..n])?;
    framed.write_all(&request).await.map_err(|e| {
        fail(
            FailCode::TargetUnreachable,
            format!("writing to the RDP server: {e}"),
        )
    })?;
    let confirm = match crate::pause::timeout(
        CONFIRM_TIMEOUT,
        framed.read_by_hint(&ironrdp_pdu::X224_HINT),
    )
    .await
    {
        Ok(Ok(confirm)) => confirm,
        // F7: a server that refuses the mode closes the connection, and sends no confirm.
        Ok(Err(_)) => return Err(refused()),
        Err(_) => {
            return Err(fail(
                FailCode::TargetUnreachable,
                "the RDP server sent no X.224 confirm within 10 s",
            ));
        }
    };
    let flags = confirm_flags(&confirm)?;
    tracing::debug!(flags = flags.bits(), "the RDP server's X.224 confirm");
    if !flags.contains(nego::ResponseFlags::RESTRICTED_ADMIN_MODE_SUPPORTED) {
        return Err(refused());
    }
    buf.clear();
    connector.step(&confirm, None, &mut buf).map_err(|e| {
        fail(
            FailCode::TargetUnsupported,
            format!("the RDP server doesn't offer NLA: {e}"),
        )
    })?;
    Ok(())
}

/// The X.224 request `request` with `RESTRICTED_ADMIN_MODE_REQUIRED` set, re-encoded.
pub fn with_restricted_admin(request: &[u8]) -> Result<Vec<u8>, Failure> {
    let mut decoded = decode::<X224<nego::ConnectionRequest>>(request)
        .map_err(|e| fail(FailCode::Internal, format!("the X.224 request: {e}")))?;
    decoded.0.flags |= nego::RequestFlags::RESTRICTED_ADMIN_MODE_REQUIRED;
    ironrdp_core::encode_vec(&decoded)
        .map_err(|e| fail(FailCode::Internal, format!("the X.224 request: {e}")))
}

/// A confirm's flags: a `Failure` confirm is the server refusing NLA.
fn confirm_flags(confirm: &[u8]) -> Result<nego::ResponseFlags, Failure> {
    match decode::<X224<nego::ConnectionConfirm>>(confirm) {
        Ok(X224(nego::ConnectionConfirm::Response { flags, .. })) => Ok(flags),
        Ok(X224(nego::ConnectionConfirm::Failure { code })) => Err(fail(
            FailCode::TargetUnsupported,
            format!("the RDP server doesn't offer NLA: {code:?}"),
        )),
        Err(e) => Err(fail(
            FailCode::TargetProtocol,
            format!("the RDP server's X.224 confirm: {e}"),
        )),
    }
}

#[cfg(test)]
#[path = "credssp_tests.rs"]
mod tests;
