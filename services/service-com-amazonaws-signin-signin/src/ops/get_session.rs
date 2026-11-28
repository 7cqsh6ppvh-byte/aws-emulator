// SPDX-License-Identifier: CC0-1.0

//! @op GetSession
//! Reports the details of ONE sign-in session of the caller's account.
//!
//! ## What a call does
//!
//! A session is opened by a Sign-In grant and persisted in
//! [`crate::state::ComAmazonawsSigninSigninState::sessions`] (see
//! [`crate::state::sessions`]), so this operation resolves the ARN the request names
//! against that store and reports the record as it stands: its status, the identity that
//! owns it, the client that opened it and the resource its tokens are bound to, and the
//! instants it was opened at, expires at and was last refreshed at.
//!
//! A session the caller does not have is NOT FOUND: "a session that belongs to a different
//! identity or account is reported as not found". Which sessions the caller has is
//! `principalArn`'s rule, shared with `ListSessions` and `BatchRevokeSessions`
//! ([`crate::state::sessions::SigninSession::is_owned_by`]): the identity it names, every
//! identity of the account for the `arn:aws:iam::{account-id}:*` form, and the caller's own
//! when the request names none.
//!
//! READ-ONLY, as the model marks it: nothing about the session changes because it was read —
//! in particular `lastUsedAt` is the instant a token was last minted into the session, not
//! the instant somebody looked at it.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read it through the guard it hands back.
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `GetSession`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-signin-signin/smithy-model/com-amazonaws-signin-signin.json")
//! ```
//!
//! Returns the details of a single sign-in session. The session must belong to the identity
//! specified by principalArn, or to the caller if principalArn is omitted. A session that
//! belongs to a different identity or account is reported as not found.
//!
//! ## Input
//!
//! * `principalArn` (PrincipalArnFilter, len 20..2048, pattern
//!   ^arn:aws:((iam::[0-9]{12}:role/[a-zA-Z0-9_+=,.@-]{1,64})|(iam::[0-9]{12}:user/[a-zA-Z0-9_+=,.@-]{1,64})|(sts::[0-9]{12}:
//!   …) — The identity that owns the session. Omit to use the caller. Specify
//!   arn:aws:iam::{account-id}:* to retrieve any session in the account.
//! * `sessionArn` (SessionArn, len 1..256) **required** — The ARN of the session to retrieve
//!
//! ## Output
//!
//! * `clientId` (String) — The OAuth client that created the session
//! * `clientType` (ClientType, one of: CLI | MCP) — The type of OAuth client that created the
//!   session
//! * `expiresAt` (Long) **required** — The time the session expires, in Unix epoch seconds
//! * `issuedAt` (Long) **required** — The time the session was created, in Unix epoch seconds
//! * `issuedInRegion` (String) — The AWS Region where the session was created
//! * `lastUsedAt` (Long) — The time the session was last refreshed, in Unix epoch seconds
//! * `originSessionArn` (SessionArn, len 1..256) — The ARN of the session this session
//!   originated from
//! * `principalArn` (PrincipalArn, len 20..2048, pattern
//!   ^arn:aws:((iam::[0-9]{12}:role/[a-zA-Z0-9_+=,.@-]{1,64})|(iam::[0-9]{12}:user/[a-zA-Z0-9_+=,.@-]{1,64})|(sts::[0-9]{12}:
//!   …) **required** — The IAM identity that owns the session
//! * `resource` (String) — The resource that the session's tokens are bound to
//! * `role` (PrincipalArn, len 20..2048, pattern
//!   ^arn:aws:((iam::[0-9]{12}:role/[a-zA-Z0-9_+=,.@-]{1,64})|(iam::[0-9]{12}:user/[a-zA-Z0-9_+=,.@-]{1,64})|(sts::[0-9]{12}:
//!   …) — The IAM role for the session, when the owner is a role
//! * `sessionArn` (SessionArn, len 1..256) **required** — The session ARN
//! * `status` (SessionStatus, one of: ACTIVE | REVOKED) — The session status
//! * `userAgent` (String) — The user agent captured when the session was created or last
//!   refreshed
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 400) — You do not have sufficient access to perform this
//!   action.
//! * `InternalServerException` (HTTP 500) — The request failed because of an internal server
//!   error.
//! * `ResourceNotFoundException` (HTTP 404) — Error thrown when requested resource is not
//!   found HTTP Status Code: 404 Not Found Used when the specified resource does not exist
//! * `TooManyRequestsError` (HTTP 429) — The request failed because you exceeded the request
//!   rate limit for this operation.
//! * `ValidationException` (HTTP 400) — The request failed because it contains a malformed,
//!   missing, or invalid parameter.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `GetSessionError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-signin-signin.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `GetSessionError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.signin#GetSession")]
#[derive(Debug)]
pub enum GetSessionErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    TooManyRequestsError(TooManyRequestsError),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::get_session::GetSessionError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type GetSessionError = crate::scaffolded::Scaffolded<GetSessionErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<GetSessionErrorModeled> for GetSessionError {
    fn from(modeled: GetSessionErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `GetSession` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct GetSession<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> GetSession<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for GetSession<Eng>
{
    type Input = GetSessionInput;
    type Output = GetSessionOutput;
    type Error = GetSessionError;

    const NAME: &'static str = "GetSession";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_SESSION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_SESSION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let _ = ctx;
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(GetSessionErrorModeled::InternalServerException(
                InternalServerException {
                    error: crate::state::SERVER_ERROR_CODE.to_string(),
                    message: "the signin session store is unavailable".to_string(),
                },
            )
            .into());
        };

        let store = state.lock();
        let found = store
            .session(&input.session_arn, ::std::time::SystemTime::now())
            .filter(|session| session.is_owned_by(input.principal_arn.as_deref()));
        let Some(session) = found else {
            // Unknown, past its own expiry, or owned by another identity or another
            // account: all of them are reported as the resource not existing, which is
            // what keeps one account's sessions invisible to another and an ended sign-in
            // out of the answer.
            return Err(GetSessionErrorModeled::ResourceNotFoundException(
                crate::state::resource_not_found(),
            )
            .into());
        };
        Ok(session.to_details())
    }
}
