// SPDX-License-Identifier: CC0-1.0

//! @op LeaveOrganization
//! Takes the CALLING account out of the organization it belongs to, which is what makes
//! the standalone topology — an account that belongs to no organization — reachable over
//! the wire. This is the ONLY file to touch for this operation.
//!
//! The operation is the one a MEMBER account removes ITSELF with ("Removes a member
//! account from its parent organization"), so what it is decided from is the caller's
//! membership
//! ([`crate::state::ComAmazonawsOrganizationsAwsorganizationsv20161128State::caller_membership`]),
//! the one place this service answers "is this account in an organization, and does it
//! manage it":
//!
//! * an account that belongs to NO organization has none to leave, which is
//!   `AWSOrganizationsNotInUseException`;
//! * an organization's MANAGEMENT account cannot leave it — "You can't remove a
//!   management account from an organization… you must first delete the current
//!   organization of the management account" — which is
//!   `MasterCannotLeaveOrganizationException`;
//! * a member account leaves: the membership, and everything that hangs off it, is
//!   removed ([`crate::state::ComAmazonawsOrganizationsAwsorganizationsv20161128State::clear_membership`]),
//!   so every organization-scoped read answers the standalone arm from then on.
//!
//! HAND-AUTHORED: the scaffold op-stub generator declined to emit a stub for this
//! operation because its input is `smithy.api#Unit`, which it does not type yet (see
//! `src/ops/SKIPPED_STUBS.md`). The input, output, error enum and schemas a generated
//! stub would have carried are therefore written out below, in the same shape as the
//! hand-authored sibling `describe_organization.rs` and the rendered sibling
//! `remove_account_from_organization.rs`; `build.rs` picks the operation up from the
//! `@op` line above and wires it into the service's routing table.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request. Reach the
//! store through [`crate::state::service_state`] and read and write it through the guard
//! it hands back.
//!
//! ---
//!
//! # Modeled contract for `LeaveOrganization`
//!
//! Removes a member account from its parent organization. This version of the operation
//! is performed by the account that wants to leave. To remove a member account as a user
//! in the management account, use `RemoveAccountFromOrganization` instead.
//!
//! ## Input
//!
//! None (`smithy.api#Unit`).
//!
//! ## Output
//!
//! None (`smithy.api#Unit`): the operation answers an empty body.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403)
//! * `AccountNotFoundException` (HTTP 404)
//! * `AWSOrganizationsNotInUseException` (HTTP 404) — Your account isn't a member of an
//!   organization.
//! * `ConcurrentModificationException` (HTTP 409)
//! * `ConstraintViolationException` (HTTP 409)
//! * `InvalidInputException` (HTTP 400)
//! * `MasterCannotLeaveOrganizationException` (HTTP 409) — You can't remove a management
//!   account from an organization.
//! * `ServiceException` (HTTP 500)
//! * `TooManyRequestsException` (HTTP 429)
//!
//! For the full text of any one item, ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-organizations-awsorganizationsv20161128/smithy-model/com-amazonaws-organizations-awsorganizationsv20161128.json")
//! ```

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` and `#[smithy(..)]` below expand to invocations of the LOCAL
// declarative `smithy!` macro, which this line is what emits into the module.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-organizations-awsorganizationsv20161128.json");

/// `LeaveOrganization` takes no input: the operation's modelled input is
/// `smithy.api#Unit`. The empty shape still carries a schema, a serializer and a
/// deserializer, because the framework's centralized request walk deserializes and
/// validates every input against `INPUT_SCHEMA` before `handle` runs.
#[smithy_macros::smithy(input = "smithy.api#Unit")]
#[derive(Debug, Clone, Default)]
pub struct LeaveOrganizationInput;

/// `LeaveOrganization`'s modelled output is `smithy.api#Unit`: the answer is an empty
/// body, which is what this empty structure serializes to.
#[derive(Debug, Clone, Default)]
pub struct LeaveOrganizationOutput;

impl LeaveOrganizationOutput {
    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static("smithy.api#Unit", "smithy.api", "Unit"),
        ::aws_smithy_schema::ShapeType::Structure,
        &[],
    );
}

pub static LEAVE_ORGANIZATION_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema =
    &LeaveOrganizationOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for LeaveOrganizationOutput {
    fn serialize_members(
        &self,
        _s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> Result<(), ::aws_smithy_schema::serde::SerdeError> {
        Ok(())
    }
}

// The operation's MODELED errors.
#[smithy_macros::operation_error("com.amazonaws.organizations#LeaveOrganization")]
#[derive(Debug)]
pub enum LeaveOrganizationErrorModeled {
    AccessDeniedException(AccessDeniedException),
    AccountNotFoundException(AccountNotFoundException),
    AWSOrganizationsNotInUseException(AWSOrganizationsNotInUseException),
    ConcurrentModificationException(ConcurrentModificationException),
    ConstraintViolationException(ConstraintViolationException),
    InvalidInputException(InvalidInputException),
    MasterCannotLeaveOrganizationException(MasterCannotLeaveOrganizationException),
    ServiceException(ServiceException),
    TooManyRequestsException(TooManyRequestsException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::leave_organization::LeaveOrganizationError`).
pub type LeaveOrganizationError = crate::scaffolded::Scaffolded<LeaveOrganizationErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel.
impl From<LeaveOrganizationErrorModeled> for LeaveOrganizationError {
    fn from(modeled: LeaveOrganizationErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `LeaveOrganization` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type.
pub struct LeaveOrganization<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> LeaveOrganization<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for LeaveOrganization<Eng>
{
    type Input = LeaveOrganizationInput;
    type Output = LeaveOrganizationOutput;
    type Error = LeaveOrganizationError;

    const NAME: &'static str = "LeaveOrganization";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = LEAVE_ORGANIZATION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = LEAVE_ORGANIZATION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let _ = (&input, ctx);
        let state = crate::state::service_state(&*self.engine)
            .ok_or_else(crate::state::state_unavailable)?;

        let mut store = state.lock();
        match store.caller_membership() {
            // Nothing to leave: the account belongs to no organization.
            crate::state::CallerMembership::NoOrganization => Err(
                LeaveOrganizationErrorModeled::AWSOrganizationsNotInUseException(
                    AWSOrganizationsNotInUseException {
                        message: Some(crate::state::NOT_IN_USE_MESSAGE.to_string()),
                    },
                )
                .into(),
            ),
            // The organization's own management account stays: the way out for it is to
            // delete the organization, which is what this error's own sentence says.
            crate::state::CallerMembership::ManagementAccount => Err(
                LeaveOrganizationErrorModeled::MasterCannotLeaveOrganizationException(
                    MasterCannotLeaveOrganizationException {
                        message: Some(crate::state::MASTER_CANNOT_LEAVE_MESSAGE.to_string()),
                    },
                )
                .into(),
            ),
            // A member account removes itself: "The removed account becomes a standalone
            // account that isn't a member of any organization", which is this store's one
            // definition of belonging to none.
            crate::state::CallerMembership::MemberAccount => {
                store.clear_membership();
                Ok(LeaveOrganizationOutput)
            }
        }
    }
}
