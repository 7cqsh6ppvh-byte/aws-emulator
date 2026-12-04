// SPDX-License-Identifier: CC0-1.0

//! @op DeleteOrganization
//! Dissolves the organization the CALLING account manages, which leaves that account
//! belonging to no organization at all. This is the ONLY file to touch for this
//! operation.
//!
//! Only an organization's management account may delete it ("You can delete an
//! organization only by using credentials from the management account"), so what this is
//! decided from is the caller's membership
//! ([`crate::state::ComAmazonawsOrganizationsAwsorganizationsv20161128State::caller_membership`]),
//! the one place this service answers "is this account in an organization, and does it
//! manage it":
//!
//! * an account that belongs to NO organization has none to delete, which is
//!   `AWSOrganizationsNotInUseException`;
//! * an account that belongs to one ANOTHER account manages may not delete it, which is
//!   the modelled `AccessDeniedException`;
//! * the management account's delete is refused while the organization still holds a
//!   record of its own — a member account other than the management account, or an
//!   organizational unit — which is `OrganizationNotEmptyException` ("you must first
//!   remove all accounts except the management account"), and writes nothing;
//! * otherwise the organization goes, together with everything that hangs off it
//!   ([`crate::state::ComAmazonawsOrganizationsAwsorganizationsv20161128State::clear_membership`]),
//!   so every organization-scoped read answers the standalone arm from then on.
//!
//! HAND-AUTHORED: the scaffold op-stub generator declined to emit a stub for this
//! operation because its input is `smithy.api#Unit`, which it does not type yet (see
//! `src/ops/SKIPPED_STUBS.md`). The input, output, error enum and schemas a generated
//! stub would have carried are therefore written out below, in the same shape as the
//! hand-authored sibling `describe_organization.rs`; `build.rs` picks the operation up
//! from the `@op` line above and wires it into the service's routing table.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request. Reach the
//! store through [`crate::state::service_state`] and read and write it through the guard
//! it hands back.
//!
//! ---
//!
//! # Modeled contract for `DeleteOrganization`
//!
//! Deletes the organization. You can delete an organization only by using credentials
//! from the management account. The organization must be empty of member accounts.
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
//! * `AWSOrganizationsNotInUseException` (HTTP 404) — Your account isn't a member of an
//!   organization.
//! * `ConcurrentModificationException` (HTTP 409)
//! * `ConstraintViolationException` (HTTP 409)
//! * `InvalidInputException` (HTTP 400)
//! * `OrganizationNotEmptyException` (HTTP 409) — The organization isn't empty.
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

/// `DeleteOrganization` takes no input: the operation's modelled input is
/// `smithy.api#Unit`. The empty shape still carries a schema, a serializer and a
/// deserializer, because the framework's centralized request walk deserializes and
/// validates every input against `INPUT_SCHEMA` before `handle` runs.
#[smithy_macros::smithy(input = "smithy.api#Unit")]
#[derive(Debug, Clone, Default)]
pub struct DeleteOrganizationInput;

/// `OrganizationNotEmptyException`, declared here because this is the only operation of
/// the service that answers it, exactly as a generated `<operation>_types` module would
/// have declared it had the generator emitted a stub for this operation.
#[smithy_macros::smithy(shape = "com.amazonaws.organizations#OrganizationNotEmptyException")]
#[derive(Debug, Clone, Default)]
pub struct OrganizationNotEmptyException {
    pub message: Option<String>,
}

/// `DeleteOrganization`'s modelled output is `smithy.api#Unit`: the answer is an empty
/// body, which is what this empty structure serializes to.
#[derive(Debug, Clone, Default)]
pub struct DeleteOrganizationOutput;

impl DeleteOrganizationOutput {
    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static("smithy.api#Unit", "smithy.api", "Unit"),
        ::aws_smithy_schema::ShapeType::Structure,
        &[],
    );
}

pub static DELETE_ORGANIZATION_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema =
    &DeleteOrganizationOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for DeleteOrganizationOutput {
    fn serialize_members(
        &self,
        _s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> Result<(), ::aws_smithy_schema::serde::SerdeError> {
        Ok(())
    }
}

// The operation's MODELED errors.
#[smithy_macros::operation_error("com.amazonaws.organizations#DeleteOrganization")]
#[derive(Debug)]
pub enum DeleteOrganizationErrorModeled {
    AccessDeniedException(AccessDeniedException),
    AWSOrganizationsNotInUseException(AWSOrganizationsNotInUseException),
    ConcurrentModificationException(ConcurrentModificationException),
    ConstraintViolationException(ConstraintViolationException),
    InvalidInputException(InvalidInputException),
    OrganizationNotEmptyException(OrganizationNotEmptyException),
    ServiceException(ServiceException),
    TooManyRequestsException(TooManyRequestsException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::delete_organization::DeleteOrganizationError`).
pub type DeleteOrganizationError = crate::scaffolded::Scaffolded<DeleteOrganizationErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel.
impl From<DeleteOrganizationErrorModeled> for DeleteOrganizationError {
    fn from(modeled: DeleteOrganizationErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `DeleteOrganization` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type.
pub struct DeleteOrganization<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> DeleteOrganization<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for DeleteOrganization<Eng>
{
    type Input = DeleteOrganizationInput;
    type Output = DeleteOrganizationOutput;
    type Error = DeleteOrganizationError;

    const NAME: &'static str = "DeleteOrganization";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = DELETE_ORGANIZATION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = DELETE_ORGANIZATION_OUTPUT_SCHEMA;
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
            // Nothing to delete: the account belongs to no organization.
            crate::state::CallerMembership::NoOrganization => Err(
                DeleteOrganizationErrorModeled::AWSOrganizationsNotInUseException(
                    AWSOrganizationsNotInUseException {
                        message: Some(crate::state::NOT_IN_USE_MESSAGE.to_string()),
                    },
                )
                .into(),
            ),
            // A member account belongs to an organization it does not manage, and only
            // the management account's credentials may delete one.
            crate::state::CallerMembership::MemberAccount => {
                Err(DeleteOrganizationErrorModeled::AccessDeniedException(
                    AccessDeniedException {
                        message: Some(crate::state::ACCESS_DENIED_MESSAGE.to_string()),
                    },
                )
                .into())
            }
            crate::state::CallerMembership::ManagementAccount => {
                // "The organization must be empty of member accounts": what the
                // organization still holds has to be removed through its own operations
                // first, so this refusal writes nothing.
                if store.organization_holds_more_than_the_management_account() {
                    return Err(
                        DeleteOrganizationErrorModeled::OrganizationNotEmptyException(
                            OrganizationNotEmptyException {
                                message: Some(
                                    crate::state::ORGANIZATION_NOT_EMPTY_MESSAGE.to_string(),
                                ),
                            },
                        )
                        .into(),
                    );
                }
                // The organization goes, and with it the membership of the account that
                // managed it: past this the account belongs to none.
                store.clear_membership();
                Ok(DeleteOrganizationOutput)
            }
        }
    }
}
