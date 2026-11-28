// SPDX-License-Identifier: CC0-1.0

//! @op BatchRevokeSessions
//! Revokes up to five sign-in sessions of the caller's account, reporting each session's
//! outcome on its own.
//!
//! ## What a call does
//!
//! Revoking a session flags the record this service holds for it
//! ([`crate::state::sessions`]) AND the tokens bound to it: the session "can no longer be
//! refreshed", and a token minted in it is no longer one `IntrospectOAuth2TokenWithIAM`
//! reports as active. The record is kept and flagged rather than dropped, so a revoked
//! session is still reported — as `REVOKED` — until its lifetime runs out, and "revoking a
//! session that is already revoked succeeds".
//!
//! Which sessions the caller may revoke is `principalArn`'s rule, the one `GetSession` and
//! `ListSessions` also apply ([`crate::state::sessions::SigninSession::is_owned_by`]): the
//! identity it names, every identity of the account for the `arn:aws:iam::{account-id}:*`
//! form, and the caller's own when the request names none.
//!
//! ## Per-session outcomes
//!
//! "Failures for individual sessions are returned in the errors list and do not fail the
//! whole request": an ARN that names no session of this caller — unknown, past its own
//! expiry, or owned by another identity or another account — is one `errors` entry carrying
//! the same error code and sentence this service's `ResourceNotFoundException` states for a
//! resource that does not exist, and every other named session is revoked. So the two lists
//! together name every ARN the request carried, each exactly once, in the order the request
//! named them.
//!
//! `reason` is "the reason for revoking the sessions": the model gives a session no member
//! to report one back on — neither `Session` nor `GetSessionOutput` declares one — so it is
//! accepted and nothing of this service's surface reports it.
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
//! # Modeled contract for `BatchRevokeSessions`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-signin-signin/smithy-model/com-amazonaws-signin-signin.json")
//! ```
//!
//! Revokes up to five sign-in sessions. A revoked session can no longer be refreshed.
//! Revoking a session that is already revoked succeeds. Each session must belong to the
//! identity specified by principalArn, or to the caller if principalArn is omitted.
//! Failures for individual sessions are returned in the errors list and do not fail the
//! whole request.
//!
//! ## Input
//!
//! * `principalArn` (PrincipalArnFilter, len 20..2048, pattern
//!   ^arn:aws:((iam::[0-9]{12}:role/[a-zA-Z0-9_+=,.@-]{1,64})|(iam::[0-9]{12}:user/[a-zA-Z0-9_+=,.@-]{1,64})|(sts::[0-9]{12}:
//!   …) — The identity that owns the sessions. Omit to use the caller. Specify
//!   arn:aws:iam::{account-id}:* to revoke any session in the account.
//! * `reason` (RevocationReason, len 1..256) — The reason for revoking the sessions
//! * `sessionArns` (SessionArnList, len 1..5) **required** — The ARNs of the sessions to
//!   revoke
//!
//! ## Output
//!
//! * `errors` (BatchRevokeSessionErrorList) **required** — Sessions that could not be revoked
//! * `revokedSessions` (RevokedSessionList) **required** — Sessions that were revoked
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
// `BatchRevokeSessionsError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-signin-signin.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `BatchRevokeSessionsError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.signin#BatchRevokeSessions")]
#[derive(Debug)]
pub enum BatchRevokeSessionsErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    TooManyRequestsError(TooManyRequestsError),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::batch_revoke_sessions::BatchRevokeSessionsError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type BatchRevokeSessionsError = crate::scaffolded::Scaffolded<BatchRevokeSessionsErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<BatchRevokeSessionsErrorModeled> for BatchRevokeSessionsError {
    fn from(modeled: BatchRevokeSessionsErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `BatchRevokeSessions` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct BatchRevokeSessions<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> BatchRevokeSessions<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for BatchRevokeSessions<Eng>
{
    type Input = BatchRevokeSessionsInput;
    type Output = BatchRevokeSessionsOutput;
    type Error = BatchRevokeSessionsError;

    const NAME: &'static str = "BatchRevokeSessions";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::BATCH_REVOKE_SESSIONS_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::BATCH_REVOKE_SESSIONS_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let _ = ctx;
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(BatchRevokeSessionsErrorModeled::InternalServerException(
                InternalServerException {
                    error: crate::state::SERVER_ERROR_CODE.to_string(),
                    message: "the signin session store is unavailable".to_string(),
                },
            )
            .into());
        };

        // `sessionArns` is modelled `@required` with `@length(min: 1, max: 5)`, so the
        // boundary validator already refused a request naming none or more than five.
        let now = ::std::time::SystemTime::now();
        let mut revoked_sessions = Vec::with_capacity(input.session_arns.len());
        let mut errors = Vec::new();
        let mut store = state.lock();
        for session_arn in input.session_arns {
            if store.revoke_session(&session_arn, input.principal_arn.as_deref(), now) {
                revoked_sessions.push(RevokedSession { session_arn });
            } else {
                let not_found = crate::state::resource_not_found();
                errors.push(BatchRevokeSessionError {
                    session_arn,
                    code: not_found.error,
                    message: not_found.message,
                });
            }
        }

        Ok(BatchRevokeSessionsOutput {
            revoked_sessions,
            errors,
        })
    }
}
