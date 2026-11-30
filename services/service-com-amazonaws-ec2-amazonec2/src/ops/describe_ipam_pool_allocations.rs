// SPDX-License-Identifier: CC0-1.0

//! @op DescribeIpamPoolAllocations
//!
//! Reports the IPAM pool allocations the ACCOUNT holds — "you can describe all allocations
//! owned by you ACROSS ALL POOLS, or you can describe specific allocations by ID" — out of the
//! one allocation store `AllocateIpamPoolCidr` writes, a provision to a pool within another
//! adds to and a resource created out of a pool holds a row of
//! ([`crate::state::ComAmazonawsEc2Amazonec2State::ipam_pool_allocations`]). So this read, the
//! per-pool `GetIpamPoolAllocations` and the allocate itself cannot disagree about one range.
//!
//! The one thing that tells this read from `GetIpamPoolAllocations`: "this action returns only
//! allocations directly owned by you", while the other reports "all allocations in a pool you
//! own or that has been shared with you, INCLUDING ALLOCATIONS OWNED BY OTHER ACCOUNTS" — so
//! this one is narrowed to the allocations whose owner is the caller
//! ([`crate::state::ipam_pool_allocation_is_owned_by_caller`]), and takes no pool id at all.
//!
//! A pure REPORT: nothing is written beyond the clock-owed moves
//! ([`crate::state::ComAmazonawsEc2Amazonec2State::materialize_due_transitions`]), which were
//! due at their own instant whether or not anybody called.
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
//! # Modeled contract for `DescribeIpamPoolAllocations`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json")
//! ```
//!
//! Describes IPAM pool allocations. You can describe all allocations owned by you across
//! all pools, or you can describe specific allocations by ID. If you specify
//! IpamPoolAllocationIds, the results include only the specified allocations. If you do not
//! specify IpamPoolAllocationIds, the results include all allocations owned by you. You can
//! use Filters to narrow the results. This action returns only allocations directly owned
//! by you. To view all allocations in a pool you own or that has been shared with you,
//! including allocations owned by other accounts, use GetIpamPoolAllocations.
//!
//! ## Input
//!
//! * `DryRun` (Boolean) — A check for whether you have the required permissions for the
//!   action without actually making the request and provides an error response. If you have
//!   the required permissions, the error response is DryRunOperation. Otherwise, it is
//!   UnauthorizedOperation.
//! * `Filters` (FilterList) — One or more filters for the request. For more information about
//!   filtering, see Filtering CLI output.
//! * `IpamPoolAllocationIds` (ValueStringList) — The IDs of the IPAM pool allocations you
//!   want to describe.
//! * `MaxResults` (DescribeIpamPoolAllocationsMaxResults, range 1000..100000) — The maximum
//!   number of items to return for this request. To get the next page of items, make another
//!   request with the token returned in the output. For more information, see Pagination.
//! * `NextToken` (NextToken) — The token for the next page of results.
//!
//! ## Output
//!
//! * `IpamPoolAllocations` (IpamPoolAllocationSet) — Information about the IPAM pool
//!   allocations.
//! * `NextToken` (NextToken) — The token to use to retrieve the next page of results. This
//!   value is null when there are no more results to return.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `DescribeIpamPoolAllocationsError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-ec2-amazonec2.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `DescribeIpamPoolAllocationsError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.ec2#DescribeIpamPoolAllocations")]
#[derive(Debug)]
pub enum DescribeIpamPoolAllocationsErrorModeled {
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::describe_ipam_pool_allocations::DescribeIpamPoolAllocationsError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type DescribeIpamPoolAllocationsError = crate::scaffolded::Scaffolded<DescribeIpamPoolAllocationsErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<DescribeIpamPoolAllocationsErrorModeled> for DescribeIpamPoolAllocationsError {
    fn from(modeled: DescribeIpamPoolAllocationsErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `DescribeIpamPoolAllocations` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct DescribeIpamPoolAllocations<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> DescribeIpamPoolAllocations<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for DescribeIpamPoolAllocations<Eng>
{
    type Input = DescribeIpamPoolAllocationsInput;
    type Output = DescribeIpamPoolAllocationsOutput;
    type Error = DescribeIpamPoolAllocationsError;

    const NAME: &'static str = "DescribeIpamPoolAllocations";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::DESCRIBE_IPAM_POOL_ALLOCATIONS_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::DESCRIBE_IPAM_POOL_ALLOCATIONS_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        use crate::state::{
            CompiledFilter, IPAM_POOL_ALLOCATION_FILTERS, MAX_FILTER_MATCH_STEPS,
            MAX_FILTER_VALUE_BYTES, MAX_FILTER_VALUES, MAX_FILTERS, MAX_PAGE_SIZE,
            MAX_RESOURCE_IDS, MatchBudget,
        };

        // `ctx` carries request metadata only; this operation reads none of it — an allocation
        // reports the Region it was made in (`IpamPoolAllocation$ResourceRegion`), which comes
        // from the pool it came out of, so the store is not per-Region. The store is reached
        // through the engine held on `self`.
        let _ = ctx;

        // "The token for the next page of results" (`$NextToken`) — anything else is refused
        // rather than read as a position, and it is refused before any other member is looked
        // at, so whether a bogus token is caught never depends on the rest of the request.
        let start_at = match input.next_token.as_deref() {
            None => None,
            Some(token) => Some(
                crate::state::decode_page_token(token)
                    .ok_or_else(crate::state::invalid_pagination_token)?,
            ),
        };

        // "The IDs of the IPAM pool allocations you want to describe"
        // (`$IpamPoolAllocationIds`) is a plain `ValueStringList` with no modelled `@length`,
        // and every id named is looked up, so the count is capped the way every other describe
        // in this crate caps its own id list — before any work proportional to it.
        let requested: &[String] = input.ipam_pool_allocation_ids.as_deref().unwrap_or_default();
        if requested.len() > MAX_RESOURCE_IDS {
            return Err(crate::state::invalid_parameter_value(format!(
                "The request names {} IPAM pool allocation ids, above the maximum of \
                 {MAX_RESOURCE_IDS}",
                requested.len()
            )));
        }

        // Matching cost is filters x values x held values x stored allocations and the model
        // bounds none of them (`Filters` is a plain `FilterList`), so the request-controlled
        // factors are capped here, before any work proportional to them is done — and their
        // PRODUCT is charged to one [`MatchBudget`] below.
        let filters: &[Filter] = input.filters.as_deref().unwrap_or_default();
        if filters.len() > MAX_FILTERS {
            return Err(crate::state::invalid_parameter_value(format!(
                "The request carries {} filters, above the maximum of {MAX_FILTERS}",
                filters.len()
            )));
        }
        let mut selectors: Vec<CompiledFilter> = Vec::with_capacity(filters.len());
        for filter in filters {
            let name = filter.name.as_deref().unwrap_or_default();
            // A filter name this operation does not resolve is refused whether or not any
            // allocation would have matched it, so an unsupported filter can never read as "no
            // results". The catalog is the store's own, so this read and the per-pool one
            // resolve exactly the same names.
            if !IPAM_POOL_ALLOCATION_FILTERS.contains(&name) {
                return Err(crate::state::invalid_parameter_value(format!(
                    "The filter '{name}' is invalid"
                )));
            }
            let values = filter.values.as_deref().unwrap_or_default();
            if values.len() > MAX_FILTER_VALUES {
                return Err(crate::state::invalid_parameter_value(format!(
                    "The filter '{name}' carries {} values, above the maximum of \
                     {MAX_FILTER_VALUES}",
                    values.len()
                )));
            }
            // A capped NUMBER of comparisons is not capped WORK: the matcher's cost is the
            // product of the pattern's length and the value's, so each value's size is
            // bounded too, before any matching runs under the lock.
            if let Some(oversize) = values
                .iter()
                .find(|value| value.len() > MAX_FILTER_VALUE_BYTES)
            {
                return Err(crate::state::invalid_parameter_value(format!(
                    "A value of the filter '{name}' carries {} bytes, above the maximum of \
                     {MAX_FILTER_VALUE_BYTES}",
                    oversize.len()
                )));
            }
            selectors.push(CompiledFilter::new(name.to_string(), values.to_vec()));
        }

        // The FORM of every id the request names, before anything is resolved: "not an
        // allocation id at all" is a fact about the request, so it is answered `.Malformed`
        // ahead of the DryRun arm below and never as an allocation that does not exist — the
        // two-step order (syntax, then existence) every id this crate resolves is held to,
        // through the crate's one reading of this id's form.
        for allocation_id in requested {
            crate::state::require_well_formed_ipam_pool_allocation_id(allocation_id)?;
        }

        // "A check for whether you have the required permissions for the action without
        // actually making the request" (`$DryRun`). Every caller of this emulator is
        // permitted, so a dry run reports that outcome and reads nothing. It sits AFTER every
        // parameter has been validated: the flag asks whether the request WOULD have
        // succeeded.
        if input.dry_run.unwrap_or(false) {
            return Err(crate::state::dry_run_operation());
        }

        let state = crate::state::require_service_state(&*self.engine)?;
        let mut store = state.lock();
        // The clock-owed moves this read is allowed to apply — the same call every other IPAM
        // read makes: a pool whose `create-complete` move has fallen due is already in that
        // state, and a cascading delete that has fallen due has already taken the allocations
        // of the pools it removed, whether or not anybody called, so applying them here changes
        // nothing a later caller would not have seen anyway.
        store.materialize_due_transitions();

        // An id that names no allocation of the account is an error, not an absent row — which
        // is what lets a client tell a dangling reference from an allocation that was released.
        // The request's OWN list decides which refusal is answered, so the id it names is the
        // first one the caller asked for that could not be resolved rather than whichever sorts
        // first. An allocation owned by another account is not one this action reports, so it
        // is as unresolvable here as one the store does not hold.
        let wanted_ids: ::std::collections::BTreeSet<&str> =
            requested.iter().map(String::as_str).collect();
        if let Some(unknown) = requested.iter().find(|allocation_id| {
            store
                .ipam_pool_allocations
                .get(allocation_id.as_str())
                .is_none_or(|record| {
                    !crate::state::ipam_pool_allocation_is_owned_by_caller(&record.view)
                })
        }) {
            return Err(crate::state::id_not_found(
                crate::state::INVALID_IPAM_POOL_ALLOCATION_ID_NOT_FOUND,
                crate::state::IPAM_POOL_ALLOCATION_ID_KIND,
                unknown,
            ));
        }

        // Every allocation the account holds, across every pool, narrowed to the ids named
        // ("if you specify IpamPoolAllocationIds, the results include only the specified
        // allocations") and to every filter then holding ("if you specify multiple filters, the
        // filters are joined with an AND" — `Filter`). Every comparison is charged to ONE
        // budget, so the PRODUCT of stored allocations, filters, values and value length is
        // bounded however the caller combines them — which is also what bounds how long this
        // holds the state lock.
        let mut budget = MatchBudget::new(MAX_FILTER_MATCH_STEPS);
        let mut selected: Vec<IpamPoolAllocation> = Vec::new();
        for record in store.ipam_pool_allocations.values() {
            if budget.exhausted() {
                break;
            }
            // "This action returns only allocations directly owned by you": one the account
            // does not own is reported by `GetIpamPoolAllocations` and not here.
            if !crate::state::ipam_pool_allocation_is_owned_by_caller(&record.view) {
                continue;
            }
            if !wanted_ids.is_empty()
                && !record
                    .view
                    .ipam_pool_allocation_id
                    .as_deref()
                    .is_some_and(|id| wanted_ids.contains(id))
            {
                continue;
            }
            if crate::state::matches_every_filter(&selectors, &mut budget, &|name| {
                crate::state::ipam_pool_allocation_filter_values(&record.view, name)
            }) {
                selected.push(record.view.clone());
            }
        }
        // A spent budget means the answer is INCOMPLETE, which is not something to report as a
        // result: the request asked for more filtering than one call will do, and is told so
        // rather than given a silently truncated page.
        if budget.exhausted() {
            return Err(crate::scaffolded::Scaffolded::request_limit_exceeded(
                format!(
                    "The request's filters would take more than {MAX_FILTER_MATCH_STEPS} \
                     comparisons to evaluate; narrow them or page with MaxResults"
                ),
            ));
        }

        // Page in `IpamPoolAllocationId` order, which the cursor below names a position in. The
        // store is an ordered map, so its iteration order already satisfies this sort; doing it
        // here establishes the invariant the cursor depends on at the point of use rather than
        // inheriting it from the container `crate::state` happens to hold.
        selected.sort_by(|left, right| {
            left.ipam_pool_allocation_id
                .cmp(&right.ipam_pool_allocation_id)
        });
        let from = match start_at.as_deref() {
            None => 0,
            Some(cursor) => selected.partition_point(|allocation| {
                allocation
                    .ipam_pool_allocation_id
                    .as_deref()
                    .unwrap_or_default()
                    < cursor
            }),
        };
        let page = selected.get(from..).unwrap_or_default();

        // "The maximum number of items to return for this request" (`$MaxResults`). A request
        // that names none gets the largest page this service serves, which is also the ceiling
        // a larger `MaxResults` is held to. The model's `range 1000..100000` has already
        // refused anything outside it.
        let limit = input
            .max_results
            .and_then(|max_results| usize::try_from(max_results).ok())
            .unwrap_or(MAX_PAGE_SIZE)
            .min(MAX_PAGE_SIZE);

        // "This value is null when there are no more results to return" (`$NextToken`): a token
        // only when an allocation follows this page.
        let next_token = page
            .get(limit)
            .and_then(|allocation| allocation.ipam_pool_allocation_id.as_deref())
            .map(crate::state::encode_page_token);

        Ok(DescribeIpamPoolAllocationsOutput {
            ipam_pool_allocations: Some(page.iter().take(limit).cloned().collect()),
            next_token,
        })
    }
}
