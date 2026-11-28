// SPDX-License-Identifier: CC0-1.0

//! @op UpdateVpcOrigin
//!
//! "Update an Amazon CloudFront VPC origin in your account": a CONDITIONAL replacement of the
//! one document a VPC origin carries. The request states the VPC origin's id, the version it
//! was read at and a whole `VpcOriginEndpointConfig`, and the call either replaces the stored
//! configuration with the submitted one — versioning the record and sending it back through
//! the edge locations — or refuses and leaves the record exactly as it was.
//!
//! Every refusal and every write is shared with the rest of this service's VPC origin
//! surface: the identifier is read with the split `GetVpcOrigin` and `DeleteVpcOrigin` read
//! theirs with, the precondition with the one `If-Match` walk
//! ([`crate::state::check_if_match`]), the submitted document with the one endpoint
//! configuration walk the create validates with
//! ([`crate::state::vpc_origin_endpoint_config_validation`]), and the write through
//! `apply_vpc_origin_update`, so a create and a later update cannot disagree about which
//! configurations this service stores.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `UpdateVpcOrigin`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json")
//! ```
//!
//! Update an Amazon CloudFront VPC origin in your account.
//!
//! ## Input
//!
//! * `Id` (string) **required** — The VPC origin ID.
//! * `IfMatch` (string) **required** — The VPC origin to update, if a match occurs.
//! * `VpcOriginEndpointConfig` (VpcOriginEndpointConfig) **required** — The VPC origin
//!   endpoint configuration.
//!
//! ## Output
//!
//! * `ETag` (string) — The VPC origin ETag.
//! * `VpcOrigin` (VpcOrigin) — The VPC origin.
//!
//! ## Errors
//!
//! * `AccessDenied` (HTTP 403) — Access denied.
//! * `CannotUpdateEntityWhileInUse` (HTTP 409) — The entity cannot be updated while it is in
//!   use.
//! * `EntityAlreadyExists` (HTTP 409) — The entity already exists. You must provide a unique
//!   entity.
//! * `EntityLimitExceeded` (HTTP 400) — The entity limit has been exceeded.
//! * `EntityNotFound` (HTTP 404) — The entity was not found.
//! * `IllegalUpdate` (HTTP 400) — The update contains modifications that are not allowed.
//! * `InconsistentQuantities` (HTTP 400) — The value of Quantity and the size of Items don't
//!   match.
//! * `InvalidArgument` (HTTP 400) — An argument is invalid.
//! * `InvalidIfMatchVersion` (HTTP 400) — The If-Match version is missing or not valid.
//! * `PreconditionFailed` (HTTP 412) — The precondition in one or more of the request fields
//!   evaluated to false.
//! * `UnsupportedOperation` (HTTP 400) — This operation is not supported in this Amazon Web
//!   Services Region.

#[allow(unused_imports)]
use super::types::*;

use std::time::SystemTime;

use crate::state::IfMatch;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `UpdateVpcOriginError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `UpdateVpcOriginError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.cloudfront#UpdateVpcOrigin")]
#[derive(Debug)]
pub enum UpdateVpcOriginErrorModeled {
    AccessDenied(AccessDenied),
    CannotUpdateEntityWhileInUse(CannotUpdateEntityWhileInUse),
    EntityAlreadyExists(EntityAlreadyExists),
    EntityLimitExceeded(EntityLimitExceeded),
    EntityNotFound(EntityNotFound),
    IllegalUpdate(IllegalUpdate),
    InconsistentQuantities(InconsistentQuantities),
    InvalidArgument(InvalidArgument),
    InvalidIfMatchVersion(InvalidIfMatchVersion),
    PreconditionFailed(PreconditionFailed),
    UnsupportedOperation(UnsupportedOperation),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::update_vpc_origin::UpdateVpcOriginError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type UpdateVpcOriginError = crate::scaffolded::Scaffolded<UpdateVpcOriginErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<UpdateVpcOriginErrorModeled> for UpdateVpcOriginError {
    fn from(modeled: UpdateVpcOriginErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `UpdateVpcOrigin` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct UpdateVpcOrigin<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> UpdateVpcOrigin<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for UpdateVpcOrigin<Eng>
{
    type Input = UpdateVpcOriginInput;
    type Output = UpdateVpcOriginOutput;
    type Error = UpdateVpcOriginError;

    const NAME: &'static str = "UpdateVpcOrigin";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::UPDATE_VPC_ORIGIN_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::UPDATE_VPC_ORIGIN_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 202u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(crate::state::store_unavailable());
        };
        let _ = ctx;

        // "The VPC origin ID": whether the value is an identifier CloudFront writes a VPC
        // origin under is a property of the REQUEST alone, so it is read before the store is
        // consulted — the same split `GetVpcOrigin` and `DeleteVpcOrigin` read this member
        // with, so no two operations addressed by this identifier can disagree about which
        // values name a VPC origin that is merely absent.
        if !crate::state::is_vpc_origin_id(&input.id) {
            return Err(UpdateVpcOriginErrorModeled::InvalidArgument(
                crate::state::invalid_id_format("Id"),
            )
            .into());
        }

        let config = input.vpc_origin_endpoint_config;
        let now = SystemTime::now();
        let mut store = state.lock();
        // Materialise whatever the clock already owes this service's state before the call
        // reads it, so the version this precondition is evaluated against is the one a read at
        // this instant reports.
        store.settle(now);

        // The VPC origin being updated is resolved first: every refusal below is about the
        // record this id names, and nothing is written for an id the store holds nothing
        // under. A readable id no stored VPC origin answers to is the entity this operation
        // reports it cannot find.
        let Some(current_etag) = store.vpc_origin(&input.id).map(|stored| stored.etag.clone())
        else {
            return Err(UpdateVpcOriginErrorModeled::EntityNotFound(
                crate::state::vpc_origin_not_found(),
            )
            .into());
        };

        // The precondition is evaluated next, the way HTTP evaluates one, so a caller holding
        // a version that is no longer current is told that before anything about the document
        // it submitted. A value that is no version token at all is "the If-Match version is
        // missing or not valid", and a well-formed token that is not the stored one is a
        // failed precondition — the one split every conditional write of this service runs
        // ([`crate::state::check_if_match`]). The member is `@required`, so a request stating
        // no `If-Match` is refused at the request boundary.
        match crate::state::check_if_match(&current_etag, Some(input.if_match.as_str())) {
            IfMatch::Current => {}
            IfMatch::Invalid => {
                return Err(UpdateVpcOriginErrorModeled::InvalidIfMatchVersion(
                    crate::state::invalid_if_match_version(),
                )
                .into());
            }
            IfMatch::Stale => {
                return Err(UpdateVpcOriginErrorModeled::PreconditionFailed(
                    crate::state::precondition_failed(),
                )
                .into());
            }
        }

        // Every CloudFront list travels in a wrapper stating its own length beside the list
        // itself, and the service refuses a request where the two disagree — the one rule this
        // service applies to every configuration it stores, so the configuration an update
        // submits is judged by it exactly as the one a create submits is.
        if let Some(message) = crate::state::vpc_origin_endpoint_config_quantity_mismatch(&config)
        {
            return Err(UpdateVpcOriginErrorModeled::InconsistentQuantities(
                InconsistentQuantities {
                    message: Some(message),
                },
            )
            .into());
        }

        // The submitted configuration's own members are read with this service's ONE endpoint
        // configuration walk: the `Arn` NAMES the resource in the VPC this origin fronts, so a
        // value that names no such resource is refused on that member by its PATH in the
        // request, and the two ports are read with the one rule this service states for the
        // ports an origin is reached on. A configuration the create would not store is not one
        // an update stores either.
        if let Some(refusal) = crate::state::vpc_origin_endpoint_config_validation(&config) {
            return Err(UpdateVpcOriginErrorModeled::InvalidArgument(refusal).into());
        }

        // `VpcOriginEndpointConfig$Name` is the name the account knows the origin by, and a
        // name identifies ONE VPC origin of the account — which is why a create naming one the
        // account already holds is refused with this same conflict code. So a name ANOTHER
        // stored VPC origin holds cannot be moved onto this one, and both are left untouched;
        // the VPC origin keeping the name it already holds conflicts with nothing. The refusal
        // states the CONDITION and echoes no part of the request.
        if store
            .vpc_origin_named_other_than(&config.name, &input.id)
            .is_some()
        {
            return Err(UpdateVpcOriginErrorModeled::EntityAlreadyExists(
                crate::state::vpc_origin_already_exists(),
            )
            .into());
        }

        // Defensive: the id was confirmed present above under this same lock, so the write
        // cannot miss. The `None` arm is the modelled 404 rather than a panic, and the id
        // addressed a VPC origin a moment ago, so it carries the absent-VPC-origin sentence.
        let Some(stored) = store.apply_vpc_origin_update(&input.id, config, now) else {
            return Err(UpdateVpcOriginErrorModeled::EntityNotFound(
                crate::state::vpc_origin_not_found(),
            )
            .into());
        };

        Ok(UpdateVpcOriginOutput {
            // "The VPC origin" — the record as it now stands, read back from the store, so
            // this answer and every later read are the same document.
            vpc_origin: Some(stored.to_vpc_origin()),
            // "The VPC origin ETag" — the freshly minted token, so the version this caller
            // just replaced no longer satisfies an `If-Match`.
            e_tag: Some(stored.etag.clone()),
        })
    }
}
