// SPDX-License-Identifier: CC0-1.0

//! WHO a request to a cluster's Kubernetes API server speaks for.
//!
//! An IAM principal reaches a cluster's Kubernetes API with a bearer token it builds
//! out of its own AWS credential — the `k8s-aws-v1.` token a kubeconfig's
//! credential plugin produces, which carries a presigned
//! `sts:GetCallerIdentity` request — and the cluster maps that principal to a
//! Kubernetes identity through its ACCESS ENTRIES: `AccessEntry$username` is "the
//! name of a user that can authenticate to your cluster" and
//! `AccessEntry$kubernetesGroups` "the value of `kubernetesGroups` is a list of
//! Kubernetes groups that the principal is a member of". So the username and the
//! groups a request is authorized and audited under are the ENTRY's, never anything
//! derived from the request's own text.
//!
//! Which IAM principal the credential speaks for is the same question
//! `sts:GetCallerIdentity` answers, resolved from the same registries
//! ([`super::request_caller_principal_arn`] answers it for a control-plane call):
//! the session the access key id was minted for — a role session speaks for its
//! ROLE, the permanent principal an access entry can be filed under — else the IAM
//! user that holds the long-term key, else the credential this emulator publishes at
//! start.
//!
//! A Kubernetes API server AUTHENTICATES every request it serves, and the credential
//! of a request to this one is the bearer token it carries and nothing else: a
//! request with no `Authorization` header presents no credential, so it speaks for
//! NOBODY rather than for whichever principal an unsigned AWS call would be
//! attributed to. An anonymous request is answered the `401 Unauthorized` below
//! before anything is routed.
//!
//! A token is read as a credential only when it IS the request a credential plugin
//! presigns — a `GetCallerIdentity` call on the token service, carrying a complete
//! SigV4 query authorization within the window a presigned request may state
//! ([`presigns_the_caller_identity_call`]) — so a bearer token a client assembled out
//! of something else presents nothing, whatever key id it mentions, and is answered
//! the same `401 Unauthorized`.
//!
//! A token is bound to ONE cluster: the plugin signs the cluster's name into the
//! presigned request under `x-k8s-aws-id` ([`CLUSTER_ID_HEADER`]), so a token built
//! for another cluster speaks for nobody at this one however good its credential is.
//! The name is signed as a HEADER of that request rather than written into its URL,
//! so a token carries it in its SIGNATURE and nowhere else — which is why the
//! binding is established the way Amazon EKS's own authenticator establishes it:
//! the presigned request is SENT to the TOKEN SERVICE with that header set to THIS
//! cluster's name ([`token_verdict`]), and that service — which owns the
//! credential's secret — computes one signature over the request as sent. Its
//! answer is what authenticates the token on this address, which the framework does
//! not authenticate for it: a request whose signature it refuses speaks for nobody
//! here, whether because the credential is not one this emulator issued or because
//! the request was signed for another cluster. No signature is computed here, and a
//! cluster name a client writes as plain text — into the token's own URL, or into
//! the header it sends beside the token — is read only as a REJECTION of a token
//! whose text names another cluster, never as a claim that a token was built for
//! this one. A token presented outside the window its own presigned request states
//! is refused the same way: a presigned request authorizes nothing outside the
//! window it states.
//!
//! An emulator that verifies no signature anywhere ([`EmbeddedEmulator::credentials`]
//! hands out nothing, which is what `--auth off` leaves) has nothing to ask: the
//! token service would accept the request whatever signed it, so such a request is
//! served on what its token NAMES, exactly as every other surface of that emulator
//! serves one. This address is not the single exception to its own setting.
//!
//! A principal NEITHER mapping of the cluster names authenticates as nobody too, and
//! is answered that same `401 Unauthorized`.
//!
//! There are two mappings, and [`authenticate`] consults them in the order Amazon
//! EKS does: the cluster's ACCESS ENTRIES, then its `aws-auth` ConfigMap for a
//! cluster whose `authenticationMode` includes `CONFIG_MAP`
//! ([`super::kubernetes_aws_auth`]).

use super::kubernetes_objects::ApiRefusal;
use super::kubernetes_rbac::{AccessPolicyGrant, SubjectIdentity};
use super::ComAmazonawsEksAwswesleyfrontendState as ServiceStore;
use ::aws_smithy_runtime_api::client::http::HttpConnector as _;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::smithy_server_runtime::EmbeddedEmulator;
use ::std::time::{Duration, SystemTime};

/// The prefix the bearer token of an EKS kubeconfig carries, and the version of that
/// token this API server reads.
const EKS_BEARER_TOKEN_PREFIX: &str = "k8s-aws-v1.";

/// The scheme a bearer token is presented under in the `Authorization` header.
const BEARER_SCHEME: &str = "Bearer ";

/// The name the CLUSTER a bearer token was built for is bound into the token under.
///
/// A kubeconfig's credential plugin signs `x-k8s-aws-id` into the presigned
/// `sts:GetCallerIdentity` request the token carries, so one token is usable at one
/// cluster: that is what stops a token built for one cluster from being replayed at
/// another. A client that names the cluster beside the token sends it under the same
/// name.
pub const CLUSTER_ID_HEADER: &str = "x-k8s-aws-id";

/// What one presented bearer token names: the credential it was built from, and the
/// cluster it was built FOR when the token names one.
#[derive(Debug, Clone)]
pub struct PresentedToken {
    /// The access key id the token's presigned URL is scoped to.
    pub access_key_id: String,
    /// The cluster the token is bound to ([`CLUSTER_ID_HEADER`]), and `None` for a
    /// token whose URL names none.
    pub cluster_name: Option<String>,
    /// The presigned request the token carries, as the URL it is written in.
    ///
    /// It is kept because the cluster a token was built for is a claim of THAT
    /// request rather than of the token's text: the request is what the token
    /// service is asked to verify against this cluster's name
    /// ([`token_cluster`]).
    pub presigned_request: String,
}

/// The registries that answer which IAM principal an access key id speaks for, held
/// for as long as the cluster's API address is open.
///
/// They are the stores of the OTHER services in the same shared engine — the session
/// registry STS writes and the users and roles IAM holds — so the API server resolves
/// a credential against the very records `sts:AssumeRole` and `iam:CreateUser` wrote,
/// and an emulator that mounts neither resolves every credential to the published
/// one.
#[derive(Clone)]
pub struct ApiServerPrincipals {
    sessions: Option<::engine::ServiceState<sts_store::StsState>>,
    identities: Option<::engine::ServiceState<sts_store::IamState>>,
}

/// Written by hand rather than derived: what is diagnosable is whether the registries
/// are there at all, not what they hold.
impl ::std::fmt::Debug for ApiServerPrincipals {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("ApiServerPrincipals")
            .field("sessions", &self.sessions.is_some())
            .field("identities", &self.identities.is_some())
            .finish()
    }
}

impl ApiServerPrincipals {
    /// The registries in `engine`.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Self {
        Self {
            sessions: sts_store::service_state(engine),
            identities: sts_store::iam_state(engine),
        }
    }

    /// WHO the access key id `access_key_id` speaks for, and `None` for a
    /// credential that speaks for nobody — one naming a session whose window has
    /// run out.
    ///
    /// `access_key_id` is the credential a request PRESENTED
    /// ([`presented_access_key_id`]); a request that presented none never reaches
    /// here, because it authenticates as nobody.
    ///
    /// Reading only: no session is minted, moved or pruned here — a request to a
    /// cluster's API server is not what expires a credential. Call it with no store
    /// of THIS service held: it takes the other services' locks.
    #[must_use]
    pub fn caller(&self, access_key_id: &str, now: SystemTime) -> Option<ApiCaller> {
        if let Some(sessions) = &self.sessions {
            let store = sessions.lock();
            if let Some(session) = store.session(access_key_id) {
                if session.is_expired(now) {
                    // The credential named a session that has run out: it speaks for
                    // nobody rather than for the identity behind it.
                    return None;
                }
                // "The temporary security credentials … have the permissions of the
                // role": the permanent principal behind a role session is that role,
                // and the role is what an access entry is filed under. The session's
                // OWN principal is what the caller presents, which is the identity
                // the API server names it by.
                let presented = session.identity.arn.clone();
                return Some(ApiCaller::of(
                    session.role_arn.clone().unwrap_or_else(|| presented.clone()),
                    Some(presented),
                    &session.identity.user_id,
                ));
            }
        }
        let identity = match &self.identities {
            Some(identities) => {
                sts_store::long_term_identity(Some(&identities.lock()), access_key_id)
            }
            None => sts_store::long_term_identity(None, access_key_id),
        };
        Some(ApiCaller::of(identity.arn, None, &identity.user_id))
    }
}

/// WHO one request to a cluster's Kubernetes API server speaks for.
///
/// Two ARNs, because an IAM principal and the identity it PRESENTS are not always
/// the same: a role session's permanent principal is the role — the principal an
/// access entry and an `aws-auth` mapping are filed under — while the identity it
/// presents is the session itself, which is the name the API server knows it by
/// ([`super::access_entry_usernames`]).
#[derive(Debug, Clone)]
pub struct ApiCaller {
    /// The permanent IAM principal the credential speaks for: a role, an IAM
    /// user, or whatever other principal the registries resolved it to.
    pub principal_arn: String,
    /// The name of the assumed-role session the credential was minted for, and
    /// `None` for a long-term credential, which names no session.
    pub session_name: Option<String>,
    /// The account that principal belongs to, as its ARN names it.
    pub account_id: String,
    /// The unique id of that principal: the `UserId` `sts:GetCallerIdentity`
    /// reports for this credential, with the session it was minted for taken off
    /// ([`principal_unique_id`]).
    pub principal_id: String,
}

impl ApiCaller {
    /// The caller behind `principal_arn`, which `presented_arn` is the session
    /// principal of when the credential was a session's, and `user_id` the
    /// `UserId` of.
    fn of(principal_arn: String, presented_arn: Option<String>, user_id: &str) -> Self {
        let session_name = presented_arn.as_deref().and_then(|presented| {
            super::access_entry_usernames::assumed_role_session_name(presented)
                .map(str::to_string)
        });
        Self {
            account_id: super::access_entry_usernames::arn_account_id(&principal_arn).to_string(),
            principal_arn,
            session_name,
            principal_id: principal_unique_id(user_id).to_string(),
        }
    }

    /// `template` as the username THIS caller authenticates under: the
    /// placeholders Amazon EKS resolves per request, filled in from the
    /// credential this request presented.
    fn username(&self, template: &str) -> String {
        super::access_entry_usernames::resolved_username(
            template,
            self.session_name.as_deref(),
            &self.account_id,
        )
    }
}

/// The unique id of the IAM PRINCIPAL a credential's `UserId` names.
///
/// `sts:GetCallerIdentity` reports a temporary credential's `UserId` as the
/// principal's unique id and the session it was minted for joined by a colon
/// (`AssumedRoleUser$AssumedRoleId`: "the ARN and the assumed role ID … the role ID
/// is … followed by the specified session name"), while a long-term credential's
/// `UserId` is the holding principal's unique id alone. The id of the PRINCIPAL is
/// therefore what precedes the session, and the session name is reported on its own
/// beside it ([`ApiCaller::session_name`]) — so neither value repeats the other.
fn principal_unique_id(user_id: &str) -> &str {
    user_id
        .split_once(':')
        .map_or(user_id, |(principal_id, _session)| principal_id)
}

/// What the `Authorization` header of a Kubernetes API request PRESENTS, and `None`
/// for a header this server cannot read a credential out of at all.
///
/// The token is `k8s-aws-v1.` followed by the base64url form of a presigned
/// `sts:GetCallerIdentity` URL, so the credential it was built from is the one that
/// URL's own SigV4 credential scope names — read through the SAME readers every
/// service in this tree reads them with: `service_common::jwt::decode_base64url` for
/// the segment, the one base64url codec of this workspace, and
/// `service_common::request_access_key_id` for the scope, so a token and a presigned
/// call resolve to one credential. The CLUSTER the token was built for is read off
/// the same URL ([`CLUSTER_ID_HEADER`]).
///
/// A request carrying NO `Authorization` header presents no credential at all, and a
/// header that IS there but carries no credential this server can read — another
/// scheme, a token of another version, a segment that is not base64url, a URL that is
/// not a presigned `sts:GetCallerIdentity` request ([`presigns_the_caller_identity_call`]),
/// a URL with no credential scope — presents nothing either. Both are answered `None`,
/// which the caller turns into the `401 Unauthorized` the API server answers a request
/// it cannot authenticate: the Kubernetes API is reached with a bearer token, so a
/// request that carries none speaks for nobody rather than for the principal an
/// unsigned AWS call would be attributed to.
#[must_use]
pub fn presented_token(authorization: Option<&str>) -> Option<PresentedToken> {
    let header = authorization?;
    let token = header
        .strip_prefix(BEARER_SCHEME)
        .and_then(|token| token.trim().strip_prefix(EKS_BEARER_TOKEN_PREFIX))?;
    let url = ::service_common::jwt::decode_base64url(token)
        .and_then(|bytes| String::from_utf8(bytes).ok())?;
    let (parts, ()) = ::http::Request::builder()
        .uri(url.as_str())
        .body(())
        .ok()?
        .into_parts();
    // WHAT the token carries has to be the one request this token is: anything else is
    // not a credential a kubeconfig's plugin built for a cluster.
    if !presigns_the_caller_identity_call(&parts.uri) {
        return None;
    }
    let access_key_id = ::service_common::request_access_key_id(&parts);
    // The scope the presigned URL carries, and nothing when it carries none: that URL
    // is the whole credential the token presents.
    if access_key_id == no_credential_key_id() {
        return None;
    }
    let cluster_name = parts.uri.query().and_then(|query| {
        query.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            name.eq_ignore_ascii_case(CLUSTER_ID_HEADER)
                .then(|| value.to_string())
        })
    });
    Some(PresentedToken {
        access_key_id,
        cluster_name,
        presigned_request: url,
    })
}

/// What the service that owns a presented token's CREDENTIAL said about it, which
/// is what decides whether that token speaks for anybody at this cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenVerdict {
    /// The token service ACCEPTED the presigned request the token carries, sent to
    /// it with this cluster's name: the signature on that request is the one the
    /// credential's own secret produces over what was sent, so the credential is
    /// one this emulator issued and the request was not signed for another
    /// cluster.
    Verified,
    /// It REFUSED that request, or there was nothing to send it: a credential this
    /// emulator issued no secret for, a request whose signature does not cover this
    /// cluster's name because it was built for another cluster, and a request
    /// presented outside the window it states — so the token speaks for nobody
    /// here.
    Refused,
    /// Nothing about the token could be established, so the request is served on
    /// what the token NAMES: this emulator verifies no signature on any surface.
    Unverified,
}

/// What the token service says about the token `presented`, asked at the cluster
/// `cluster_name` the request arrived at.
///
/// The token IS a presigned `sts:GetCallerIdentity` request, and the cluster it was
/// built for is signed into it as the `x-k8s-aws-id` HEADER of that request — the
/// value itself is in neither the URL nor the bearer token. So this surface
/// establishes both halves of what it needs the way Amazon EKS's own authenticator
/// does: it SENDS that request to the token service with that header set to this
/// cluster's name, and that service — which owns the credential's secret —
/// computes one signature over the request as sent. It accepts a request signed by
/// a credential this emulator issued for this cluster, and refuses a credential it
/// issued no secret for as well as a request signed for another cluster, whose
/// signature does not cover what was sent. The verification is therefore the
/// emulator's own, on the surface the framework does not authenticate, and nothing
/// here computes a signature.
///
/// A cluster name a CLIENT wrote as plain text — into the presigned request's own
/// query, and into the header it sends beside the token (`named_beside_the_token`)
/// — is read only as a REJECTION: a token whose own text says it was built
/// elsewhere needs nothing more asked of it, while a name that IS this cluster's
/// establishes nothing, because the client wrote it. That is the one reading that
/// needs nothing verified, and it is taken first.
///
/// Two things are then asked before the token service is: whether this emulator
/// verifies a signature at all ([`EmbeddedEmulator::credentials`] hands out
/// nothing when it does not, which is what `--auth off` leaves), and whether the
/// window the presigned request itself states still covers `now`.
///
/// The first leaves the token [`TokenVerdict::Unverified`], which is no claim about
/// it: such an emulator would accept the request whatever signed it, and it checks
/// no signature on any surface — this address must not be its single exception. The
/// second is a REFUSAL: a presigned request is valid in the window it states and
/// nowhere else, so one presented outside its own window authenticates nobody, the
/// way the authentication token of every other data plane of this tree is held to
/// its window (`service-com-amazonaws-rds-amazonrdsv19`'s
/// `state::data_plane::iam_auth_token`).
///
/// Call it with no store of this service held: it reaches the token service.
pub async fn token_verdict(
    presented: &PresentedToken,
    named_beside_the_token: Option<&str>,
    cluster_name: &str,
    callback: &EmbeddedEmulator,
    now: SystemTime,
) -> TokenVerdict {
    // The one reading that needs nothing verified: a cluster the token's own text
    // names. It can only RULE THIS CLUSTER OUT, and does so whatever the emulator
    // verifies, because comparing two names establishes nothing that a signature
    // would have to.
    let stated = presented
        .cluster_name
        .as_deref()
        .or(named_beside_the_token);
    if stated.is_some_and(|named| named != cluster_name) {
        return TokenVerdict::Refused;
    }
    if callback.credentials().is_empty() {
        return TokenVerdict::Unverified;
    }
    // A token whose presigned request this server cannot read again, and one
    // presented outside the window that request states, are both tokens nothing can
    // accept.
    let Ok(url) = presented.presigned_request.parse::<::http::Uri>() else {
        return TokenVerdict::Refused;
    };
    if !within_its_window(&url, now) {
        return TokenVerdict::Refused;
    }
    match token_service_verdict(&presented.presigned_request, cluster_name, callback).await {
        Some(true) => TokenVerdict::Verified,
        Some(false) => TokenVerdict::Refused,
        None => TokenVerdict::Unverified,
    }
}

/// Whether the token service ACCEPTED the presigned request `url` as one signed by
/// a credential it holds for a cluster named `cluster_name`, and `None` when its
/// answer says nothing about that — a call that reached no service, and a refusal of
/// another class.
///
/// The request is sent EXACTLY as the token carries it, with the one header the
/// cluster's authenticator adds: `x-k8s-aws-id`, naming the cluster the request
/// arrived at. A request the plugin signed that header into therefore verifies only
/// at the cluster it was built for; one that signed no such header is verified for
/// its credential alone, the header being no part of what it signed.
///
/// NOTHING HERE LEAVES THIS PROCESS. The request is handed to the emulator's own
/// in-process transport ([`EmbeddedEmulator::http_connector`], the seam every
/// cross-service call of this crate goes over), which routes it to the emulated
/// service that claims it by its credential scope. No socket is opened and no name
/// is resolved, whichever host the token's own URL names.
async fn token_service_verdict(
    url: &str,
    cluster_name: &str,
    callback: &EmbeddedEmulator,
) -> Option<bool> {
    let request = ::http::Request::get(url)
        .header(CLUSTER_ID_HEADER, cluster_name)
        .body(::aws_smithy_types::body::SdkBody::empty())
        .ok()?;
    let request = ::aws_smithy_runtime_api::http::Request::try_from(request).ok()?;
    let answered = callback.http_connector().call(request).await.ok()?;
    // The front door's own refusal of a call that reached no service is not the
    // token service's answer, so it says nothing about the token.
    let reached_nothing = answered
        .body()
        .bytes()
        .is_some_and(::service_common::in_process_refusal::is_transport_refusal);
    if reached_nothing {
        return None;
    }
    let status = answered.status().as_u16();
    if (200..300).contains(&status) {
        return Some(true);
    }
    // The two statuses a credential that does not authenticate is refused with;
    // every other answer is about something else.
    matches!(status, 401 | 403).then_some(false)
}

/// Whether `now` lies in the window the presigned request `url` states: from the
/// instant it was signed at, for as long as it says it is valid.
fn within_its_window(url: &::http::Uri, now: SystemTime) -> bool {
    let query = url.query().unwrap_or_default();
    let parameter = |name: &str| ::service_common::query_parameter(query, name);
    let Some(signed_at) = parameter(DATE_PARAMETER).and_then(signing_instant) else {
        return false;
    };
    let Some(seconds) = parameter(EXPIRES_PARAMETER).and_then(|expires| expires.parse().ok())
    else {
        return false;
    };
    (signed_at..=signed_at + Duration::from_secs(seconds)).contains(&now)
}

/// The instant `X-Amz-Date` names, in the basic ISO 8601 form SigV4 writes it in
/// (`20260101T010203Z`), read through the calendar of the `chrono` crate rather
/// than by hand.
fn signing_instant(stamp: &str) -> Option<SystemTime> {
    let parsed = ::chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ").ok()?;
    let seconds = u64::try_from(parsed.and_utc().timestamp()).ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
}

/// The sentinel the one credential reader of this workspace answers for a request
/// that carries no credential scope, taken from that reader rather than restated
/// here: a presigned URL whose scope reads as this names no credential, so the token
/// built from it presents none.
fn no_credential_key_id() -> String {
    let (parts, ()) = ::http::Request::new(()).into_parts();
    ::service_common::request_access_key_id(&parts)
}

/// The query-protocol action a token's URL has to call.
const CALLER_IDENTITY_ACTION: &str = "GetCallerIdentity";

/// The signing name the token's credential scope has to name: the token IS a
/// presigned call to that service, so a scope naming another one is a credential
/// presented for something else.
const STS_SIGNING_NAME: &str = "sts";

/// The one algorithm a SigV4 presigned URL states, and the parameters it carries its
/// authorization in (AWS General Reference, *Authenticating requests: using query
/// parameters*).
const SIGV4_ALGORITHM: &str = "AWS4-HMAC-SHA256";
const ALGORITHM_PARAMETER: &str = "X-Amz-Algorithm";
const SIGNATURE_PARAMETER: &str = "X-Amz-Signature";
const EXPIRES_PARAMETER: &str = "X-Amz-Expires";
const DATE_PARAMETER: &str = "X-Amz-Date";
const ACTION_PARAMETER: &str = "Action";

/// The longest validity window a SigV4 query authorization may state: "the maximum
/// value is 604800 seconds (seven days)" (AWS General Reference, *Authenticating
/// requests: using query parameters*, `X-Amz-Expires`). A URL stating more than that,
/// or none at all, is not a presigned request.
const MAX_PRESIGN_WINDOW_SECONDS: u64 = 604_800;

/// Whether `url` IS the request a kubeconfig's credential plugin presigns: a
/// `GetCallerIdentity` call, signed for the token service, carrying a complete SigV4
/// query authorization whose validity window is one a presigned request may state.
///
/// A bearer token is accepted for what it IS, not for the key id it happens to
/// mention: a URL that calls something else, that was signed for another service, or
/// that carries no signature or an out-of-bounds window is not such a token, so it
/// presents no credential and the request is answered the `401 Unauthorized` of a
/// request this server cannot authenticate.
///
/// The SIGNATURE over that request is not recomputed here, and no service in this tree
/// recomputes one: a credential's secret is the emulator's authentication layer's to
/// hold and that layer is what verifies a signature
/// ([`::service_common::authentication_refusal`]), so what a service decides is which
/// principal a credential speaks for — the same question, resolved from the same
/// registries, that `sts:GetCallerIdentity` answers for the very call this token
/// carries ([`ApiServerPrincipals::caller`]).
fn presigns_the_caller_identity_call(url: &::http::Uri) -> bool {
    let query = url.query().unwrap_or_default();
    // Each parameter is read through this tree's ONE reader of a raw query parameter,
    // the same one the credential scope above is read with.
    let parameter = |name: &str| ::service_common::query_parameter(query, name);
    let calls_the_action = parameter(ACTION_PARAMETER) == Some(CALLER_IDENTITY_ACTION);
    let signed = parameter(ALGORITHM_PARAMETER) == Some(SIGV4_ALGORITHM)
        && parameter(SIGNATURE_PARAMETER).is_some_and(|signature| !signature.is_empty());
    let within_the_window = parameter(EXPIRES_PARAMETER).is_some_and(|expires| {
        expires
            .parse::<u64>()
            .is_ok_and(|seconds| seconds > 0 && seconds <= MAX_PRESIGN_WINDOW_SECONDS)
    });
    let signed_for_the_token_service =
        ::service_common::presigned_url_credential::signed_for(url).as_deref()
            == Some(STS_SIGNING_NAME);
    calls_the_action && signed && within_the_window && signed_for_the_token_service
}

/// The Kubernetes identity the cluster keyed `key` maps the calling IAM principal
/// to, or the `401 Unauthorized` a principal the cluster maps to nobody is answered
/// with.
///
/// The cluster has two mappings, and they are consulted in the order Amazon EKS
/// consults them: the ACCESS ENTRY for the principal first, then — for a cluster
/// whose `authenticationMode` includes `CONFIG_MAP` — the `aws-auth` ConfigMap
/// ([`super::kubernetes_aws_auth`]). So an access entry for a principal takes
/// precedence over a ConfigMap mapping of the same principal, and deleting that
/// entry falls back to the ConfigMap; a cluster in `API` mode alone has no
/// ConfigMap mapping to fall back to.
///
/// Either way the username is the mapping's own, with the placeholders Amazon EKS
/// resolves per request filled in from the credential THIS request presented
/// ([`ApiCaller::username`]).
pub fn authenticate(
    store: &ServiceStore,
    key: &(String, String),
    caller: &ApiCaller,
) -> Result<SubjectIdentity, ApiRefusal> {
    let cluster = store.clusters.get(key).ok_or_else(ApiRefusal::unauthorized)?;
    if let Some(entry) = cluster.access_entries.get(&caller.principal_arn) {
        let grants = entry
            .associated_policies
            .values()
            .filter_map(|association| {
                Some(AccessPolicyGrant {
                    policy_name: super::access_policy_name(&association.policy_arn)?.to_string(),
                    namespaces: (association.scope_type == super::ACCESS_SCOPE_TYPE_NAMESPACE)
                        .then(|| association.namespaces.clone()),
                })
            })
            .collect();
        return Ok(SubjectIdentity {
            username: caller.username(&entry.username),
            groups: SubjectIdentity::authenticated_groups(&entry.kubernetes_groups),
            grants,
            principal_arn: caller.principal_arn.clone(),
            principal_id: caller.principal_id.clone(),
            session_name: caller.session_name.clone(),
        });
    }
    if cluster.authenticates_through_config_map() {
        if let Some(mapping) = store
            .kubernetes_api
            .get(key)
            .and_then(|plane| plane.objects.aws_auth_mapping(&caller.principal_arn))
        {
            return Ok(SubjectIdentity {
                username: caller.username(&mapping.username),
                groups: SubjectIdentity::authenticated_groups(&mapping.groups),
                // The ConfigMap maps a principal to a username and groups and
                // nothing else: EKS access policies are associated to an access
                // ENTRY, so a principal mapped this way carries none and what it
                // may do is decided by the cluster's own RBAC objects alone.
                grants: Vec::new(),
                principal_arn: caller.principal_arn.clone(),
                principal_id: caller.principal_id.clone(),
                session_name: caller.session_name.clone(),
            });
        }
    }
    Err(ApiRefusal::unauthorized())
}
