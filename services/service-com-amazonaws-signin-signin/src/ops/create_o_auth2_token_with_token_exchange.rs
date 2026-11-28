// SPDX-License-Identifier: CC0-1.0

//! @op CreateOAuth2TokenWithTokenExchange
//! Exchanges a token an issuer outside this service minted for an OAuth 2.0 access token
//! scoped to a resource.
//!
//! ## The two grants, and what each requires
//!
//! `TokenExchangeGrantType` admits exactly two, and which parameters a request needs is a
//! function of the one it names:
//!
//! * `urn:ietf:params:oauth:grant-type:token-exchange` (RFC 8693) presents a SUBJECT TOKEN:
//!   `subjectToken`, its `subjectTokenType` — "currently only supports
//!   urn:ietf:params:oauth:token-type:jwt" — and the `resource` the issued token is for,
//!   "Required" for this grant. Its answer carries `issuedTokenType`, "Returned when
//!   grant_type=urn:ietf:params:oauth:grant-type:token-exchange".
//! * `urn:ietf:params:oauth:grant-type:jwt-bearer` (RFC 7523) presents an `assertion`, and
//!   the request may restate what that assertion already claims: `clientId` "must match the
//!   assertion's client_id claim", `resource` is "Required when the assertion has no resource
//!   claim, otherwise must match it", and `scope` "must match the assertion's scope claim".
//!   Its answer reports the `resource` and the `scope` the grant resolved to, which is what
//!   the model says those two members are returned for.
//!
//! A parameter the grant requires and the request does not carry, and a `subjectTokenType`
//! outside the one type this exchange reads, are the modelled `ValidationException`. A
//! presented token that is not a readable, signed JWT inside its own validity window, or one
//! whose claims the request contradicts, is `InvalidGrantException` — "the provided grant is
//! invalid or expired". A `scope` that is not a list of IAM managed policy ARNs, or one the
//! assertion does not claim, is `InvalidScopeException`.
//!
//! ## What the exchange acts on, and what it reads a claim FOR
//!
//! A presented token is a CREDENTIAL, so this exchange mints nothing for one it cannot
//! vouch for. The only token it can vouch for is one THIS EMULATOR issued: the issuer of a
//! subject token or an assertion publishes its verification key at its own endpoint, outside
//! this emulator, and nothing here fetches one, so a signature from any other issuer cannot
//! be checked at all. The check is therefore the shared registry of the web identity tokens
//! this emulator issued ([`crate::state::issued_web_identity_tokens`], written by the service
//! that MINTED the token — Amazon Cognito Identity's `GetOpenIdToken`, an Amazon EKS
//! projected service-account token): a token with a live issuance there is one the emulator
//! stands behind, and every other value — including a well-formed JWS a caller signed itself
//! — is `InvalidGrantException`, the refusal AWS answers for a grant it cannot verify.
//!
//! The token's own CLAIMS are then read to judge what the request restates of them, never to
//! widen what the exchange grants: the token this call mints carries the permissions of this
//! emulator's ambient identity, not anything the presented token asserted. The reading itself
//! is the one every service of this tree uses ([`::service_common::jwt`]), so this operation
//! holds no second copy of what a JSON Web Token is.
//!
//! ## What a call mints
//!
//! One token per call, with a record in
//! [`crate::state::ComAmazonawsSigninSigninState::oauth_tokens`] holding the claims
//! `IntrospectOAuth2TokenWithIAM` reports for it, bound to the sign-in session the exchange
//! OPENS ([`crate::state::sessions`]). Its lifetime is "the minimum of the provided token's
//! validity and 1 hour" ([`crate::state::EXCHANGED_TOKEN_EXPIRES_IN`]), read off the
//! issuance the emulator holds for the presented token.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back.
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `CreateOAuth2TokenWithTokenExchange`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-signin-signin/smithy-model/com-amazonaws-signin-signin.json")
//! ```
//!
//! Exchanges a supported token for an OAuth 2.0 access token scoped to a resource, which
//! you can use to access AWS services from applications.
//!
//! ## Input
//!
//! * `assertion` (Assertion, len 4..20000) — The JWT authorization grant, as defined in RFC
//!   7523. Required when "grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer".
//! * `clientId` (JwtBearerClientId, len 1..212) — The OAuth 2.0 client identifier. If
//!   provided with "grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer", must match the
//!   assertion's "client_id" claim.
//! * `grantType` (TokenExchangeGrantType, pattern
//!   ^urn:ietf:params:oauth:grant-type:(token-exchange|jwt-bearer)$) **required** — The OAuth
//!   2.0 grant type. Currently supports "urn:ietf:params:oauth:grant-type:token-exchange" and
//!   "urn:ietf:params:oauth:grant-type:jwt-bearer".
//! * `resource` (Resource, len 1..2048) — The OAuth resource for which the access token is
//!   requested: - "grant_type=urn:ietf:params:oauth:grant-type:token-exchange": Required.
//!   Must be a service principal. Example: "glue.amazonaws.com". -
//!   "grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer": Required when the assertion
//!   has no "resource" claim, otherwise must match it. Must be a URI. Example:
//!   "https://aws-mcp.us-east-1.api.aws/mcp".
//! * `scope` (Scope, len 1..4096) — The IAM managed policy Amazon Resource Names (ARNs) to
//!   apply as session policies that further scope down the permissions of the issued access
//!   token, provided as a space-delimited list. Example:
//!   "arn:aws:iam::444455556666:policy/MyPolicy". If provided with
//!   "grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer", must match the assertion's
//!   "scope" claim.
//! * `subjectToken` (SubjectToken, len 4..20000) — The subject token that represents the
//!   identity of the party on whose behalf the request is made. Required when
//!   "grant_type=urn:ietf:params:oauth:grant-type:token-exchange".
//! * `subjectTokenType` (SubjectTokenType, pattern ^urn:ietf:params:oauth:token-type:.+$) —
//!   The token type of the subject token. Currently only supports
//!   "urn:ietf:params:oauth:token-type:jwt". Required when
//!   "grant_type=urn:ietf:params:oauth:grant-type:token-exchange".
//!
//! ## Output
//!
//! * `accessToken` (OAuthAccessToken, len 1..4096) **required** — The access token containing
//!   principal identity, resource scope, and session metadata.
//! * `expiresIn` (TokenExpiresIn, range 1..3600) **required** — The token lifetime in
//!   seconds. Value is the minimum of the provided token's validity and 1 hour (3600
//!   seconds).
//! * `issuedTokenType` (IssuedOAuthAccessTokenType, pattern
//!   ^urn:ietf:params:oauth:token-type:access_token$) — The token type of the issued token.
//!   Returned when "grant_type=urn:ietf:params:oauth:grant-type:token-exchange". Value is
//!   "urn:ietf:params:oauth:token-type:access_token" as defined in RFC 8693 §2.2.1.
//! * `resource` (Resource, len 1..2048) — The resource the access token is scoped to.
//!   Returned when "grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer".
//! * `scope` (Scope, len 1..4096) — The IAM managed policy ARNs applied as session policies,
//!   as a space-delimited list. Returned when
//!   "grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer" and the assertion has a scope.
//! * `tokenType` (BearerTokenType, pattern ^Bearer$) **required** — The token type. Currently
//!   only supports "Bearer" as defined in RFC 6749.
//!
//! ## Errors
//!
//! * `InternalServerException` (HTTP 500) — The request failed because of an internal server
//!   error.
//! * `InvalidGrantException` (HTTP 400) — The request failed because the provided grant is
//!   invalid or expired.
//! * `InvalidScopeException` (HTTP 400) — The request failed because the requested scope is
//!   invalid or exceeds the scope that can be granted.
//! * `ServiceUnavailableException` (HTTP 503) — The request failed because a dependency is
//!   temporarily unavailable. You can retry the request.
//! * `TooManyRequestsError` (HTTP 429) — The request failed because you exceeded the request
//!   rate limit for this operation.
//! * `ValidationException` (HTTP 400) — The request failed because it contains a malformed,
//!   missing, or invalid parameter.

#[allow(unused_imports)]
use super::types::*;

use std::time::SystemTime;

use ::service_common::jwt;

/// The RFC 8693 token-exchange grant, one of the two `TokenExchangeGrantType` admits:
/// "Currently supports "urn:ietf:params:oauth:grant-type:token-exchange" and
/// "urn:ietf:params:oauth:grant-type:jwt-bearer"".
const TOKEN_EXCHANGE_GRANT: &str = "urn:ietf:params:oauth:grant-type:token-exchange";

/// The RFC 7523 JWT-bearer grant, the other one.
const JWT_BEARER_GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

/// The one `subjectTokenType` this exchange reads: `CreateOAuth2TokenWithTokenExchangeRequest$subjectTokenType`
/// is "The token type of the subject token. Currently only supports
/// "urn:ietf:params:oauth:token-type:jwt"".
const JWT_SUBJECT_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:jwt";

/// The `issuedTokenType` the token-exchange grant answers with:
/// `IssuedOAuthAccessTokenType` is modelled
/// `^urn:ietf:params:oauth:token-type:access_token$`, documented 'Value is
/// "urn:ietf:params:oauth:token-type:access_token" as defined in RFC 8693 §2.2.1'.
const ISSUED_ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";

/// The claim of an assertion that names the resource the grant is for, which `resource` is
/// "Required when the assertion has no "resource" claim, otherwise must match it".
const RESOURCE_CLAIM: &str = "resource";

/// What `InvalidGrantException` states: the model's own documentation of that error class,
/// "The request failed because the provided grant is invalid or expired." Wholly fixed text
/// — it quotes no part of the token the request presented, which is `@sensitive` on every
/// member that carries one.
const INVALID_GRANT_MESSAGE: &str =
    "The request failed because the provided grant is invalid or expired.";

/// What `InvalidScopeException` states: likewise the model's documentation of that class,
/// "The request failed because the requested scope is invalid or exceeds the scope that can
/// be granted."
const INVALID_SCOPE_MESSAGE: &str = "The request failed because the requested scope is \
     invalid or exceeds the scope that can be granted.";

/// The `error` code the model documents for `InvalidGrantException`: "Will be invalid_grant".
const INVALID_GRANT_ERROR_CODE: &str = "invalid_grant";

/// The `error` code it documents for `InvalidScopeException`: "Will be invalid_scope".
const INVALID_SCOPE_ERROR_CODE: &str = "invalid_scope";

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `CreateOAuth2TokenWithTokenExchangeError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-signin-signin.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `CreateOAuth2TokenWithTokenExchangeError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.signin#CreateOAuth2TokenWithTokenExchange")]
#[derive(Debug)]
pub enum CreateOAuth2TokenWithTokenExchangeErrorModeled {
    InternalServerException(InternalServerException),
    InvalidGrantException(InvalidGrantException),
    InvalidScopeException(InvalidScopeException),
    ServiceUnavailableException(ServiceUnavailableException),
    TooManyRequestsError(TooManyRequestsError),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::create_o_auth2_token_with_token_exchange::CreateOAuth2TokenWithTokenExchangeError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type CreateOAuth2TokenWithTokenExchangeError = crate::scaffolded::Scaffolded<CreateOAuth2TokenWithTokenExchangeErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<CreateOAuth2TokenWithTokenExchangeErrorModeled> for CreateOAuth2TokenWithTokenExchangeError {
    fn from(modeled: CreateOAuth2TokenWithTokenExchangeErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `CreateOAuth2TokenWithTokenExchange` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct CreateOAuth2TokenWithTokenExchange<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> CreateOAuth2TokenWithTokenExchange<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for CreateOAuth2TokenWithTokenExchange<Eng>
{
    type Input = CreateOAuth2TokenWithTokenExchangeInput;
    type Output = CreateOAuth2TokenWithTokenExchangeOutput;
    type Error = CreateOAuth2TokenWithTokenExchangeError;

    const NAME: &'static str = "CreateOAuth2TokenWithTokenExchange";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CREATE_O_AUTH2_TOKEN_WITH_TOKEN_EXCHANGE_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CREATE_O_AUTH2_TOKEN_WITH_TOKEN_EXCHANGE_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(
                CreateOAuth2TokenWithTokenExchangeErrorModeled::InternalServerException(
                    InternalServerException {
                        error: crate::state::SERVER_ERROR_CODE.to_string(),
                        message: "the signin OAuth 2.0 token store is unavailable".to_string(),
                    },
                )
                .into(),
            );
        };

        let now = SystemTime::now();
        // Which grant the request names decides which parameters it has to carry and what
        // the answer reports, so the grant is resolved first and everything else is read
        // against it. Each one judges the token it presents against what this emulator
        // ISSUED, which is the credential check this surface owes: the model serves it
        // unsigned, so nothing before the handler authenticated the caller.
        let granted = match input.grant_type.as_str() {
            TOKEN_EXCHANGE_GRANT => exchanged_subject_token(&*self.engine, &input, now)?,
            JWT_BEARER_GRANT => presented_assertion(&*self.engine, &input, now)?,
            // `TokenExchangeGrantType` is
            // `^urn:ietf:params:oauth:grant-type:(token-exchange|jwt-bearer)$` and
            // `@required`, so the boundary validator admitted one of those two before this
            // handler ran; a third value is unreachable through it and is refused as the
            // invalid parameter value it would be rather than served as some third grant.
            other => {
                return Err(
                    CreateOAuth2TokenWithTokenExchangeErrorModeled::ValidationException(
                        crate::state::validation_failed(format!(
                            "grant_type {other:?} is not a grant this endpoint implements"
                        )),
                    )
                    .into(),
                )
            }
        };

        let region = crate::state::request_region(ctx.parts());
        let user_agent = crate::state::request_user_agent(ctx.parts());
        let mut store = state.lock();

        // Reclaim what the clock has already made due before testing the store's bound, so
        // the bound is only ever reached by that many tokens that are all still live.
        store.purge_expired(now);
        if !store.has_room_for_token() {
            return Err(
                CreateOAuth2TokenWithTokenExchangeErrorModeled::TooManyRequestsError(
                    crate::state::token_quota_exceeded(),
                )
                .into(),
            );
        }

        let minted = store.issue_token(
            crate::state::NewToken {
                token_type: crate::state::TOKEN_TYPE_ACCESS,
                resource: granted.resource.clone(),
                // The OAuth 2.0 client of the grant, when it names one: `clientId` is the
                // client identifier of the JWT-bearer grant, and no other client takes part
                // — the exchange is authenticated by the token it presents.
                client_id: input.client_id,
                region,
                expires_in: granted.expires_in,
                // Heads its own chain, and so opens its own sign-in session: the exchange
                // issues no refresh token and is minted from none of this service's.
                chain: None,
                session_arn: None,
                user_agent,
            },
            now,
        );

        Ok(CreateOAuth2TokenWithTokenExchangeOutput {
            access_token: minted.token,
            issued_token_type: granted.issued_token_type.map(str::to_string),
            token_type: crate::state::BEARER_TOKEN_TYPE.to_string(),
            // Read off the stored record, so what this call promises is the lifetime
            // `IntrospectOAuth2TokenWithIAM` computes `exp` from.
            expires_in: i32::try_from(minted.expires_in).unwrap_or(i32::MAX),
            resource: granted.reports_grant.then_some(granted.resource),
            scope: granted.reports_grant.then_some(granted.scope).flatten(),
        })
    }
}

/// What a grant this exchange accepted resolved to: everything the mint and the answer are
/// built from, so each grant's own rules live in one function and the handler holds none.
struct Granted {
    /// The resource the issued token is scoped to.
    resource: String,
    /// The session policies the issued token carries, as the space-delimited list of IAM
    /// managed policy ARNs the grant resolved to, when it names any.
    scope: Option<String>,
    /// The token's lifetime in seconds: "the minimum of the provided token's validity and 1
    /// hour".
    expires_in: i64,
    /// `issuedTokenType`, which only the token-exchange grant reports.
    issued_token_type: Option<&'static str>,
    /// Whether the answer reports the `resource` and `scope` the grant resolved to: both are
    /// "Returned when grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer".
    reports_grant: bool,
}

/// The RFC 8693 token-exchange grant: the subject token it presents, judged, and the token
/// to mint for it.
fn exchanged_subject_token<Eng: Send + Sync + 'static>(
    engine: &Eng,
    input: &CreateOAuth2TokenWithTokenExchangeInput,
    now: SystemTime,
) -> Result<Granted, CreateOAuth2TokenWithTokenExchangeError> {
    let subject_token = supplied(input.subject_token.as_deref())
        .ok_or_else(|| missing_parameter("subject_token", TOKEN_EXCHANGE_GRANT))?;
    let subject_token_type = supplied(input.subject_token_type.as_deref())
        .ok_or_else(|| missing_parameter("subject_token_type", TOKEN_EXCHANGE_GRANT))?;
    if subject_token_type != JWT_SUBJECT_TOKEN_TYPE {
        return Err(malformed(format!(
            "subject_token_type {subject_token_type:?} is not a token type this exchange \
             reads; it reads {JWT_SUBJECT_TOKEN_TYPE}"
        )));
    }
    // "Required. Must be a service principal" for this grant, which the model cannot say
    // (the member is shared with the grant that only needs it conditionally).
    let resource = supplied(input.resource.as_deref())
        .ok_or_else(|| missing_parameter("resource", TOKEN_EXCHANGE_GRANT))?;
    let vouched = vouched_token(engine, subject_token, now)?;
    let scope = granted_scope(input.scope.as_deref())?;

    Ok(Granted {
        resource: resource.to_string(),
        scope,
        expires_in: lifetime_of(&vouched, now),
        issued_token_type: Some(ISSUED_ACCESS_TOKEN_TYPE),
        reports_grant: false,
    })
}

/// The RFC 7523 JWT-bearer grant: the assertion it presents, judged against what the request
/// restates of it, and the token to mint for it.
fn presented_assertion<Eng: Send + Sync + 'static>(
    engine: &Eng,
    input: &CreateOAuth2TokenWithTokenExchangeInput,
    now: SystemTime,
) -> Result<Granted, CreateOAuth2TokenWithTokenExchangeError> {
    let assertion = supplied(input.assertion.as_deref())
        .ok_or_else(|| missing_parameter("assertion", JWT_BEARER_GRANT))?;
    let vouched = vouched_token(engine, assertion, now)?;
    let presented = &vouched.claims;

    // "If provided …, must match the assertion's "client_id" claim": a request that names a
    // client the assertion does not is a request the assertion does not authorize, which is
    // the grant that is invalid rather than a parameter that is malformed.
    if let Some(client_id) = supplied(input.client_id.as_deref()) {
        if presented.claim_str(jwt::CLIENT_ID_CLAIM) != Some(client_id) {
            return Err(invalid_grant());
        }
    }

    // "Required when the assertion has no "resource" claim, otherwise must match it."
    let claimed_resource = presented.claim_str(RESOURCE_CLAIM).map(str::to_string);
    let resource = match (supplied(input.resource.as_deref()), claimed_resource) {
        (Some(requested), Some(claimed)) if requested != claimed => return Err(invalid_grant()),
        (Some(requested), _) => requested.to_string(),
        (None, Some(claimed)) => claimed,
        (None, None) => return Err(missing_parameter("resource", JWT_BEARER_GRANT)),
    };

    // "If provided …, must match the assertion's "scope" claim": the order of a
    // space-delimited scope list carries nothing, so the two match as SETS of entries.
    let claimed_scopes = presented.claimed_scopes();
    let scope = match granted_scope(input.scope.as_deref())? {
        Some(requested) => {
            if entry_set(&requested) != entry_set(&claimed_scopes.join(" ")) {
                return Err(invalid_scope());
            }
            Some(requested)
        }
        // The assertion's own scope claim, which the grant applies when the request restates
        // none. It is the assertion's, so it is not judged against this service's rule for a
        // scope a REQUEST states.
        None => (!claimed_scopes.is_empty()).then(|| claimed_scopes.join(" ")),
    };

    Ok(Granted {
        resource,
        scope,
        expires_in: lifetime_of(&vouched, now),
        // "Returned when grant_type=urn:ietf:params:oauth:grant-type:token-exchange", so not
        // for this grant.
        issued_token_type: None,
        reports_grant: true,
    })
}

/// The value a parameter supplies, or `None` when the request supplies none.
///
/// A parameter present with an EMPTY value supplies none: RFC 6749 §3.1 — "parameters sent
/// without a value MUST be treated as if they were omitted from the request".
fn supplied(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// A presented token this emulator VOUCHES for: the claim set it carries, and the issuance
/// this emulator holds for it.
struct VouchedToken {
    /// The token's claim set, as the shared reader decoded it.
    claims: jwt::CompactJws,
    /// When the issuance this emulator made for it stops being valid, which is the window
    /// the exchanged token's own lifetime is taken from.
    expires_at: SystemTime,
}

/// The token `presented`, when this emulator can vouch for it.
///
/// Three things have to hold, and every one of them failing is the same answer to the
/// caller — the grant it presented is not one this exchange can act on:
///
/// 1. it is a compact JWS carrying a JSON claim set, and not the UNSECURED form, which
///    [`jwt::read`] refuses: a value presented as an issuer's token is one no issuer signed;
/// 2. it is inside its own validity window. A token carrying no `exp` has none to be inside,
///    and the specifications of both grants require one (RFC 7523 §3: "The JWT MUST contain
///    an "exp" (expiration time) claim");
/// 3. THIS EMULATOR issued it, and that issuance is still live — the registry of
///    [`crate::state::issued_web_identity_tokens`]. Nothing here can check an outside
///    issuer's signature (its key set is published outside the emulator and nothing fetches
///    one), so a token this emulator did not issue is a credential it cannot verify and the
///    exchange mints nothing for it.
fn vouched_token<Eng: Send + Sync + 'static>(
    engine: &Eng,
    presented: &str,
    now: SystemTime,
) -> Result<VouchedToken, CreateOAuth2TokenWithTokenExchangeError> {
    let value = jwt::without_bearer_scheme(presented);
    let claims = jwt::read(value).map_err(|_| invalid_grant())?;
    if claims.outside_window(now).is_some() {
        return Err(invalid_grant());
    }
    let registry = crate::state::issued_web_identity_tokens(engine).ok_or_else(invalid_grant)?;
    let issued = registry
        .lock()
        .issued(value, now)
        .cloned()
        .ok_or_else(invalid_grant)?;
    Ok(VouchedToken {
        claims,
        expires_at: issued.expires_at,
    })
}

/// The lifetime of the token this exchange mints for `vouched`: "the minimum of the provided
/// token's validity and 1 hour".
///
/// The validity is the one the EMULATOR's own issuance records, not what the presented value
/// claims for itself. A lifetime is reported inside `TokenExpiresIn`'s own
/// `@range(min: 1, max: 3600)`.
fn lifetime_of(vouched: &VouchedToken, now: SystemTime) -> i64 {
    let remaining = vouched
        .expires_at
        .duration_since(now)
        .map(|left| i64::try_from(left.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default();
    remaining.clamp(1, crate::state::EXCHANGED_TOKEN_EXPIRES_IN)
}

/// The `scope` the request states, judged: `None` when it states none.
///
/// `scope` is "The IAM managed policy Amazon Resource Names (ARNs) to apply as session
/// policies that further scope down the permissions of the issued access token, provided as
/// a space-delimited list", so an entry that is not such an ARN names no policy this service
/// could apply — "a scope that is invalid", which is what `InvalidScopeException` states.
fn granted_scope(
    scope: Option<&str>,
) -> Result<Option<String>, CreateOAuth2TokenWithTokenExchangeError> {
    let Some(scope) = supplied(scope) else {
        return Ok(None);
    };
    let entries: Vec<&str> = scope.split_whitespace().collect();
    if entries.is_empty() || !entries.iter().all(|entry| is_managed_policy_arn(entry)) {
        return Err(invalid_scope());
    }
    Ok(Some(entries.join(" ")))
}

/// Whether `entry` is the ARN of an IAM managed policy:
/// `arn:<partition>:iam::<account or `aws`>:policy/<name>` — no region, and either an
/// account's own policy or an AWS managed one, which is the ARN form IAM publishes for the
/// policies a session policy can name.
fn is_managed_policy_arn(entry: &str) -> bool {
    let mut segments = entry.split(':');
    let (Some("arn"), Some(partition), Some("iam"), Some(""), Some(account), Some(resource), None) = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    ) else {
        return false;
    };
    let account_names_an_owner =
        account == "aws" || (account.len() == 12 && account.bytes().all(|b| b.is_ascii_digit()));
    partition.starts_with("aws")
        && account_names_an_owner
        && resource
            .strip_prefix("policy/")
            .is_some_and(|name| !name.is_empty())
}

/// The entries of a space-delimited list, as the set they are: a scope list states WHICH
/// policies apply, not in which order.
fn entry_set(list: &str) -> ::std::collections::BTreeSet<&str> {
    list.split_whitespace().collect()
}

/// The refusal of a grant this exchange cannot act on.
fn invalid_grant() -> CreateOAuth2TokenWithTokenExchangeError {
    CreateOAuth2TokenWithTokenExchangeErrorModeled::InvalidGrantException(InvalidGrantException {
        error: INVALID_GRANT_ERROR_CODE.to_string(),
        message: INVALID_GRANT_MESSAGE.to_string(),
    })
    .into()
}

/// The refusal of a scope this exchange cannot grant.
fn invalid_scope() -> CreateOAuth2TokenWithTokenExchangeError {
    CreateOAuth2TokenWithTokenExchangeErrorModeled::InvalidScopeException(InvalidScopeException {
        error: INVALID_SCOPE_ERROR_CODE.to_string(),
        message: INVALID_SCOPE_MESSAGE.to_string(),
    })
    .into()
}

/// The refusal of a request that supplies no value for a parameter the grant it named
/// requires. The parameter is named by its OAuth 2.0 wire name, the one the model binds it
/// under (`jsonName`) and the one a client reads in the specification of its grant.
fn missing_parameter(
    parameter: &str,
    grant_type: &str,
) -> CreateOAuth2TokenWithTokenExchangeError {
    malformed(format!(
        "{parameter} is required when grant_type is {grant_type}"
    ))
}

/// The modelled refusal of a request whose parameters this exchange cannot accept.
fn malformed(message: String) -> CreateOAuth2TokenWithTokenExchangeError {
    CreateOAuth2TokenWithTokenExchangeErrorModeled::ValidationException(
        crate::state::validation_failed(message),
    )
    .into()
}
