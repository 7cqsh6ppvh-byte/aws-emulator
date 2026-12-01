// SPDX-License-Identifier: CC0-1.0

//! @op AssumeQueueRoleForRead
//!
//! "Gets Amazon Web Services credentials from the queue role. The IAM permissions of the
//! credentials are scoped down to have read-only access" — the credentials a client reads a
//! queue's work with. Two facts decide the answer, both read from stored state:
//!
//! * what the credentials ARE is a session of the queue's own `roleArn`, minted through the
//!   token service's role-session mint ([`crate::state::vend_scoped_role_session`]), so a
//!   request signed with them is resolved as that role everywhere. They are CAPPED to reads
//!   while they are minted ([`crate::state::read_only_session_policies`]): a session policy
//!   is what scopes a vended credential down, so the holder may do what the queue role
//!   allows AND nothing but read;
//! * a queue created without a role has none to vend, and this response's `credentials`
//!   member is `@required` — unlike the worker variant's, which is optional for exactly that
//!   case — so such a queue is refused the modelled 400
//!   ([`crate::state::queue_has_no_role`]) rather than answered 200 carrying nothing.
//!
//! The queue is reached only through its farm, exactly as the model's path nests it, so each
//! level the request names and this service does not hold is a 404 naming that level.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `AssumeQueueRoleForRead`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-deadline-deadline/smithy-model/com-amazonaws-deadline-deadline.json")
//! ```
//!
//! Gets Amazon Web Services credentials from the queue role. The IAM permissions of the
//! credentials are scoped down to have read-only access.
//!
//! ## Input
//!
//! * `farmId` (FarmId, pattern ^farm-[0-9a-f]{32}$) **required** — The farm ID of the farm
//!   containing the queue.
//! * `queueId` (QueueId, pattern ^queue-[0-9a-f]{32}$) **required** — The queue ID.
//!
//! ## Output
//!
//! * `credentials` (AwsCredentials) **required** — The credentials for the queue role.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You don't have permission to perform the action.
//! * `InternalServerErrorException` (HTTP 500) — Deadline Cloud can't process your request
//!   right now. Try again later.
//! * `ResourceNotFoundException` (HTTP 404) — The requested resource can't be found.
//! * `ThrottlingException` (HTTP 429) — Your request exceeded a request rate quota.
//! * `ValidationException` (HTTP 400) — The request isn't valid. This can occur if your
//!   request contains malformed JSON or unsupported characters.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `AssumeQueueRoleForReadError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-deadline-deadline.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `AssumeQueueRoleForReadError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.deadline#AssumeQueueRoleForRead")]
#[derive(Debug)]
pub enum AssumeQueueRoleForReadErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerErrorException(InternalServerErrorException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::assume_queue_role_for_read::AssumeQueueRoleForReadError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type AssumeQueueRoleForReadError = crate::scaffolded::Scaffolded<AssumeQueueRoleForReadErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<AssumeQueueRoleForReadErrorModeled> for AssumeQueueRoleForReadError {
    fn from(modeled: AssumeQueueRoleForReadErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `AssumeQueueRoleForRead` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct AssumeQueueRoleForRead<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> AssumeQueueRoleForRead<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for AssumeQueueRoleForRead<Eng>
{
    type Input = AssumeQueueRoleForReadInput;
    type Output = AssumeQueueRoleForReadOutput;
    type Error = AssumeQueueRoleForReadError;

    const NAME: &'static str = "AssumeQueueRoleForRead";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::ASSUME_QUEUE_ROLE_FOR_READ_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::ASSUME_QUEUE_ROLE_FOR_READ_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(
                AssumeQueueRoleForReadErrorModeled::InternalServerErrorException(
                    crate::state::state_unavailable(),
                )
                .into(),
            );
        };

        // Which role is to be vended is the whole of what this call reads: the store guard is
        // given up before the token service's own stores are reached (see
        // [`crate::state::vend_scoped_role_session`]).
        let role_arn = {
            let store = state.lock();
            // The queue is reached only through its farm, so both levels the path names are
            // reported as themselves.
            if store.farm(&input.farm_id).is_none() {
                return Err(AssumeQueueRoleForReadErrorModeled::ResourceNotFoundException(
                    crate::state::not_found(crate::state::RESOURCE_TYPE_FARM, &input.farm_id),
                )
                .into());
            }
            let Some(queue) = store.queue(&input.farm_id, &input.queue_id) else {
                return Err(AssumeQueueRoleForReadErrorModeled::ResourceNotFoundException(
                    crate::state::not_found(crate::state::RESOURCE_TYPE_QUEUE, &input.queue_id),
                )
                .into());
            };
            queue.role_arn.clone()
        };

        // A queue with no role has no credentials to vend, and `credentials` is a `@required`
        // member of this response: there is no answer this operation can give carrying none.
        let Some(role_arn) = role_arn else {
            return Err(AssumeQueueRoleForReadErrorModeled::ValidationException(
                crate::state::queue_has_no_role(&input.queue_id),
            )
            .into());
        };

        // The session is named after the queue whose role it is — the request names no other
        // holder — and it is capped to reads, which is what "scoped down to have read-only
        // access" is: the credential keeps the queue role's own permissions and may do
        // nothing but read under them.
        let credentials = crate::state::vend_scoped_role_session(
            &*self.engine,
            ctx.credential_store(),
            ::std::time::SystemTime::now(),
            &role_arn,
            &input.queue_id,
            crate::state::read_only_session_policies(),
        )
        .ok_or_else(|| {
            AssumeQueueRoleForReadError::from(
                AssumeQueueRoleForReadErrorModeled::InternalServerErrorException(
                    crate::state::state_unavailable(),
                ),
            )
        })?;

        Ok(AssumeQueueRoleForReadOutput { credentials })
    }
}
