// SPDX-License-Identifier: CC0-1.0

//! @op ListPlansInRegion
//!
//! The Region-scoped listing of this account's plans: the projection
//! [`crate::ops::list_plans`] reports, narrowed to the plans AVAILABLE in the Region the
//! caller reached — taken from the request's SigV4 credential scope by
//! [`crate::state::request_region`], since the input names no Region.
//!
//! A plan is available in a Region when its own `regions` names that Region (a plan
//! carries exactly two, `RegionList` `@length(min: 2, max: 2)`), which is the same reading
//! of availability the Region-scoped reads of a single plan take
//! ([`crate::state::StoredPlan::is_available_in_region`]). Both listings page through
//! [`crate::state::ComAmazonawsArcregionswitchArcregionswitchState::page_of_plans`], so a
//! created plan appears here, an updated one is reported as it now stands and a deleted
//! one is gone: the page comes from the store.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request. Reach the
//! store through [`crate::state::service_state`] and read it through the guard it hands
//! back. `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only
//! — which is where the Region comes from; the engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `ListPlansInRegion`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-arcregionswitch-arcregionswitch/smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json")
//! ```
//!
//! Lists all Region switch plans in your Amazon Web Services account that are available in
//! the current Amazon Web Services Region.
//!
//! ## Input
//!
//! * `maxResults` (MaxResults, range 1..100) — The number of objects that you want to return
//!   with this call.
//! * `nextToken` (NextToken, len 1..2048) — Specifies that you want to receive the next page
//!   of results. Valid only if you received a nextToken response in the previous request. If
//!   you did, it indicates that more output is available. Set this parameter to the value
//!   provided by the previous call's nextToken response to request the next page of results.
//!
//! ## Output
//!
//! * `nextToken` (NextToken, len 1..2048) — Specifies that you want to receive the next page
//!   of results. Valid only if you received a nextToken response in the previous request. If
//!   you did, it indicates that more output is available. Set this parameter to the value
//!   provided by the previous call's nextToken response to request the next page of results.
//! * `plans` (PlanList) — The plans that were requested.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You do not have sufficient access to perform this
//!   action. HTTP Status Code: 403

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `ListPlansInRegionError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `ListPlansInRegionError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
// `InternalServerException` — a shape the SERVICE models, which this operation does not
// list — is widened in through `extra_errors`, so an unreachable shared store has a
// modelled server failure to answer with.
#[smithy_macros::operation_error(
    "com.amazonaws.arcregionswitch#ListPlansInRegion",
    extra_errors = ["InternalServerException"]
)]
#[derive(Debug)]
pub enum ListPlansInRegionErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::list_plans_in_region::ListPlansInRegionError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type ListPlansInRegionError = crate::scaffolded::Scaffolded<ListPlansInRegionErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<ListPlansInRegionErrorModeled> for ListPlansInRegionError {
    fn from(modeled: ListPlansInRegionErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `ListPlansInRegion` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct ListPlansInRegion<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> ListPlansInRegion<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for ListPlansInRegion<Eng>
{
    type Input = ListPlansInRegionInput;
    type Output = ListPlansInRegionOutput;
    type Error = ListPlansInRegionError;

    const NAME: &'static str = "ListPlansInRegion";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_PLANS_IN_REGION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_PLANS_IN_REGION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // IAM decides before any plan is looked at, so a caller no identity-based policy
        // allows is told only that it is not authorized. This listing addresses no
        // resource of its own, so it is judged against the resource IAM writes for such a
        // request.
        crate::service::authorization::authorize(
            &*self.engine,
            ctx,
            Self::NAME,
            crate::service::authorization::ANY_RESOURCE,
        )
        .map_err(ListPlansInRegionErrorModeled::AccessDeniedException)?;
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(ListPlansInRegionErrorModeled::InternalServerException(
                InternalServerException {
                    message: "the Region switch plan store is unavailable".to_string(),
                },
            )
            .into());
        };

        // The Region this call reports from. The input names no Region, so it is the one
        // the request is scoped to — the Region whose endpoint the caller reached.
        let region = crate::state::request_region(ctx);

        // `maxResults` is constrained `@range(1..100)`; an absent one asks for as many as
        // that range allows.
        let page_size = crate::state::page_size(input.max_results);

        // The token is the ARN the next page resumes from, so paging stays correct even
        // when a plan is created or deleted between pages.
        let from = match input.next_token {
            Some(token) => ::std::ops::Bound::Included(token),
            None => ::std::ops::Bound::Unbounded,
        };

        // `@readonly`: the only write is `settle`, which materialises the state changes the
        // clock already made due — owed at the same instant whether or not anybody called.
        // Every handler settles, so no two readers disagree about the current state.
        let now = ::std::time::SystemTime::now();
        crate::state::settle_due(&state, ctx.callback(), now).await;
        let (plans, next_token) = state
            .lock()
            .page_of_plans(from, page_size, |record| record.is_available_in_region(&region));

        Ok(ListPlansInRegionOutput {
            plans: Some(plans),
            next_token,
        })
    }
}
