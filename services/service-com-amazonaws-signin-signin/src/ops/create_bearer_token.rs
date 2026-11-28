// SPDX-License-Identifier: CC0-1.0

//! @op CreateBearerToken
//! Exchanges the calling IAM principal's credentials for a bearer token the caller presents
//! to one AWS service.
//!
//! ## What a call does
//!
//! The grant mints ONE token per call: a fresh opaque token value and a record in
//! [`crate::state::ComAmazonawsSigninSigninState::oauth_tokens`] holding the claims
//! `IntrospectOAuth2TokenWithIAM` reports for it, bound to the sign-in session the grant
//! OPENS ([`crate::state::sessions`]), which `GetSession` and `ListSessions` then report and
//! `BatchRevokeSessions` revokes. Nothing is reused between calls, so two calls with the
//! same arguments yield two different tokens and expiring one leaves the other alone.
//!
//! Its client is the one every client-credentials grant of this service has
//! ([`crate::state::IAM_CLIENT_CREDENTIALS_CLIENT_ID`]): no client secret takes part, the
//! caller's SigV4 signature is what authenticates it.
//!
//! ## How long the token lasts
//!
//! `durationSeconds` is "from 300 (5 minutes) up to the maximum allowed for the service,
//! currently 43200 (12 hours). If omitted, the token is valid for 12 hours". The floor is
//! `TokenDuration`'s own `@range(min: 300)`, already refused at the boundary; the ceiling is
//! not modelled, so this handler refuses a longer one with the modelled
//! `ValidationException` rather than quietly minting a token that outlives what the service
//! grants ([`crate::state::BEARER_TOKEN_MAX_DURATION`] is both that ceiling and the lifetime
//! of a token the request states no duration for). `expiresIn` is then read off the stored
//! record, so what the call promises is the lifetime introspection computes `exp` from.
//!
//! ## Why the token is opaque
//!
//! `accessToken` targets the same `OAuthAccessToken` shape every grant of this service mints
//! — the form `IntrospectOAuth2TokenWithIAM` accepts is `^ASO[AR][A-Za-z0-9+/=_\-]+$`, which
//! no JWT takes — so a token is `ASOA` plus opaque random characters and the claims live in
//! the record it keys. See `create_o_auth2_token_with_iam.rs` for that reasoning in full.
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
//! # Modeled contract for `CreateBearerToken`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-signin-signin/smithy-model/com-amazonaws-signin-signin.json")
//! ```
//!
//! Creates a bearer token that represents your IAM credentials and can be used to access a
//! supported AWS service. By default, the token is valid for 12 hours.
//!
//! ## Input
//!
//! * `durationSeconds` (TokenDuration, range 300..) — The requested token lifetime in
//!   seconds, from 300 (5 minutes) up to the maximum allowed for the service, currently 43200
//!   (12 hours). If omitted, the token is valid for 12 hours.
//! * `grantType` (ClientCredentialsGrantType, pattern ^client_credentials$) **required** —
//!   The grant type. Must be "client_credentials".
//! * `resource` (Resource, len 1..2048) **required** — The AWS service the bearer token is
//!   for. Example: "ecr.amazonaws.com".
//!
//! ## Output
//!
//! * `accessToken` (OAuthAccessToken, len 1..4096) **required** — The bearer token. Present
//!   it to the AWS service named in the request.
//! * `expiresIn` (BearerTokenExpiresIn, range 1..) **required** — Token lifetime in seconds.
//! * `tokenType` (BearerTokenType, pattern ^Bearer$) **required** — The token type. Always
//!   "Bearer".
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 400) — You do not have sufficient access to perform this
//!   action.
//! * `InternalServerException` (HTTP 500) — The request failed because of an internal server
//!   error.
//! * `TooManyRequestsError` (HTTP 429) — The request failed because you exceeded the request
//!   rate limit for this operation.
//! * `ValidationException` (HTTP 400) — The request failed because it contains a malformed,
//!   missing, or invalid parameter.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `CreateBearerTokenError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-signin-signin.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `CreateBearerTokenError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.signin#CreateBearerToken")]
#[derive(Debug)]
pub enum CreateBearerTokenErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    TooManyRequestsError(TooManyRequestsError),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::create_bearer_token::CreateBearerTokenError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type CreateBearerTokenError = crate::scaffolded::Scaffolded<CreateBearerTokenErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<CreateBearerTokenErrorModeled> for CreateBearerTokenError {
    fn from(modeled: CreateBearerTokenErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `CreateBearerToken` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct CreateBearerToken<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> CreateBearerToken<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for CreateBearerToken<Eng>
{
    type Input = CreateBearerTokenInput;
    type Output = CreateBearerTokenOutput;
    type Error = CreateBearerTokenError;

    const NAME: &'static str = "CreateBearerToken";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CREATE_BEARER_TOKEN_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CREATE_BEARER_TOKEN_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(CreateBearerTokenErrorModeled::InternalServerException(
                InternalServerException {
                    error: crate::state::SERVER_ERROR_CODE.to_string(),
                    message: "the signin OAuth 2.0 token store is unavailable".to_string(),
                },
            )
            .into());
        };

        // The service's own ceiling on the requested lifetime, which the model does not
        // carry: `TokenDuration` is `@range(min: 300)` with no maximum, and the operation
        // documents one. A request above it asks for a token this service does not grant,
        // which is an invalid parameter value rather than a token quietly shortened to fit.
        let duration = input
            .duration_seconds
            .map_or(crate::state::BEARER_TOKEN_MAX_DURATION, i64::from);
        if duration > crate::state::BEARER_TOKEN_MAX_DURATION {
            return Err(CreateBearerTokenErrorModeled::ValidationException(
                crate::state::validation_failed(format!(
                    "durationSeconds {duration} is longer than the maximum token lifetime \
                     of {} seconds",
                    crate::state::BEARER_TOKEN_MAX_DURATION
                )),
            )
            .into());
        }

        let now = ::std::time::SystemTime::now();
        let region = crate::state::request_region(ctx.parts());
        let user_agent = crate::state::request_user_agent(ctx.parts());
        let mut store = state.lock();

        // Reclaim what the clock has already made due before testing the store's bound, so
        // the bound is only ever reached by that many tokens that are all still live.
        store.purge_expired(now);
        if !store.has_room_for_token() {
            return Err(CreateBearerTokenErrorModeled::TooManyRequestsError(
                crate::state::token_quota_exceeded(),
            )
            .into());
        }

        let minted = store.issue_token(
            crate::state::NewToken {
                token_type: crate::state::TOKEN_TYPE_ACCESS,
                resource: input.resource,
                client_id: Some(crate::state::IAM_CLIENT_CREDENTIALS_CLIENT_ID.to_string()),
                region,
                expires_in: duration,
                // Heads its own chain and so opens its own sign-in session: this grant
                // issues no refresh token and is minted from none.
                chain: None,
                session_arn: None,
                user_agent,
            },
            now,
        );

        Ok(CreateBearerTokenOutput {
            access_token: minted.token,
            token_type: crate::state::BEARER_TOKEN_TYPE.to_string(),
            // Read off the stored record, so what this call promises is the lifetime
            // `IntrospectOAuth2TokenWithIAM` computes `exp` from.
            expires_in: i32::try_from(minted.expires_in).unwrap_or(i32::MAX),
        })
    }
}
