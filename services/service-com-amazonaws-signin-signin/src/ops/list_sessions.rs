// SPDX-License-Identifier: CC0-1.0

//! @op ListSessions
//! Enumerates the sign-in sessions of one IAM identity, or of the whole account.
//!
//! ## What a call does
//!
//! The sessions this serves are the records Sign-In grants opened
//! ([`crate::state::sessions`]), so a page is read straight off
//! [`crate::state::ComAmazonawsSigninSigninState::sessions`]. Whose sessions are listed is
//! `principalArn`'s rule, the one `GetSession` and `BatchRevokeSessions` also apply
//! ([`crate::state::sessions::SigninSession::is_owned_by`]): the identity it names, every
//! identity of the account for the `arn:aws:iam::{account-id}:*` form, and the caller's own
//! when the request names none. The other filters — `status`, `clientId`, `issuedAfter`,
//! `issuedBefore` — are "combined with a logical AND", which is
//! [`crate::state::sessions::SessionQuery`].
//!
//! An identity with no sessions has an EMPTY page, not a failure: a session is not a
//! resource the account either has or lacks, and this operation declares no not-found error.
//!
//! ## Pagination
//!
//! The store orders sessions by session id, and a `nextToken` is the id the next page starts
//! at — a token this operation issued, refused with the modelled `ValidationException`
//! otherwise ([`crate::state::sessions::is_session_page_token`]). A page resumes at the first
//! id AT OR AFTER the token, so a page is still served once the session its token named has
//! been reclaimed.
//!
//! READ-ONLY, as the model marks it: listing changes nothing about any session.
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
//! # Modeled contract for `ListSessions`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-signin-signin/smithy-model/com-amazonaws-signin-signin.json")
//! ```
//!
//! Lists sign-in sessions for an IAM identity in your account. If you omit principalArn,
//! the operation lists the caller's own sessions. Specify a user or role ARN to list that
//! identity's sessions, or specify arn:aws:iam::{account-id}:* to list all sessions in the
//! account. Filters are combined with a logical AND.
//!
//! ## Input
//!
//! * `clientId` (String) — Returns only sessions created by this OAuth client
//! * `issuedAfter` (Long) — Returns only sessions created at or after this time, in Unix
//!   epoch seconds
//! * `issuedBefore` (Long) — Returns only sessions created before this time, in Unix epoch
//!   seconds
//! * `maxResults` (SessionsMaxResults, range 1..100) — Maximum number of results to return
//! * `nextToken` (NextToken, len 0..2048, pattern ^[-a-zA-Z0-9+=/_]*$) — Token for pagination
//! * `principalArn` (PrincipalArnFilter, len 20..2048, pattern
//!   ^arn:aws:((iam::[0-9]{12}:role/[a-zA-Z0-9_+=,.@-]{1,64})|(iam::[0-9]{12}:user/[a-zA-Z0-9_+=,.@-]{1,64})|(sts::[0-9]{12}:
//!   …) — The identity whose sessions to list. Omit to list the caller's own sessions.
//!   Specify arn:aws:iam::{account-id}:* to list all sessions in the account.
//! * `status` (SessionStatus, one of: ACTIVE | REVOKED) — Returns only sessions with this
//!   status
//!
//! ## Output
//!
//! * `items` (SessionSummaryList) **required** — List of session summaries
//! * `nextToken` (NextToken, len 0..2048, pattern ^[-a-zA-Z0-9+=/_]*$) — Token for next page
//!   of results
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
// `ListSessionsError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-signin-signin.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `ListSessionsError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.signin#ListSessions")]
#[derive(Debug)]
pub enum ListSessionsErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    TooManyRequestsError(TooManyRequestsError),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::list_sessions::ListSessionsError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type ListSessionsError = crate::scaffolded::Scaffolded<ListSessionsErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<ListSessionsErrorModeled> for ListSessionsError {
    fn from(modeled: ListSessionsErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `ListSessions` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct ListSessions<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> ListSessions<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for ListSessions<Eng>
{
    type Input = ListSessionsInput;
    type Output = ListSessionsOutput;
    type Error = ListSessionsError;

    const NAME: &'static str = "ListSessions";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_SESSIONS_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_SESSIONS_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let _ = ctx;
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(ListSessionsErrorModeled::InternalServerException(
                InternalServerException {
                    error: crate::state::SERVER_ERROR_CODE.to_string(),
                    message: "the signin session store is unavailable".to_string(),
                },
            )
            .into());
        };

        // `maxResults` is modelled `@range(min: 1, max: 100)` and the boundary validator
        // refused anything outside it before this handler ran, so the only case left is an
        // absent value: serve the largest page the model allows. The `clamp` states that
        // invariant rather than correcting a caller — a value reaching here outside the
        // range is a validator bug, which the debug assertion surfaces instead of silently
        // repairing.
        let requested = input.max_results.unwrap_or(crate::state::SESSION_PAGE_LIMIT);
        debug_assert!(
            (1..=crate::state::SESSION_PAGE_LIMIT).contains(&requested),
            "maxResults {requested} should have been refused at the boundary"
        );
        let page_size = usize::try_from(requested.clamp(1, crate::state::SESSION_PAGE_LIMIT))
            .expect("a page size clamped into 1..=100 fits in usize");

        // The token is the session id the next page starts at. Its own pattern
        // `^[-a-zA-Z0-9+=/_]*$` is wider than the ids this service mints, so a token this
        // operation never issued is refused with the modelled `ValidationException` rather
        // than served as a page of somebody else's choosing.
        if let Some(token) = input.next_token.as_deref() {
            if !crate::state::is_session_page_token(token) {
                return Err(ListSessionsErrorModeled::ValidationException(
                    crate::state::validation_failed(format!(
                        "nextToken {token:?} is not a token returned by ListSessions"
                    )),
                )
                .into());
            }
        }

        let query = crate::state::SessionQuery {
            status: input.status,
            client_id: input.client_id,
            issued_after: input.issued_after,
            issued_before: input.issued_before,
        };
        let (items, next_token) = state.lock().sessions_page(
            input.principal_arn.as_deref(),
            &query,
            input.next_token.as_deref(),
            page_size,
            ::std::time::SystemTime::now(),
        );
        Ok(ListSessionsOutput { items, next_token })
    }
}
