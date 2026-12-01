// SPDX-License-Identifier: CC0-1.0

//! The OAUTH2 half of this plane's resource-credential flow: which OAuth2 credential
//! provider a `resourceCredentialProviderName` names, the address a user authorizes that
//! provider's access at, and the resource access token a flow ends in.
//!
//! An OAuth2 credential provider belongs to this account's TOKEN VAULT, which the AgentCore
//! CONTROL plane owns — this plane creates none, and the only identifier a request carries for
//! one is the provider's name — so the name is resolved against the component that OWNS the
//! provider ([`oauth2_provider_of_name`]) rather than against any record of this plane, the
//! same idiom the API key half beside it uses ([`super::api_key_secret_of_provider`]). A name
//! that plane holds no provider under is refused with this plane's one sentence for a
//! resource-credential miss ([`super::RESOURCE_CREDENTIAL_PROVIDER_NOT_FOUND_MESSAGE`]).
//!
//! # What a flow hands back
//!
//! Which of the two outputs a call is answered with is decided by the flow it asks for and by
//! what this account already holds, never by the bytes of the request:
//!
//! * a flow that needs a USER to authorize gets the ADDRESS that authorization happens at
//!   ([`resource_oauth2_authorization_url`]) together with the session it belongs to
//!   ([`super::ResourceTokenAuthSessions`]), until the user has authorized;
//! * a flow that needs no user, and one whose session the user has authorized, gets the
//!   ACCESS TOKEN of the resource ([`mint_resource_oauth2_token`]), recorded against the grant
//!   it was issued under ([`IssuedResourceOauth2Tokens`]) so the same grant is answered with
//!   the same token for as long as that token lives.
//!
//! The address is the consent page of THIS emulator, so a user agent handed one reaches this
//! emulator rather than a vendor's authorization server on the public internet, and it is
//! addressed by the PUSHED authorization request the session stands for and by nothing else
//! (RFC 9126 §4's `request_uri`, which is the shape `RequestUri` spells a session URI in:
//! `urn:ietf:params:oauth:request_uri:…`). The parameters of that authorization request — the
//! scopes, the recipients, the caller's own `customParameters` — are not on the address: they
//! belong to the pushed request, which is the session record itself.
//!
//! # Where a resource access token comes from
//!
//! AWS obtains it from the provider's authorization server. This emulator makes no outbound
//! connection, so it MINTS the token itself, exactly as this plane mints a workload access
//! token ([`super::mint_workload_access_token`]): an unsecured JWS whose every claim is
//! computed from the request and from stored state — the authorization server the provider is
//! configured against as the issuer, the subject the grant acts for, the scopes the request
//! asked for, the recipients it named, and the window the issuance was recorded with. Nothing
//! is signed, and nothing here reports a token as signed.
//!
//! The registry is bounded by the window of each issuance and by
//! [`MAX_ISSUED_RESOURCE_OAUTH2_TOKENS`], both materialised on the WRITE path, so the tokens a
//! caller can obtain cannot grow the process heap without end.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, SystemTime};

use ::service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control_plane;
use control_plane::ops::types::{Oauth2Discovery, Oauth2ProviderConfigOutput};

/// `SessionStatus`'s `IN_PROGRESS`: the user's authorization session is under way, which is
/// what a flow waiting on a user is answered with (source:
/// [`crate::ops::types::SESSION_STATUS_VALUES`], from `smithy_query(query="shape",
/// shape="SessionStatus")`).
pub const SESSION_STATUS_IN_PROGRESS: &str = "IN_PROGRESS";

/// `SessionStatus`'s `FAILED`: the session the request named is one no live authorization of
/// this account stands behind, so the flow it belongs to cannot be carried further.
pub const SESSION_STATUS_FAILED: &str = "FAILED";

/// `Oauth2FlowType`'s `M2M` — the machine-to-machine flow, which involves no user (source:
/// [`crate::ops::types::OAUTH2_FLOW_TYPE_VALUES`], from `smithy_query(query="shape",
/// shape="Oauth2FlowType")`).
pub const OAUTH2_FLOW_M2M: &str = "M2M";

/// `Oauth2FlowType`'s `USER_FEDERATION` — the three-legged flow, which a user authorizes.
pub const OAUTH2_FLOW_USER_FEDERATION: &str = "USER_FEDERATION";

/// `Oauth2FlowType`'s `ON_BEHALF_OF_TOKEN_EXCHANGE` — the exchange of the user's own token the
/// workload access token was obtained from, which needs no further authorization by the user.
pub const OAUTH2_FLOW_ON_BEHALF_OF_TOKEN_EXCHANGE: &str = "ON_BEHALF_OF_TOKEN_EXCHANGE";

/// How long a resource access token this plane issues stays valid.
///
/// AWS publishes no lifetime for one — the provider's authorization server decides it there —
/// so this window is the EMULATOR's own: long enough for a workload to use the token it just
/// obtained across a working session, short enough that a caller can observe one run out.
pub const RESOURCE_OAUTH2_TOKEN_TTL: Duration = Duration::from_secs(3_600);

/// The most resource access tokens this emulator holds at once.
///
/// An EMULATOR ceiling, not an AWS quota: every grant a caller obtains a token for appends one
/// record, so without a ceiling a caller looping over grants would grow the process heap
/// without end. The issuance expiring soonest gives way first, so the tokens still usable are
/// the ones that stay.
pub const MAX_ISSUED_RESOURCE_OAUTH2_TOKENS: usize = 10_000;

/// The grant one resource access token was issued under: everything that decides WHICH token a
/// call is entitled to, so a call asking for the same thing is answered with the token already
/// issued and a call asking for anything else is not.
///
/// The scopes are a SET: "the OAuth scopes being requested" name what the token may be used
/// for, and two requests naming the same scopes in either order ask for the same token.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ResourceOauth2Grant {
    /// The workload identity the presented workload access token was issued from.
    pub workload_name: String,
    /// The user the token acts for, and `None` for a flow that acts for the workload itself.
    pub user_id: Option<String>,
    /// The resource credential provider the token is of.
    pub resource_credential_provider_name: String,
    /// The `Oauth2FlowType` the token was obtained through.
    pub oauth2_flow: String,
    /// The scopes the token carries.
    pub scopes: BTreeSet<String>,
    /// The recipients the token names, in the order the request named them: a token issued for
    /// one set of recipients is not a token for another, and `aud` is ordered as it was asked
    /// for.
    pub recipients: Vec<String>,
}

impl ResourceOauth2Grant {
    /// The grant a request asks for.
    #[must_use]
    pub fn new(
        workload_name: &str,
        user_id: Option<&str>,
        resource_credential_provider_name: &str,
        oauth2_flow: &str,
        scopes: &[String],
        recipients: &[String],
    ) -> Self {
        Self {
            workload_name: workload_name.to_string(),
            user_id: user_id.map(str::to_string),
            resource_credential_provider_name: resource_credential_provider_name.to_string(),
            oauth2_flow: oauth2_flow.to_string(),
            scopes: scopes.iter().cloned().collect(),
            recipients: recipients.to_vec(),
        }
    }

    /// The grant's scopes as one OAuth 2.0 `scope` value: space-delimited, which is how a
    /// scope list is carried both in an authorization request and in an access token's own
    /// `scope` claim (RFC 6749 §3.3).
    #[must_use]
    pub fn scope_parameter(&self) -> String {
        self.scopes
            .iter()
            .map(String::as_str)
            .collect::<Vec<&str>>()
            .join(" ")
    }

    /// Who the token speaks for: the user when the grant acts for one, else the workload
    /// identity itself.
    #[must_use]
    pub fn subject(&self) -> &str {
        self.user_id.as_deref().unwrap_or(&self.workload_name)
    }
}

/// One resource access token this plane issued, and the window it is valid in.
#[derive(Clone, PartialEq, Eq)]
pub struct IssuedResourceOauth2Token {
    /// The token itself, which is what a call of the grant is answered with.
    pub token: String,
    /// When it was issued, which is its own `iat`.
    pub issued_at: SystemTime,
    /// When it stops being valid, which is its own `exp`.
    pub expires_at: SystemTime,
}

/// Reports the window and NOT the token: the token is a bearer credential of the resource, so
/// a derived rendering would put it into whatever formatted the record, a log line included.
impl ::std::fmt::Debug for IssuedResourceOauth2Token {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("IssuedResourceOauth2Token")
            .field("issued_at", &self.issued_at)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Every resource access token this plane issued and has not pruned, keyed by the grant it was
/// issued under.
#[derive(Default)]
pub struct IssuedResourceOauth2Tokens {
    issued: HashMap<ResourceOauth2Grant, IssuedResourceOauth2Token>,
}

/// Reports how many issuances are held and nothing else, for the reason
/// [`IssuedResourceOauth2Token`]'s own rendering withholds the token. The issuances stay
/// readable through [`IssuedResourceOauth2Tokens::issued`] by a caller naming a grant.
impl ::std::fmt::Debug for IssuedResourceOauth2Tokens {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("IssuedResourceOauth2Tokens")
            .field("issued", &self.issued.len())
            .finish_non_exhaustive()
    }
}

impl IssuedResourceOauth2Tokens {
    /// Record that this plane issued `issued` for `grant`.
    ///
    /// Prunes first: an issuance the clock has already ended is dropped, which is owed at this
    /// instant whether or not anybody asked for a token, and at the ceiling the issuance
    /// expiring soonest gives way, with the grant breaking a tie so eviction is deterministic.
    pub fn record(
        &mut self,
        grant: ResourceOauth2Grant,
        issued: IssuedResourceOauth2Token,
        now: SystemTime,
    ) {
        self.prune(now);
        while self.issued.len() >= MAX_ISSUED_RESOURCE_OAUTH2_TOKENS {
            let soonest = self
                .issued
                .iter()
                .min_by(|left, right| {
                    (left.1.expires_at, left.0).cmp(&(right.1.expires_at, right.0))
                })
                .map(|(key, _)| key.clone());
            match soonest {
                Some(key) => {
                    self.issued.remove(&key);
                }
                None => break,
            }
        }
        self.issued.insert(grant, issued);
    }

    /// The token issued for `grant`, when this plane issued one and it has not expired at
    /// `now`. `None` for a grant no token was issued for, and for one the clock has run out
    /// on.
    ///
    /// A READ: nothing is written here, so two callers asking about one grant are answered
    /// alike.
    #[must_use]
    pub fn issued(
        &self,
        grant: &ResourceOauth2Grant,
        now: SystemTime,
    ) -> Option<&IssuedResourceOauth2Token> {
        self.issued.get(grant).filter(|held| now < held.expires_at)
    }

    /// How many issuances the registry holds, expired ones included until the next write
    /// prunes them.
    #[must_use]
    pub fn len(&self) -> usize {
        self.issued.len()
    }

    /// Whether the registry holds no issuance at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.issued.is_empty()
    }

    /// Drop what the clock has already made unusable.
    fn prune(&mut self, now: SystemTime) {
        self.issued.retain(|_, held| now < held.expires_at);
    }
}

/// What this plane needs of one OAuth2 credential provider to carry a flow of it: how the
/// owning plane addresses the provider, the client it identifies itself to the authorization
/// server as, and the authorization server itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceOauth2Provider {
    pub credential_provider_arn: String,
    /// The `clientId` the provider is configured with, which a vendor's configuration may
    /// leave unstated.
    pub client_id: Option<String>,
    /// The issuer of the authorization server the provider authenticates against, when its
    /// configuration states one.
    pub authorization_server_issuer: Option<String>,
}

/// Why a flow of the OAuth2 credential provider a request named cannot be carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceOauth2ProviderProblem {
    /// The account holds no OAuth2 credential provider of that name. The modelled
    /// `ResourceNotFoundException`.
    NoSuchProvider,
    /// The store of the plane that owns credential providers could not be reached, which is
    /// this emulator's fault and not the request's.
    OwnerStoreUnavailable,
}

/// The resource a call addressing the OAuth2 credential provider `name` acts on: the provider
/// as the plane that owns the token vault addresses it, in this account's default vault.
///
/// Built from the REQUEST alone — the name it carried and the region it was signed for — so
/// the authorization decision taken on it discloses nothing about whether that provider
/// exists.
#[must_use]
pub fn oauth2_credential_provider_resource(region: &str, name: &str) -> String {
    control_plane::state::oauth2_credential_provider_arn(
        region,
        control_plane::state::DEFAULT_TOKEN_VAULT_ID,
        name,
    )
}

/// The OAuth2 credential provider `name`, from the store of the plane that owns the account's
/// token vault.
///
/// A READ of that plane's store: it answers exactly what `GetOauth2CredentialProvider` would
/// answer at this instant, with no transition left to materialise, so a provider that plane has
/// deleted stops resolving here at the same moment.
pub fn oauth2_provider_of_name<Eng: Send + Sync + 'static>(
    engine: &Eng,
    name: &str,
) -> Result<ResourceOauth2Provider, ResourceOauth2ProviderProblem> {
    let Some(control) = control_plane::state::service_state(engine) else {
        return Err(ResourceOauth2ProviderProblem::OwnerStoreUnavailable);
    };
    let store = control.lock();
    let held = store
        .oauth2_credential_providers
        .get(name)
        .ok_or(ResourceOauth2ProviderProblem::NoSuchProvider)?;
    let (discovery, client_id) = configured_authorization_server(&held.config_output);
    Ok(ResourceOauth2Provider {
        credential_provider_arn: held.credential_provider_arn.clone(),
        client_id: client_id.cloned(),
        authorization_server_issuer: issuer_of_discovery(discovery),
    })
}

/// The authorization server and the client id a provider's configuration states, whichever
/// vendor's member of the union carries it — every member of `Oauth2ProviderConfigOutput`
/// declares the same two (`smithy_query(query="shape",
/// shape="Oauth2ProviderConfigOutput")` of the owning plane's model).
fn configured_authorization_server(
    config: &Oauth2ProviderConfigOutput,
) -> (&Oauth2Discovery, Option<&String>) {
    match config {
        Oauth2ProviderConfigOutput::customOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
        Oauth2ProviderConfigOutput::googleOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
        Oauth2ProviderConfigOutput::githubOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
        Oauth2ProviderConfigOutput::slackOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
        Oauth2ProviderConfigOutput::salesforceOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
        Oauth2ProviderConfigOutput::microsoftOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
        Oauth2ProviderConfigOutput::atlassianOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
        Oauth2ProviderConfigOutput::linkedinOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
        Oauth2ProviderConfigOutput::includedOauth2ProviderConfig(held) => {
            (&held.oauth_discovery, held.client_id.as_ref())
        }
    }
}

/// The segment that separates an issuer from the well-known location its authorization-server
/// metadata is published at (RFC 8414 §3), which is how the owning plane composes a discovery
/// URL from an issuer
/// ([`control_plane::state::discovery_url_for_issuer`]).
const WELL_KNOWN_SEGMENT: &str = "/.well-known/";

/// The issuer of the authorization server a provider's discovery describes: the one the
/// metadata states, else the issuer the metadata document's own location is published under.
///
/// A discovery that is a URL alone describes the server only by where its document is, and
/// this emulator fetches no document, so the issuer is the one thing read off it.
fn issuer_of_discovery(discovery: &Oauth2Discovery) -> Option<String> {
    let issuer = match discovery {
        Oauth2Discovery::authorizationServerMetadata(metadata) => metadata.issuer.clone(),
        Oauth2Discovery::discoveryUrl(url) => url
            .split_once(WELL_KNOWN_SEGMENT)
            .map(|(issuer, _document)| issuer.to_string())?,
    };
    (!issuer.trim().is_empty()).then_some(issuer)
}

/// Whether the workload identity `workload_name` lets a flow of this account return to
/// `return_url`.
///
/// `resourceOauth2ReturnUrl` "must be one of the provided URLs configured for the workload
/// identity" (`smithy_query(query="doc", shape="GetResourceOauth2TokenRequest",
/// member="resourceOauth2ReturnUrl")`), and those URLs are the identity's own
/// `allowedResourceOauth2ReturnUrls`, held by the plane that owns workload identities — so the
/// decision is read off that plane's record and an identity configuring none admits no return
/// URL at all.
///
/// `None` when the owning plane's store could not be reached, which a handler answers with a
/// modelled server error rather than by admitting the URL.
#[must_use]
pub fn resource_oauth2_return_url_allowed<Eng: Send + Sync + 'static>(
    engine: &Eng,
    workload_name: &str,
    return_url: &str,
) -> Option<bool> {
    let control = control_plane::state::service_state(engine)?;
    let store = control.lock();
    let allowed = store
        .workload_identities
        .get(workload_name)
        .and_then(|held| held.allowed_resource_oauth2_return_urls.as_ref())
        .is_some_and(|urls| urls.iter().any(|url| url == return_url));
    Some(allowed)
}

/// How this plane words the refusal of a return URL the workload identity the call acts for
/// does not allow: the member at fault and the identity whose configuration decides it. The
/// presented URL is not quoted back — the remedy is to configure it on the identity or to name
/// one already configured.
#[must_use]
pub fn resource_oauth2_return_url_not_allowed(workload_name: &str) -> String {
    format!(
        "resourceOauth2ReturnUrl must be one of the allowedResourceOauth2ReturnUrls configured \
         for workload identity {workload_name}"
    )
}

/// How this plane words the refusal of a user flow whose workload access token acts for no
/// user: a three-legged flow is authorized BY a user, so there is nobody to authorize it.
#[must_use]
pub fn resource_oauth2_flow_needs_a_user(oauth2_flow: &str) -> String {
    format!(
        "oauth2Flow {oauth2_flow} acts on behalf of a user, so the workloadIdentityToken must \
         be one obtained for a user"
    )
}

/// The path this plane serves the user authorization of an OAuth2 resource-token flow at,
/// beneath the `/identities` prefix every credential route of this service is served under
/// (`smithy_query(query="operation", operation="GetResourceOauth2Token")` reports the URI
/// `/identities/oauth2/token`), beside the callback the owning plane publishes for a vendor to
/// redirect to ([`control_plane::state::OAUTH2_AUTHORIZATION_CALLBACK_PATH`]).
const OAUTH2_AUTHORIZATION_PATH: &str = "/identities/oauth2/authorize";

/// The one query field the consent page is addressed by: the `request_uri` of the authorization
/// request that was PUSHED for the session (RFC 9126 §4), which is what `RequestUri`'s own
/// pattern spells a session URI as — `urn:ietf:params:oauth:request_uri:…` (`smithy_query(query
/// ="shape", shape="RequestUri")`).
const REQUEST_URI_FIELD: &str = "request_uri";

/// The address a user authorizes one resource-token flow at: the consent page of THIS emulator,
/// addressed by the pushed authorization request the session stands for and by nothing else.
///
/// A URL a user agent opens later has to lead back to this emulator, so the address is composed
/// on the endpoint the emulator is served at ([`::smithy_server_runtime::OperationContext::endpoint`])
/// rather than on a host AWS answers on. It carries no signature and no expiry of its own: the
/// authorization request it names is the session this plane handed out, so the session's own
/// window is what the address stops working with, and the handle is unguessable because the
/// session URI is.
///
/// The parameters of the authorization request are NOT on it — the scopes, the recipients and
/// the caller's own parameters belong to the pushed request, which is the record this plane
/// holds, and a pushed request is addressed by its `request_uri` alone.
#[must_use]
pub fn resource_oauth2_authorization_url(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    session_uri: &str,
) -> String {
    // `RequestUri`'s pattern admits `urn:ietf:params:oauth:request_uri:[a-zA-Z0-9-._~]+` only,
    // and every one of those characters is one a query field carries as it stands (RFC 3986
    // §3.4), so the handle needs no escaping to survive the round trip.
    format!(
        "{}{OAUTH2_AUTHORIZATION_PATH}?{REQUEST_URI_FIELD}={session_uri}",
        ctx.endpoint().as_str()
    )
}

/// The claims of one resource access token that are not the grant itself: who issued it, who
/// it is for, and which client obtained it.
#[derive(Debug, Clone)]
pub struct ResourceOauth2TokenIssuer<'a> {
    /// The authorization server the token is issued by: the one the provider is configured
    /// against, else this service's own identity-plane authority for a provider whose
    /// configuration states no issuer.
    pub issuer: &'a str,
    /// The client the provider identifies itself to the authorization server as.
    pub client_id: Option<&'a str>,
}

/// Mint the resource access token for `grant`, valid from `issued_at` until `expires_at`.
///
/// The token is an UNSECURED JWS in compact serialization (RFC 7515 §6, "Using the Algorithm
/// none"): `base64url(header) '.' base64url(claims) '.'`, with an empty signature segment —
/// the same form this plane's workload access tokens take
/// ([`super::mint_workload_access_token`]), and for the same reason: the authorization server
/// that signs one in AWS is not reachable from this emulator, so the form RFC 7515 defines for
/// a JWS carrying no signature is issued rather than bytes that would only look like one.
///
/// Every claim is computed from the request and from stored state, and each is the one RFC 9068
/// §2.2 names for an OAuth 2.0 access token: the issuing authorization server, the recipients,
/// the subject the grant acts for, the client that obtained it, the window the issuance was
/// recorded with, the scopes asked for, and a `jti` taken from the engine-wide sequence so two
/// tokens minted in one second are never the same token.
#[must_use]
pub fn mint_resource_oauth2_token(
    issuer: &ResourceOauth2TokenIssuer<'_>,
    grant: &ResourceOauth2Grant,
    issued_at: SystemTime,
    expires_at: SystemTime,
    seq: u64,
) -> String {
    let mut claims = ::serde_json::json!({
        "iss": issuer.issuer,
        "sub": grant.subject(),
        "scope": grant.scope_parameter(),
        "iat": super::unix_seconds(issued_at),
        "exp": super::unix_seconds(expires_at),
        "jti": format!("{seq:016x}"),
    });
    // One recipient is a string and several are an array, as `aud` is defined (RFC 7519
    // §4.1.3).
    if let Some(members) = claims.as_object_mut() {
        match grant.recipients.as_slice() {
            [one] => {
                members.insert("aud".to_string(), ::serde_json::json!(one));
            }
            many if !many.is_empty() => {
                members.insert("aud".to_string(), ::serde_json::json!(many));
            }
            _empty => {}
        }
        if let Some(client_id) = issuer.client_id {
            members.insert("client_id".to_string(), ::serde_json::json!(client_id));
        }
    }
    let header = ::serde_json::json!({ "alg": "none", "typ": "at+jwt" });
    // The segment coding is the tree's ONE base64url encoder, the same one the workload
    // access token mint beside this encodes with.
    format!(
        "{}.{}.",
        ::service_common::jwt::encode_base64url(header.to_string().as_bytes()),
        ::service_common::jwt::encode_base64url(claims.to_string().as_bytes())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::service_common::jwt;

    /// The instant every case is decided at.
    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    /// A grant of `scopes` for `user` over one provider, naming one recipient.
    fn grant(user: Option<&str>, scopes: &[&str]) -> ResourceOauth2Grant {
        grant_for(user, scopes, &["https://api.partner.example"])
    }

    /// A grant of `scopes` for `user` naming `recipients`.
    fn grant_for(
        user: Option<&str>,
        scopes: &[&str],
        recipients: &[&str],
    ) -> ResourceOauth2Grant {
        let scopes: Vec<String> = scopes.iter().map(|scope| (*scope).to_string()).collect();
        let recipients: Vec<String> = recipients
            .iter()
            .map(|recipient| (*recipient).to_string())
            .collect();
        ResourceOauth2Grant::new(
            "demo.agent",
            user,
            "partner-api",
            OAUTH2_FLOW_USER_FEDERATION,
            &scopes,
            &recipients,
        )
    }

    /// The claim set of a minted token, read back the way this tree reads a compact JWS.
    fn claims(token: &str) -> ::serde_json::Value {
        let segment = token.split('.').nth(1).expect("a claims segment");
        let bytes = jwt::decode_base64url(segment).expect("base64url claims");
        ::serde_json::from_slice(&bytes).expect("a JSON claim set")
    }

    /// RULE: a grant is what decides which token a call is entitled to, so the scopes are a
    /// set and every other member of the grant distinguishes one grant from another.
    #[test]
    fn a_grant_is_its_scopes_as_a_set_beside_what_else_identifies_it() {
        let one_order = grant(Some("user-1"), &["read", "write"]);
        let other_order = grant(Some("user-1"), &["write", "read"]);
        assert_eq!(
            one_order, other_order,
            "case \"the same scopes in either order\": expected one grant"
        );
        assert_eq!(
            one_order.scope_parameter(),
            "read write",
            "case \"the scope parameter\": expected the set space-delimited, got {:?}",
            one_order.scope_parameter()
        );
        assert_eq!(
            grant(None, &["read"]).subject(),
            "demo.agent",
            "case \"a grant for no user\": expected the workload identity as the subject"
        );

        for (case, other) in [
            ("a further scope", grant(Some("user-1"), &["read"])),
            ("another user", grant(Some("user-2"), &["read", "write"])),
            ("no user at all", grant(None, &["read", "write"])),
            (
                "another recipient",
                grant_for(
                    Some("user-1"),
                    &["read", "write"],
                    &["https://other.partner.example"],
                ),
            ),
            (
                "the same recipients in another order",
                grant_for(
                    Some("user-1"),
                    &["read", "write"],
                    &[
                        "https://api.partner.example",
                        "https://other.partner.example",
                    ],
                ),
            ),
        ] {
            assert_ne!(
                one_order, other,
                "case {case:?}: expected a grant of its own, got {other:?}"
            );
        }
    }

    /// RULE: the registry answers the token issued for a grant until the clock ends that
    /// issuance, and a read of it changes nothing a later caller sees.
    #[test]
    fn a_grants_token_is_answered_until_the_clock_ends_it() {
        let now = now();
        let mut registry = IssuedResourceOauth2Tokens::default();
        let held = grant(Some("user-1"), &["read"]);
        registry.record(
            held.clone(),
            IssuedResourceOauth2Token {
                token: "token-1".to_string(),
                issued_at: now,
                expires_at: now + RESOURCE_OAUTH2_TOKEN_TTL,
            },
            now,
        );

        for (case, at, expected) in [
            ("the instant it was issued", now, Some("token-1")),
            (
                "inside its window",
                now + RESOURCE_OAUTH2_TOKEN_TTL - Duration::from_secs(1),
                Some("token-1"),
            ),
            (
                "at the instant it expires",
                now + RESOURCE_OAUTH2_TOKEN_TTL,
                None,
            ),
            (
                "past its window",
                now + RESOURCE_OAUTH2_TOKEN_TTL + Duration::from_secs(1),
                None,
            ),
        ] {
            let read = registry.issued(&held, at).map(|token| token.token.clone());
            assert_eq!(
                read.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
        // Another grant is another token, so nothing of this issuance answers it.
        let read = registry.issued(&grant(Some("user-2"), &["read"]), now);
        assert!(
            read.is_none(),
            "case \"another grant\": expected no token, got {read:?}"
        );
        // Two reads of one grant answer alike: a read writes nothing.
        assert_eq!(
            registry.len(),
            1,
            "case \"after reading\": expected the one issuance still held"
        );
    }

    /// RULE: both bounds of the registry are materialised on the WRITE path — a later write
    /// drops what the clock has ended, and at the ceiling the issuance expiring soonest gives
    /// way.
    #[test]
    fn a_write_prunes_what_expired_and_holds_the_ceiling() {
        let now = now();
        let mut registry = IssuedResourceOauth2Tokens::default();
        let closed = grant(Some("user-0"), &["read"]);
        let closed_at = now - RESOURCE_OAUTH2_TOKEN_TTL - Duration::from_secs(1);
        registry.record(
            closed.clone(),
            IssuedResourceOauth2Token {
                token: "token-0".to_string(),
                issued_at: closed_at,
                expires_at: closed_at + RESOURCE_OAUTH2_TOKEN_TTL,
            },
            closed_at,
        );
        let live = grant(Some("user-1"), &["read"]);
        registry.record(
            live.clone(),
            IssuedResourceOauth2Token {
                token: "token-1".to_string(),
                issued_at: now,
                expires_at: now + RESOURCE_OAUTH2_TOKEN_TTL,
            },
            now,
        );
        assert!(
            registry.issued(&closed, now).is_none() && registry.issued(&live, now).is_some(),
            "case \"a later write\": expected the ended issuance pruned and the live one held"
        );
        assert_eq!(
            registry.len(),
            1,
            "case \"a later write\": expected only the live issuance to remain"
        );
    }

    /// RULE: a minted token is an unsecured compact JWS whose claims are the grant, the window
    /// and the issuer it was minted from — one recipient as a string, several as an array.
    #[test]
    fn a_minted_token_carries_the_grant_it_was_issued_under() {
        let now = now();
        let expires_at = now + RESOURCE_OAUTH2_TOKEN_TTL;
        let held = grant(Some("user-1"), &["read", "write"]);
        let several = vec![
            "https://api.partner.example".to_string(),
            "https://other.partner.example".to_string(),
        ];
        let for_several = grant_for(
            Some("user-1"),
            &["read", "write"],
            &[
                "https://api.partner.example",
                "https://other.partner.example",
            ],
        );

        let token = mint_resource_oauth2_token(
            &ResourceOauth2TokenIssuer {
                issuer: "https://auth.partner.example",
                client_id: Some("client-1"),
            },
            &held,
            now,
            expires_at,
            7,
        );
        assert_eq!(
            token.split('.').count(),
            3,
            "case \"the form\": expected three compact-JWS segments, got {token:?}"
        );
        assert!(
            token.ends_with('.'),
            "case \"the form\": expected an empty signature segment, got {token:?}"
        );
        let read = claims(&token);
        assert_eq!(
            read["iss"], "https://auth.partner.example",
            "case \"the issuer\": expected the provider's authorization server, got {read}"
        );
        assert_eq!(
            read["sub"], "user-1",
            "case \"the subject\": expected the user the grant acts for, got {read}"
        );
        assert_eq!(
            read["scope"], "read write",
            "case \"the scopes\": expected the grant's own scope value, got {read}"
        );
        assert_eq!(
            read["aud"], "https://api.partner.example",
            "case \"one recipient\": expected a single string, got {read}"
        );
        assert_eq!(
            read["client_id"], "client-1",
            "case \"the client\": expected the provider's client id, got {read}"
        );
        assert_eq!(
            read["exp"].as_i64(),
            Some(super::super::unix_seconds(expires_at)),
            "case \"the window\": expected the recorded expiry, got {read}"
        );

        let token = mint_resource_oauth2_token(
            &ResourceOauth2TokenIssuer {
                issuer: "https://auth.partner.example",
                client_id: None,
            },
            &for_several,
            now,
            expires_at,
            8,
        );
        let read = claims(&token);
        assert_eq!(
            read["aud"],
            ::serde_json::json!(several),
            "case \"several recipients\": expected an array, got {read}"
        );
        assert!(
            read.get("client_id").is_none(),
            "case \"no client id\": expected no claim at all, got {read}"
        );
        // Two mints of one grant inside a second are two tokens, because the sequence is part
        // of each.
        assert_ne!(
            mint_resource_oauth2_token(
                &ResourceOauth2TokenIssuer {
                    issuer: "https://auth.partner.example",
                    client_id: None,
                },
                &for_several,
                now,
                expires_at,
                9,
            ),
            token,
            "case \"two mints\": expected two distinct tokens"
        );
    }

    /// RULE: the issuer of a provider's authorization server is the one its metadata states,
    /// and otherwise the issuer its metadata document's own location is published under.
    #[test]
    fn the_authorization_servers_issuer_is_read_off_the_providers_discovery() {
        let stated = Oauth2Discovery::authorizationServerMetadata(
            control_plane::ops::types::Oauth2AuthorizationServerMetadata {
                issuer: "https://auth.partner.example".to_string(),
                authorization_endpoint: "https://auth.partner.example/authorize".to_string(),
                token_endpoint: "https://auth.partner.example/token".to_string(),
                response_types: None,
                token_endpoint_auth_methods: None,
            },
        );
        assert_eq!(
            issuer_of_discovery(&stated).as_deref(),
            Some("https://auth.partner.example"),
            "case \"metadata stating its issuer\": expected that issuer"
        );

        for (case, url, expected) in [
            (
                "the OpenID document of an issuer",
                "https://accounts.google.com/.well-known/openid-configuration",
                Some("https://accounts.google.com"),
            ),
            (
                "the authorization-server document of an issuer",
                "https://auth.partner.example/.well-known/oauth-authorization-server",
                Some("https://auth.partner.example"),
            ),
            (
                "a document under a path of its own",
                "https://login.microsoftonline.com/common/v2.0/.well-known/openid-configuration",
                Some("https://login.microsoftonline.com/common/v2.0"),
            ),
            (
                "a location naming no issuer",
                "/.well-known/openid-configuration",
                None,
            ),
            ("a value that is no such location", "https://example", None),
        ] {
            let read = issuer_of_discovery(&Oauth2Discovery::discoveryUrl(url.to_string()));
            assert_eq!(
                read.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: the provider a call addresses is the one the owning plane holds under that name,
    /// in this account's default token vault.
    #[test]
    fn the_addressed_resource_is_the_providers_own_arn() {
        for (case, region, name) in [
            ("a us region", "us-east-1", "partner-api"),
            ("another region", "eu-west-1", "partner_api-2"),
        ] {
            let addressed = oauth2_credential_provider_resource(region, name);
            assert_eq!(
                addressed,
                control_plane::state::oauth2_credential_provider_arn(
                    region,
                    control_plane::state::DEFAULT_TOKEN_VAULT_ID,
                    name
                ),
                "case {case:?}: expected the ARN the owning plane mints, got {addressed:?}"
            );
            assert!(
                addressed.contains(&format!(":{region}:")) && addressed.ends_with(name),
                "case {case:?}: expected the region and the name the request carried, got \
                 {addressed:?}"
            );
        }
    }
}
