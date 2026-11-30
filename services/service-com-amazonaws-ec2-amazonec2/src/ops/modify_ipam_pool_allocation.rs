// SPDX-License-Identifier: CC0-1.0

//! @op ModifyIpamPoolAllocation
//!
//! Rewrites the DESCRIPTION one IPAM pool allocation carries, and answers the allocation as
//! the store then holds it: the text a later `GetIpamPoolAllocations` of the pool reports.
//!
//! "Modifies the description of an IPAM pool allocation" (`ModifyIpamPoolAllocation`) is the
//! whole of what this call changes — the range the allocation assigns, the pool it came out of
//! and the resource holding it are facts of the allocation's making, and the model gives this
//! request no member for any of them
//! (`smithy_query(query="operation",operation="ModifyIpamPoolAllocation")` carries the
//! allocation's id, the dry-run flag and the new text).
//!
//! The description the request names REPLACES the stored one: "if you submit a null value, the
//! description is removed from the allocation"
//! (`ModifyIpamPoolAllocationRequest$Description`), so a request naming none leaves the
//! allocation carrying none rather than keeping the text the call before it set — the one way
//! this member differs from the description of an IPAM pool or a scope, whose modifications
//! leave a member the request did not carry as it stood.
//!
//! ## The wording of the refusals here
//!
//! The model declares no error shape for this operation (ec2Query reports a fault through the
//! generic envelope), so the refusals are the ones every resource of this crate shares: the
//! malformed-id and not-found templates for the one id this request names, and the dry-run
//! answer. An allocation is named by its id ALONE here, so "the account holds no allocation
//! under this id" is the only way to miss one.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request. The store is
//! reached through [`crate::state::require_service_state`], the way every handler beside this
//! one reaches it.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `ModifyIpamPoolAllocation`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json")
//! ```
//!
//! Modifies the description of an IPAM pool allocation. For more information, see Modify an
//! IPAM pool allocation in the Amazon VPC IPAM User Guide.
//!
//! ## Input
//!
//! * `Description` (String) — The new description for the IPAM pool allocation. If you submit
//!   a null value, the description is removed from the allocation.
//! * `DryRun` (Boolean) — A check for whether you have the required permissions for the
//!   action without actually making the request and provides an error response. If you have
//!   the required permissions, the error response is DryRunOperation. Otherwise, it is
//!   UnauthorizedOperation.
//! * `IpamPoolAllocationId` (IpamPoolAllocationId) **required** — The ID of the IPAM pool
//!   allocation you want to modify.
//!
//! ## Output
//!
//! * `IpamPoolAllocation` (IpamPoolAllocation) — The modified IPAM pool allocation.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `ModifyIpamPoolAllocationError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-ec2-amazonec2.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `ModifyIpamPoolAllocationError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.ec2#ModifyIpamPoolAllocation")]
#[derive(Debug)]
pub enum ModifyIpamPoolAllocationErrorModeled {
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::modify_ipam_pool_allocation::ModifyIpamPoolAllocationError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type ModifyIpamPoolAllocationError = crate::scaffolded::Scaffolded<ModifyIpamPoolAllocationErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<ModifyIpamPoolAllocationErrorModeled> for ModifyIpamPoolAllocationError {
    fn from(modeled: ModifyIpamPoolAllocationErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `ModifyIpamPoolAllocation` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct ModifyIpamPoolAllocation<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> ModifyIpamPoolAllocation<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for ModifyIpamPoolAllocation<Eng>
{
    type Input = ModifyIpamPoolAllocationInput;
    type Output = ModifyIpamPoolAllocationOutput;
    type Error = ModifyIpamPoolAllocationError;

    const NAME: &'static str = "ModifyIpamPoolAllocation";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::MODIFY_IPAM_POOL_ALLOCATION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::MODIFY_IPAM_POOL_ALLOCATION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        use crate::state;

        // `ctx` carries request metadata only; this operation reads none of it — an allocation
        // belongs to the pool it came out of, which carries its own locale, and a description
        // cannot move it. The store is reached through the engine held on `self`.
        let _ = ctx;

        // The request's own FORM first, before anything is resolved and before the DryRun arm
        // below: "not an allocation id at all" is a fact about the request, so it is answered
        // `.Malformed` rather than as an allocation that does not exist — the order every
        // resource of this crate asks the two questions in.
        let allocation_id = input.ipam_pool_allocation_id.as_str();
        state::require_well_formed_ipam_pool_allocation_id(allocation_id)?;

        // "The new description for the IPAM pool allocation. If you submit a null value, the
        // description is removed from the allocation" (`$Description`): the text the request
        // names is what the allocation then carries, and a request naming none — or naming
        // empty text, which is no description either, the reading
        // `crate::ops::modify_client_vpn_endpoint` has of the same member — leaves it with
        // none at all.
        let description = input
            .description
            .as_deref()
            .filter(|description| !description.is_empty())
            .map(str::to_string);

        let state_handle = state::require_service_state(&*self.engine)?;
        let mut store = state_handle.lock();
        // The clock first, the way every other state-touching handler in this crate starts:
        // this modification is applied to the store as it ACTUALLY stands — an allocation
        // whose pool's deletion has already settled is GONE, and that move was owed at this
        // instant whether or not anybody called.
        store.materialize_due_transitions();

        // "The ID of the IPAM pool allocation you want to modify" (`$IpamPoolAllocationId`):
        // an id this account holds no allocation for has nothing to modify, which is this
        // resource's own `NotFound` refusal — the same one the read of a pool's allocations
        // and the release of one answer, through the one constructor of that sentence.
        let current = store
            .ipam_pool_allocation_by_id(allocation_id)
            .map(|record| record.view.clone())
            .ok_or_else(|| {
                state::id_not_found(
                    state::INVALID_IPAM_POOL_ALLOCATION_ID_NOT_FOUND,
                    state::IPAM_POOL_ALLOCATION_ID_KIND,
                    allocation_id,
                )
            })?;

        // The caller-chosen bytes this modification would leave the store holding, by the ONE
        // definition of that charge, so the figure checked here is exactly the one the write
        // charges. The budget is asked about the NET change: this call stores no further
        // allocation, so the allocation ceiling cannot bound it, while the description it sets
        // is caller-chosen text the store keeps.
        let refund = state::ipam_pool_allocation_modifiable_bytes(&current);
        let charge = description.as_deref().unwrap_or_default().len();
        if store.would_exceed_stored_bytes_after_refund(charge, refund) {
            return Err(state::resource_limit_exceeded(format!(
                "This emulator holds {held} of at most {max} bytes of caller-supplied data, \
                 so it cannot store this modification's {charge} bytes",
                held = store.stored_bytes(),
                max = state::MAX_STORED_BYTES,
            )));
        }

        // Every parameter has been read and the allocation resolved, and nothing has been
        // written yet: "a check for whether you have the required permissions for the action
        // without actually making the request" (`$DryRun`), so a request that WOULD have
        // worked stops here and one that would have been refused was refused above with its
        // own reason — the place `crate::ops::modify_ipam_scope` answers the same question in.
        // Every caller of this emulator is permitted.
        if input.dry_run.unwrap_or(false) {
            return Err(state::dry_run_operation());
        }

        // Written through the store's ONE writer of a modified allocation, and answered as the
        // store now holds it, so "the modified IPAM pool allocation" (`$IpamPoolAllocation`)
        // is what a later `GetIpamPoolAllocations` of its pool reports.
        let Some(ipam_pool_allocation) =
            store.set_ipam_pool_allocation_description(allocation_id, description)
        else {
            // Unreachable: the allocation was resolved above and the store is locked
            // throughout.
            return Err(state::internal_error(format!(
                "the IPAM pool allocation '{allocation_id}' could not be read back after its \
                 modification"
            )));
        };
        Ok(ModifyIpamPoolAllocationOutput {
            ipam_pool_allocation: Some(ipam_pool_allocation),
        })
    }
}
