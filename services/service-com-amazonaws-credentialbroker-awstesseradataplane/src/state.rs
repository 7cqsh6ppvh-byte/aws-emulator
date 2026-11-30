// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-credentialbroker-awstesseradataplane service.
//!
//! The broker's data plane models no operation that CREATES a credential provider — a
//! provider is made on the control plane — so the provider registry lives here and
//! arrives through
//! [`ComAmazonawsCredentialbrokerAwstesseradataplaneState::put_provider`]: whatever stands
//! an emulator up, or a test, seeds it through [`service_state`], and no handler ever
//! invents a provider. A freshly built store already holds one OAuth provider and one API
//! key provider of the account this emulator serves, so a booted emulator has something to
//! resolve, and every other ARN is unknown until it is seeded, which is the modelled
//! `ResourceNotFoundException`.
//!
//! Three things are held, and every handler of this crate reads and writes only these:
//!
//! * the provider registry ([`CredentialProvider`]) — what a `credentialProviderArn`
//!   resolves to, which grants it allows, which session-binding URLs it allows, and the API
//!   key it holds;
//! * the consent sessions ([`OAuthSession`]) — written by `StartOAuthSession`, transitioned
//!   by `CompleteOAuthSessionBinding`, read by `GetOAuthToken`, and keyed by exactly the
//!   `sessionUri` the start call handed back;
//! * the token cache ([`CachedToken`]) — which backs the documented caching rule ("A call
//!   made while a cached token is still valid returns that token instead of requesting a new
//!   one; set `forceAuthentication` to bypass the cache") and the documented
//!   `StartOAuthSession` shortcut ("When a valid token is already available, this returns it
//!   directly and no consent is needed").
//!
//! The wording of every refusal the three share lives here too, so two handlers cannot word
//! one failure differently.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The Region the bootstrap providers are seeded in, and the one an ARN this module composes
/// carries when no request named another. `us-east-1` is the Region an emulator defaults to.
pub const DEFAULT_REGION: &str = "us-east-1";

/// The `arnNamespace` of this service, which is the service segment of every ARN it reads or
/// composes (`smithy_query(query="service_info")`).
pub const ARN_SERVICE: &str = "credentialbroker";

/// The `iamResource` name of the `CredentialProvider` resource, which is what a failure about
/// one reports in `resourceType`.
pub const PROVIDER_RESOURCE_TYPE: &str = "credentialprovider";

/// The longest a token stays in the cache: `GetOAuthToken` documents that the broker "caches
/// the access token it obtains until that token expires, or for up to one hour when the
/// token's own lifetime is longer than an hour".
pub const MAX_CACHED_TOKEN_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// How long a token lasts for a provider seeded without a lifetime of its own. The lifetime
/// is the authorization server's, which this emulator does not call, so the window is CHOSEN:
/// one hour, the cap above, so a seeded provider's token lives exactly as long as the broker
/// is documented to hold one.
pub const DEFAULT_TOKEN_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// How long a consent session waits to be bound before it is no longer bindable, which is the
/// "has expired" case of the `SESSION_STATE_CONFLICT` the model documents.
///
/// CHOSEN, not documented: the API publishes no lifetime for a consent session. Ten minutes
/// is long enough for a person to answer a consent prompt and short enough that an abandoned
/// session does not stay bindable for the life of the process.
pub const CONSENT_SESSION_LIFETIME: Duration = Duration::from_secs(10 * 60);

/// The most consent sessions this store holds at once, and the most cached tokens.
///
/// The emulator's OWN bounds: a caller can start a session or ask for a token as often as it
/// likes, and neither record is removed by anything a caller does, so without a cap one
/// store would grow in the number of requests served. The oldest records give way first (see
/// [`ComAmazonawsCredentialbrokerAwstesseradataplaneState::insert_session`]).
pub const MAX_SESSIONS: usize = 256;
/// The most cached tokens this store holds at once; see [`MAX_SESSIONS`].
pub const MAX_CACHED_TOKENS: usize = 256;

/// The `SessionUri` prefix the model's pattern fixes:
/// `^urn:ietf:params:oauth:request_uri:[a-zA-Z0-9-._~]+$` — the OAuth pushed-authorization
/// request URI of RFC 9126.
pub const SESSION_URI_PREFIX: &str = "urn:ietf:params:oauth:request_uri:";

/// The ARN of the credential provider `provider_id` of the pool `pool_id` in `region`, in the
/// one spelling `CredentialProviderArn` admits:
/// `credentialproviderpool/{credentialProviderPoolId}/credentialprovider/{credentialProviderId}`
/// (the `CredentialProvider` resource's own ARN template).
pub fn credential_provider_arn(region: &str, pool_id: &str, provider_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("credentialproviderpool/{pool_id}/credentialprovider/{provider_id}"),
    )
}

/// The `sessionUri` of the consent session whose handle is `handle`.
pub fn session_uri(handle: &str) -> String {
    format!("{SESSION_URI_PREFIX}{handle}")
}

/// What a credential provider holds, which decides which operations resolve it: an OAuth
/// provider vends tokens, an API key provider holds a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    /// Vends OAuth access tokens for the grants it allows.
    OAuth2,
    /// Holds the API key `GetApiKey` retrieves ("the API key held by an API key credential
    /// provider").
    ApiKey,
}

/// One credential provider of the registry: what an operation's `credentialProviderArn`
/// resolves to.
#[derive(Clone)]
pub struct CredentialProvider {
    /// The ARN this provider is registered under, and the one a request names it by.
    pub arn: String,
    pub kind: ProviderKind,
    /// The grants this provider allows, from `GrantType`'s own value list. `GetOAuthToken`
    /// documents that "the grant type you name must be one the provider allows" and that
    /// "requesting a grant the provider does not allow is rejected".
    pub allowed_grant_types: BTreeSet<String>,
    /// The API key this provider holds, for a provider of kind [`ProviderKind::ApiKey`].
    pub api_key: Option<String>,
    /// How long a token this provider vends lasts.
    pub token_lifetime: Duration,
    /// The session-binding URLs allowed on this provider: `sessionBindingUrl` "must match one
    /// of the session-binding URLs allowed on the provider". A provider seeded with none
    /// constrains nothing, so a seeded registry does not have to enumerate every callback a
    /// test uses.
    pub allowed_session_binding_urls: Vec<String>,
}

/// Redacts the API key rather than deriving `Debug`: `ApiKey` is `@sensitive`, so a record of
/// this state cannot carry one into a log.
impl std::fmt::Debug for CredentialProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialProvider")
            .field("arn", &self.arn)
            .field("kind", &self.kind)
            .field("allowed_grant_types", &self.allowed_grant_types)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("token_lifetime", &self.token_lifetime)
            .field(
                "allowed_session_binding_urls",
                &self.allowed_session_binding_urls,
            )
            .finish()
    }
}

impl CredentialProvider {
    /// An OAuth provider at `arn` allowing `grant_types`, each a `GrantType` value.
    pub fn oauth2<I, S>(arn: impl Into<String>, grant_types: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            arn: arn.into(),
            kind: ProviderKind::OAuth2,
            allowed_grant_types: grant_types.into_iter().map(Into::into).collect(),
            api_key: None,
            token_lifetime: DEFAULT_TOKEN_LIFETIME,
            allowed_session_binding_urls: Vec::new(),
        }
    }

    /// An API key provider at `arn` holding `api_key`. It allows no OAuth grant: a key is not
    /// a token, and `GetOAuthToken` on it is the refusal its own grant list states.
    pub fn api_key(arn: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            arn: arn.into(),
            kind: ProviderKind::ApiKey,
            allowed_grant_types: BTreeSet::new(),
            api_key: Some(api_key.into()),
            token_lifetime: DEFAULT_TOKEN_LIFETIME,
            allowed_session_binding_urls: Vec::new(),
        }
    }

    /// The same provider, with tokens lasting `token_lifetime`.
    #[must_use]
    pub fn with_token_lifetime(mut self, token_lifetime: Duration) -> Self {
        self.token_lifetime = token_lifetime;
        self
    }

    /// The same provider, allowing only the session-binding URLs named.
    #[must_use]
    pub fn with_session_binding_urls<I, S>(mut self, urls: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_session_binding_urls = urls.into_iter().map(Into::into).collect();
        self
    }

    /// Whether this provider allows `grant_type`.
    pub fn allows_grant(&self, grant_type: &str) -> bool {
        self.allowed_grant_types.contains(grant_type)
    }

    /// Whether `url` is a session-binding URL this provider allows. A provider with none
    /// configured constrains nothing; one with a list admits exactly that list.
    pub fn allows_session_binding_url(&self, url: &str) -> bool {
        self.allowed_session_binding_urls.is_empty()
            || self
                .allowed_session_binding_urls
                .iter()
                .any(|allowed| allowed == url)
    }

    /// How long a token this provider vends stays in the cache: its own lifetime, never
    /// longer than the hour the API documents the broker holds one for.
    pub fn cached_token_lifetime(&self) -> Duration {
        self.token_lifetime.min(MAX_CACHED_TOKEN_LIFETIME)
    }
}

/// The status of a consent session, as `SessionStatus` names it on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// Consent is required and the session is waiting to be bound.
    InProgress,
    /// The session was bound and the broker holds the token it obtained.
    Completed,
    /// The session can no longer be bound — it waited past
    /// [`CONSENT_SESSION_LIFETIME`] without being bound.
    Failed,
}

impl SessionState {
    /// The `SessionStatus` value this state is reported as.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "IN_PROGRESS",
            Self::Completed => "COMPLETED",
            Self::Failed => "FAILED",
        }
    }

    /// Whether a session in this state is still waiting to be bound, which is the one state
    /// `CompleteOAuthSessionBinding` accepts.
    pub fn is_bindable(self) -> bool {
        matches!(self, Self::InProgress)
    }
}

/// One consent session, as stored: what `StartOAuthSession` minted, the status it is in now,
/// and the token the binding obtained for it.
#[derive(Clone)]
pub struct OAuthSession {
    /// The `sessionUri` this session is keyed by — the one the start call handed back and the
    /// one the binding call must present.
    pub session_uri: String,
    pub credential_provider_arn: String,
    pub session_binding_url: String,
    /// The address the end user's browser is sent to, composed once by the start call so
    /// every later read reports the same bytes.
    pub authorization_url: String,
    pub scopes: Vec<String>,
    pub resources: Vec<String>,
    pub audiences: Vec<String>,
    pub custom_parameters: BTreeMap<String, String>,
    pub custom_state: Option<String>,
    pub state: SessionState,
    /// The token the binding obtained, held "for later retrieval".
    pub access_token: Option<String>,
    /// Expiry of [`Self::access_token`] when there is one.
    pub expires_at: Option<SystemTime>,
    pub created_at: SystemTime,
    /// The instant an unbound session stops being bindable.
    pub bindable_until: SystemTime,
}

/// Redacts the token rather than deriving `Debug`: `AccessToken` is `@sensitive`.
impl std::fmt::Debug for OAuthSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthSession")
            .field("session_uri", &self.session_uri)
            .field("credential_provider_arn", &self.credential_provider_arn)
            .field("session_binding_url", &self.session_binding_url)
            .field("authorization_url", &self.authorization_url)
            .field("scopes", &self.scopes)
            .field("resources", &self.resources)
            .field("audiences", &self.audiences)
            .field("custom_parameters", &self.custom_parameters)
            .field("custom_state", &self.custom_state)
            .field("state", &self.state)
            .field(
                "access_token",
                &self.access_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at", &self.expires_at)
            .field("created_at", &self.created_at)
            .field("bindable_until", &self.bindable_until)
            .finish()
    }
}

impl OAuthSession {
    /// A session waiting for consent, started at `created_at`, bindable until
    /// [`CONSENT_SESSION_LIFETIME`] later.
    pub fn starting(
        session_uri: impl Into<String>,
        credential_provider_arn: impl Into<String>,
        session_binding_url: impl Into<String>,
        authorization_url: impl Into<String>,
        created_at: SystemTime,
    ) -> Self {
        Self {
            session_uri: session_uri.into(),
            credential_provider_arn: credential_provider_arn.into(),
            session_binding_url: session_binding_url.into(),
            authorization_url: authorization_url.into(),
            scopes: Vec::new(),
            resources: Vec::new(),
            audiences: Vec::new(),
            custom_parameters: BTreeMap::new(),
            custom_state: None,
            state: SessionState::InProgress,
            access_token: None,
            expires_at: None,
            created_at,
            bindable_until: instant_after(created_at, CONSENT_SESSION_LIFETIME),
        }
    }

    /// The same session, carrying what the start request asked the authorization server for.
    #[must_use]
    pub fn requesting(
        mut self,
        scopes: Vec<String>,
        resources: Vec<String>,
        audiences: Vec<String>,
        custom_parameters: BTreeMap<String, String>,
        custom_state: Option<String>,
    ) -> Self {
        self.scopes = scopes;
        self.resources = resources;
        self.audiences = audiences;
        self.custom_parameters = custom_parameters;
        self.custom_state = custom_state;
        self
    }

    /// The token this session holds while it is still inside its own expiry at `now`.
    pub fn valid_token_at(&self, now: SystemTime) -> Option<(&str, SystemTime)> {
        let token = self.access_token.as_deref()?;
        let expires_at = self.expires_at?;
        (expires_at > now).then_some((token, expires_at))
    }
}

/// What a cached token is held under: the provider whose authorization server issued it, the
/// grant it was obtained with, and what it was obtained for.
///
/// The scopes, audiences and resource indicators are all part of the key because a token
/// issued for one of them does not stand in for another: a cached token is returned "instead
/// of requesting a new one" only for the same request. A token an end user's consent granted
/// is held on that session rather than looked up here, so no two consents of one provider can
/// resolve to one token.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TokenCacheKey {
    pub credential_provider_arn: String,
    pub grant_type: String,
    /// The requested scopes, sorted and deduplicated, so the order a request happens to list
    /// them in does not make a second cache entry.
    pub scopes: Vec<String>,
    /// The requested audiences, in the same canonical order as the scopes.
    pub audiences: Vec<String>,
    /// The requested resource indicators, in the same canonical order as the scopes.
    pub resources: Vec<String>,
}

impl TokenCacheKey {
    /// The key a request for `grant_type` on `credential_provider_arn` scoped to `scopes`,
    /// `audiences` and `resources` reads and writes.
    pub fn new(
        credential_provider_arn: &str,
        grant_type: &str,
        scopes: &[String],
        audiences: &[String],
        resources: &[String],
    ) -> Self {
        Self {
            credential_provider_arn: credential_provider_arn.to_string(),
            grant_type: grant_type.to_string(),
            scopes: canonical(scopes),
            audiences: canonical(audiences),
            resources: canonical(resources),
        }
    }
}

/// `values` sorted and deduplicated: the one canonical reading of a requested value list, so
/// the order a request happens to list them in cannot make a second cache entry.
fn canonical(values: &[String]) -> Vec<String> {
    let mut canonical: Vec<String> = values.to_vec();
    canonical.sort();
    canonical.dedup();
    canonical
}

/// A token the broker obtained and holds until it expires.
#[derive(Clone)]
pub struct CachedToken {
    pub access_token: String,
    pub expires_at: SystemTime,
}

/// Redacts the token rather than deriving `Debug`: `AccessToken` is `@sensitive`.
impl std::fmt::Debug for CachedToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedToken")
            .field("access_token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl CachedToken {
    /// Whether this entry is still inside the window it was cached for at `now`.
    pub fn is_valid_at(&self, now: SystemTime) -> bool {
        self.expires_at > now
    }
}

/// Per-service state for com-amazonaws-credentialbroker-awstesseradataplane. A handler reaches it through [`service_state`].
#[derive(Debug)]
pub struct ComAmazonawsCredentialbrokerAwstesseradataplaneState {
    /// The provider registry, by `credentialProviderArn`.
    providers: BTreeMap<String, CredentialProvider>,
    /// The consent sessions, by the `sessionUri` each was minted under.
    sessions: BTreeMap<String, OAuthSession>,
    /// The tokens the broker holds, by what they were obtained for.
    token_cache: BTreeMap<TokenCacheKey, CachedToken>,
    /// Mints the handle of every session and the identifier of every token, so two of either
    /// are never the same value.
    next_id: u64,
}

/// A store already holding the two providers of the account this emulator serves, so a booted
/// emulator can resolve a provider before anything seeds it: one OAuth provider allowing the
/// workload grant and the consent grant, and one API key provider. Both ARNs are composed
/// from the account and Region this emulator presents, never written out, and the API key is
/// derived from the provider's own ARN so it is a value this store holds rather than a
/// literal in a handler.
impl Default for ComAmazonawsCredentialbrokerAwstesseradataplaneState {
    fn default() -> Self {
        let mut state = Self {
            providers: BTreeMap::new(),
            sessions: BTreeMap::new(),
            token_cache: BTreeMap::new(),
            next_id: 0,
        };
        let oauth_arn = credential_provider_arn(DEFAULT_REGION, "default", "oauth");
        state.put_provider(CredentialProvider::oauth2(
            &oauth_arn,
            ["AUTHORIZATION_CODE", "CLIENT_CREDENTIALS"],
        ));
        let api_key_arn = credential_provider_arn(DEFAULT_REGION, "default", "apikey");
        let api_key = derived_api_key(&api_key_arn);
        state.put_provider(CredentialProvider::api_key(&api_key_arn, api_key));
        state
    }
}

impl ComAmazonawsCredentialbrokerAwstesseradataplaneState {
    /// Seed (or replace) one credential provider. The data plane models no provider-creating
    /// operation, so this is how a provider gets into the emulator; every handler only reads
    /// what this stored.
    pub fn put_provider(&mut self, provider: CredentialProvider) {
        self.providers.insert(provider.arn.clone(), provider);
    }

    /// Forget the provider `arn`, as deleting it on the control plane would. Answers whether
    /// one was held.
    pub fn remove_provider(&mut self, arn: &str) -> bool {
        self.providers.remove(arn).is_some()
    }

    /// The provider `arn` names. `None` is the modelled `ResourceNotFoundException`: no such
    /// provider was ever registered here.
    pub fn provider(&self, arn: &str) -> Option<&CredentialProvider> {
        self.providers.get(arn)
    }

    /// Every provider registered, ascending by ARN.
    pub fn providers(&self) -> impl Iterator<Item = &CredentialProvider> {
        self.providers.values()
    }

    /// The next value of this store's own sequence. Every handle and token identifier is
    /// drawn from it, so two sessions are never confusable and two tokens are never equal.
    pub fn next_sequence(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    /// Record a consent session, under its own `sessionUri`.
    ///
    /// The store is bounded ([`MAX_SESSIONS`]): at the cap the sessions that can no longer be
    /// bound give way first, oldest first, and only then the oldest session overall, so a
    /// long-running emulator holds the sessions a caller can still act on.
    pub fn insert_session(&mut self, session: OAuthSession) {
        while self.sessions.len() >= MAX_SESSIONS {
            let Some(evicted) = self.evictable_session() else {
                break;
            };
            self.sessions.remove(&evicted);
        }
        self.sessions.insert(session.session_uri.clone(), session);
    }

    /// The `sessionUri` of the session to drop when the store is full: the oldest one that is
    /// no longer bindable, or else the oldest one held.
    fn evictable_session(&self) -> Option<String> {
        let oldest = |held: &dyn Fn(&OAuthSession) -> bool| {
            self.sessions
                .values()
                .filter(|session| held(session))
                .min_by_key(|session| session.created_at)
                .map(|session| session.session_uri.clone())
        };
        oldest(&|session: &OAuthSession| !session.state.is_bindable())
            .or_else(|| oldest(&|_: &OAuthSession| true))
    }

    /// The session `session_uri` names.
    pub fn session(&self, session_uri: &str) -> Option<&OAuthSession> {
        self.sessions.get(session_uri)
    }

    /// The session `session_uri` names, to transition.
    pub fn session_mut(&mut self, session_uri: &str) -> Option<&mut OAuthSession> {
        self.sessions.get_mut(session_uri)
    }

    /// How many sessions this store holds — what a test reads to show a call recorded nothing.
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// The cached token for `key`, while it is still valid at `now`.
    pub fn cached_token(&self, key: &TokenCacheKey, now: SystemTime) -> Option<&CachedToken> {
        self.token_cache
            .get(key)
            .filter(|cached| cached.is_valid_at(now))
    }

    /// Hold `token` for `key`, replacing whatever was held for it.
    ///
    /// Bounded ([`MAX_CACHED_TOKENS`]): at the cap the entry that expires soonest gives way,
    /// so the cache holds the tokens with the most life left in them.
    pub fn cache_token(&mut self, key: TokenCacheKey, token: CachedToken) {
        while self.token_cache.len() >= MAX_CACHED_TOKENS && !self.token_cache.contains_key(&key) {
            let Some(evicted) = self
                .token_cache
                .iter()
                .min_by_key(|(_, cached)| cached.expires_at)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.token_cache.remove(&evicted);
        }
        self.token_cache.insert(key, token);
    }

    /// How many tokens the broker holds — what a test reads to show a read cached nothing.
    pub fn cached_token_count(&self) -> usize {
        self.token_cache.len()
    }

    /// Materialise everything the CLOCK has made due at `now`: a session that waited past its
    /// own `bindable_until` without being bound can no longer be bound, which is the modelled
    /// `FAILED` status, and a cached token past its own expiry is no longer held.
    ///
    /// Owed at those instants whether or not anybody calls, so every handler runs it before
    /// it serves and nothing it reports depends on having run it.
    pub fn settle(&mut self, now: SystemTime) {
        for session in self.sessions.values_mut() {
            if session.state.is_bindable() && session.bindable_until <= now {
                session.state = SessionState::Failed;
            }
        }
        self.token_cache.retain(|_, cached| cached.is_valid_at(now));
    }
}

/// The API key a seeded API key provider holds, derived from its own ARN so the registry
/// holds a value of its own rather than a literal written into a handler.
///
/// `stable_hex_id` is the workspace's one deterministic mixing function, so the key is the
/// same in every build and in every read; truncated like that it is an OPAQUE value, not an
/// unguessable one, and nothing authenticates on it.
pub fn derived_api_key(provider_arn: &str) -> String {
    format!(
        "ak-{}",
        ::service_common::stable_hex_id(&[provider_arn, "api-key"])
    )
}

/// How many hexadecimal characters a minted session handle carries: 32 bytes of entropy.
///
/// The `sessionUri` is the handle to a pending consent session, and the OAuth profile the
/// model's own pattern names it after requires such a handle to be unguessable — RFC 9126 §2.2
/// bounds an attacker's chance of guessing a `request_uri` at 2^-128 or better — so the handle
/// is drawn from the operating system's entropy rather than derived from anything a caller
/// knows or from how many sessions have been started.
pub const SESSION_HANDLE_LENGTH: usize = 64;

/// The handle of the consent session a start call mints: [`SESSION_HANDLE_LENGTH`]
/// hexadecimal characters drawn from the operating system's own entropy, so it cannot be
/// guessed or derived from the provider, the binding URL or how many sessions have been
/// started.
///
/// Every character is one `SessionUri`'s pattern admits. `sequence` is the store's own
/// counter, and is used ONLY where the OS hands over no entropy at all: the handle still has
/// to be unique, and the counter mixed with the clock is what this process can still tell two
/// sessions apart by.
pub fn fresh_session_handle(sequence: u64) -> String {
    let mut bytes = [0_u8; SESSION_HANDLE_LENGTH / 2];
    if ::getrandom::fill(&mut bytes).is_err() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_nanos())
            .unwrap_or_default();
        return format!("{nanos:032x}{sequence:032x}");
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a token was obtained FOR: the parameters of the token request the broker made to the
/// provider's authorization server, which are the claims the token carries.
#[derive(Debug, Clone, Copy)]
pub struct TokenGrant<'a> {
    /// The `GrantType` the token was obtained with.
    pub grant_type: &'a str,
    /// Whom the token represents: the consent session for a token an end user granted, and the
    /// provider itself for a token that represents the workload.
    pub subject: &'a str,
    pub scopes: &'a [String],
    pub audiences: &'a [String],
    /// The resource indicators (RFC 8707) naming the APIs the token is for.
    pub resources: &'a [String],
}

/// Mint the access token the broker obtained for `grant` on `provider`, valid from `issued_at`
/// until `expires_at`, with `sequence` making it unique.
///
/// The token is an UNSECURED JWS in compact serialization (RFC 7515 §6, "Using the Algorithm
/// `none`"): `base64url(header) '.' base64url(claims) '.'`, with an empty signature segment.
/// A real broker returns the token its provider's authorization server issued, signed with
/// that server's key; this emulator calls no authorization server and holds no such key, so
/// it mints the form RFC 7515 defines for a JWS carrying no signature rather than filling the
/// third segment with bytes that would only look like one.
///
/// Every claim comes from the request and from stored state: the provider the token was
/// obtained from, the grant it was obtained with, the scopes and audiences it was obtained
/// for, the subject the grant represents, the window it was issued for, and a `jti` from the
/// store's own sequence so two tokens minted in one second are never the same token.
pub fn mint_access_token(
    provider: &CredentialProvider,
    grant: &TokenGrant<'_>,
    issued_at: SystemTime,
    expires_at: SystemTime,
    sequence: u64,
) -> String {
    let mut claims = ::serde_json::Map::new();
    claims.insert("iss".to_string(), provider.arn.clone().into());
    claims.insert("sub".to_string(), grant.subject.to_string().into());
    claims.insert(
        "aud".to_string(),
        if grant.audiences.is_empty() {
            provider.arn.clone().into()
        } else {
            ::serde_json::Value::from(grant.audiences.to_vec())
        },
    );
    claims.insert("grant_type".to_string(), grant.grant_type.to_string().into());
    if !grant.scopes.is_empty() {
        claims.insert("scope".to_string(), grant.scopes.join(" ").into());
    }
    if !grant.resources.is_empty() {
        // The resource indicators the token is for, under the claim name RFC 8707 §2 gives
        // them on the token request.
        claims.insert(
            "resource".to_string(),
            ::serde_json::Value::from(grant.resources.to_vec()),
        );
    }
    claims.insert("iat".to_string(), unix_seconds(issued_at).into());
    claims.insert("exp".to_string(), unix_seconds(expires_at).into());
    claims.insert("jti".to_string(), format!("{sequence:016x}").into());
    let header = ::serde_json::json!({ "alg": UNSECURED_TOKEN_ALGORITHM, "typ": "JWT" });
    // The segment coding is the workspace's one base64url encoder, so the form this service
    // mints cannot drift from the form every reader of a JOSE value accepts.
    format!(
        "{}.{}.",
        ::service_common::jwt::encode_base64url(header.to_string().as_bytes()),
        ::service_common::jwt::encode_base64url(
            ::serde_json::Value::Object(claims).to_string().as_bytes()
        )
    )
}

/// The `alg` of an unsecured JWS, which carries no signature (RFC 7515 §6).
const UNSECURED_TOKEN_ALGORITHM: &str = "none";

/// `at` as whole seconds since the epoch, which is how a token claim carries an instant
/// (RFC 7519 §2's NumericDate).
fn unix_seconds(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// Where an unrepresentable instant saturates: far enough out that nothing sees it as past,
/// and inside the range every platform's clock type can hold.
const CENTURY: Duration = Duration::from_secs(100 * 365 * 24 * 60 * 60);

/// `at` advanced by `duration` — the ONE way this service stamps an expiry or a deadline.
///
/// `SystemTime + Duration` PANICS on a sum the platform's clock type cannot represent, so
/// every one is computed here instead. An unrepresentable sum saturates at the furthest
/// instant the clock can hold, which is "not yet due" for every request anyway, and never
/// earlier than `at` itself.
pub fn instant_after(at: SystemTime, duration: Duration) -> SystemTime {
    at.checked_add(duration).unwrap_or_else(|| {
        UNIX_EPOCH
            .checked_add(CENTURY)
            .unwrap_or(UNIX_EPOCH)
            .max(at)
    })
}

/// How a provider no request can resolve is reported: the `ResourceNotFoundException` the
/// three operations that take a `credentialProviderArn` declare.
pub fn provider_not_found_message(credential_provider_arn: &str) -> String {
    format!("Credential provider {credential_provider_arn} does not exist.")
}

/// How a provider that exists but holds no API key is reported to `GetApiKey`, which
/// retrieves "the API key held by an API key credential provider": there is no such key to
/// find on a provider of another kind.
pub fn api_key_not_found_message(credential_provider_arn: &str) -> String {
    format!(
        "Credential provider {credential_provider_arn} is not an API key credential provider."
    )
}

/// How a consent session this store does not hold is reported.
pub fn session_not_found_message(session_uri: &str) -> String {
    format!("OAuth session {session_uri} does not exist.")
}

/// How a session that cannot be bound again is reported: the `SESSION_STATE_CONFLICT` the
/// model documents — "the user consent session is already bound, has expired, or is not
/// waiting to be bound, so it cannot be bound again. Start a new consent session."
pub fn session_state_conflict_message(session_uri: &str, state: SessionState) -> String {
    match state {
        SessionState::Completed => format!(
            "OAuth session {session_uri} is already bound. Start a new consent session."
        ),
        _ => format!("OAuth session {session_uri} has expired. Start a new consent session."),
    }
}

/// The `reason` of a conflict about a consent session.
pub const SESSION_STATE_CONFLICT: &str = "SESSION_STATE_CONFLICT";

/// The `ValidationException` `reason` for a grant the provider does not allow.
pub const GRANT_TYPE_NOT_ALLOWED: &str = "GRANT_TYPE_NOT_ALLOWED";
/// The `ValidationException` `reason` for a session-binding URL the provider does not allow.
pub const SESSION_BINDING_URL_NOT_ALLOWED: &str = "SESSION_BINDING_URL_NOT_ALLOWED";
/// The `ValidationException` `reason` for a member the request had to carry and did not.
pub const MISSING_REQUIRED_FIELD: &str = "MISSING_REQUIRED_FIELD";

/// How a grant the provider does not allow is refused: `GetOAuthToken` documents that "the
/// grant type you name must be one the provider allows" and that requesting another "is
/// rejected".
pub fn grant_type_not_allowed_message(credential_provider_arn: &str, grant_type: &str) -> String {
    format!(
        "The credential provider {credential_provider_arn} does not allow the grant type \
         {grant_type}."
    )
}

/// How a session-binding URL the provider does not allow is refused: `sessionBindingUrl`
/// "must match one of the session-binding URLs allowed on the provider".
pub fn session_binding_url_not_allowed_message(
    credential_provider_arn: &str,
    session_binding_url: &str,
) -> String {
    format!(
        "The session binding URL {session_binding_url} is not one of the session binding URLs \
         allowed on the credential provider {credential_provider_arn}."
    )
}

/// How an absent member another member's value makes required is refused, in the wording a
/// validation failure carries: the member, and what makes it required.
pub fn missing_member_message(member: &str, required_by: &str) -> String {
    format!("1 validation error detected: Value null at '{member}' failed to satisfy constraint: Member must not be null when {required_by}")
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsCredentialbrokerAwstesseradataplaneState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsCredentialbrokerAwstesseradataplaneState>)
}
