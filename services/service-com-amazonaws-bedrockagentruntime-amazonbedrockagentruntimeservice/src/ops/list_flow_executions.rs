// SPDX-License-Identifier: CC0-1.0

//! @op ListFlowExecutions
//!
//! `GET /flows/{flowIdentifier}/executions -> 200`. Lists the executions of a flow this
//! plane has started, newest page first by the order they were started in.
//!
//! ## What is real here
//!
//! An EXECUTION is this plane's own resource (`crate::state::flow_execution`), so this
//! listing reports exactly what the starts of that flow wrote and the status each run has
//! come to: the status the clock owes is materialised before the page is composed, so a run
//! whose span has passed is listed in the status it finished in and never still `Running`.
//!
//! The FLOW the path addresses is not this plane's, so whether it exists is read in the plane
//! that owns it (`crate::state::flow_invocation::resolve_execution_scope`) before the
//! execution index is read at all: an index of a flow's executions exists only for a flow
//! that exists, so the empty page this listing serves means "this flow has started nothing"
//! and a flow nothing created is the modelled `ResourceNotFoundException` instead.
//!
//! `flowAliasIdentifier` is modelled as a query member rather than a label, so it NARROWS
//! the listing: a request naming an alias lists the executions started on that alias, and one
//! naming none lists every execution of the flow, whichever of its aliases started them. It
//! is resolved the same way, so an alias the addressed flow does not carry is a not-found for
//! the alias rather than an empty page.
//!
//! The page bound is the model's own: `flowExecutionSummaries` is `@length(max: 10)`, so a
//! page carries at most that many however large a `maxResults` asks for, and a listing with
//! more to give hands out the cursor into the rest.
//!
//! The page size this listing ACCEPTS is lower than the `@range` maximum the model publishes
//! for `maxResults` ([`MAX_RESULTS_ACCEPTED`]): a request asking for more than that is refused
//! before any store is read, in the range clause the boundary validator words a value past a
//! maximum in, so the refusal reads exactly like the one that bound earns.
//!
//! ---
//!
//! # Modeled contract for `ListFlowExecutions`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice/smithy-model/com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice.json")
//! ```
//!
//! Lists all executions of a flow. Results can be paginated and include summary information
//! about each execution, such as status, start and end times, and the execution's Amazon
//! Resource Name (ARN). Flow executions is in preview release for Amazon Bedrock and is
//! subject to change.
//!
//! ## Input
//!
//! * `flowAliasIdentifier` (FlowAliasIdentifier, len ..2048, pattern
//!   ^(arn:aws:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:flow/[0-9a-zA-Z]{10}/alias/[0-9a-zA-Z]{10})|(\bTSTALIASID\b|[0-9a-zA-Z]+)$)
//!   — The unique identifier of the flow alias to list executions for.
//! * `flowIdentifier` (FlowIdentifier, len ..2048, pattern
//!   ^(arn:aws:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:flow/[0-9a-zA-Z]{10})|([0-9a-zA-Z]{10})$)
//!   **required** — The unique identifier of the flow to list executions for.
//! * `maxResults` (MaxResults, range 1..1000) — The maximum number of flow executions to
//!   return in a single response. If more executions exist than the specified maxResults
//!   value, a token is included in the response so that the remaining results can be
//!   retrieved.
//! * `nextToken` (NextToken, len 1..2048, pattern ^\S*$) — A token to retrieve the next set
//!   of results. This value is returned in the response if more results are available.
//!
//! ## Output
//!
//! * `flowExecutionSummaries` (FlowExecutionSummaries, len ..10) **required** — A list of
//!   flow execution summaries. Each summary includes the execution ARN, flow identifier, flow
//!   alias identifier, flow version, status, and timestamps.
//! * `nextToken` (NextToken, len 1..2048, pattern ^\S*$) — A token to retrieve the next set
//!   of results. This value is returned if more results are available.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — The request is denied because of missing access
//!   permissions. Check your permissions and retry your request.
//! * `InternalServerException` (HTTP 500) — An internal server error occurred. Retry your
//!   request.
//! * `ResourceNotFoundException` (HTTP 404) — The specified resource Amazon Resource Name
//!   (ARN) was not found. Check the Amazon Resource Name (ARN) and try your request again.
//! * `ThrottlingException` (HTTP 429) — The number of requests exceeds the limit. Resubmit
//!   your request later.
//! * `ValidationException` (HTTP 400) — Input validation failed. Check your request
//!   parameters and retry the request.

#[allow(unused_imports)]
use super::types::*;

use crate::state::flow_execution as executions;
use crate::state::flow_invocation as flows;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `ListFlowExecutionsError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `ListFlowExecutionsError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.bedrockagentruntime#ListFlowExecutions")]
#[derive(Debug)]
pub enum ListFlowExecutionsErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::list_flow_executions::ListFlowExecutionsError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type ListFlowExecutionsError = crate::scaffolded::Scaffolded<ListFlowExecutionsErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<ListFlowExecutionsErrorModeled> for ListFlowExecutionsError {
    fn from(modeled: ListFlowExecutionsErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `ListFlowExecutions` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct ListFlowExecutions<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> ListFlowExecutions<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for ListFlowExecutions<Eng>
{
    type Input = ListFlowExecutionsInput;
    type Output = ListFlowExecutionsOutput;
    type Error = ListFlowExecutionsError;

    const NAME: &'static str = "ListFlowExecutions";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_FLOW_EXECUTIONS_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_FLOW_EXECUTIONS_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The page size this listing accepts, enforced BEFORE anything is read: the modelled
        // `@range` on `maxResults` is the widest value the wire admits and the boundary
        // validator has already refused a value outside it, but this listing serves a smaller
        // page than that range publishes, so a request asking past it is refused and leaves
        // the store untouched.
        if let Some(requested) = input
            .max_results
            .filter(|asked| *asked > MAX_RESULTS_ACCEPTED)
        {
            return Err(ListFlowExecutionsErrorModeled::ValidationException(
                ValidationException {
                    message: Some(above_the_accepted_page_size(requested)),
                },
            )
            .into());
        }

        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(ListFlowExecutionsErrorModeled::InternalServerException(
                InternalServerException {
                    message: Some("the flow execution store is unavailable".to_string()),
                    reason: None,
                },
            )
            .into());
        };

        // Decided against the resource the listing is scoped to — the flow alias when the
        // request narrows to one, else the flow itself — before any store is read, exactly as
        // the start and the read of an execution decide it.
        let resource = match input.flow_alias_identifier.as_deref() {
            Some(alias) => flows::alias_resource_arn(ctx, &input.flow_identifier, alias),
            None => flows::flow_resource_arn(ctx, &input.flow_identifier),
        };
        if let Err(denied) = crate::state::authorize(&*self.engine, ctx, Self::NAME, &resource) {
            return Err(ListFlowExecutionsErrorModeled::AccessDeniedException(denied).into());
        }

        // The flow, and the alias the request narrowed the listing to when it named one,
        // resolved in the plane that OWNS them BEFORE this plane's execution index is read:
        // an index of a flow's executions exists only for a flow that exists, so a request
        // naming one nothing created is answered the modelled not-found rather than the empty
        // page a flow with no executions earns.
        let resolved = match flows::resolve_execution_scope(
            &*self.engine,
            ctx,
            &input.flow_identifier,
            input.flow_alias_identifier.as_deref(),
        ) {
            Ok(resolved) => resolved,
            Err(unresolved) => return Err(unresolved_scope(unresolved)),
        };
        let (flow_id, alias_id) = (resolved.flow_id, resolved.alias_id);

        let mut guard = state.lock();
        // The status the clock already owes, materialised before the page is composed, so a
        // run whose span has passed is listed in the status it finished in.
        executions::materialise_due_transitions(&mut guard, ::std::time::SystemTime::now());
        let listed: Vec<FlowExecutionSummary> = {
            let mut records: Vec<&executions::FlowExecution> = guard
                .flow_executions
                .iter()
                .filter(|(key, _)| key.flow_id == flow_id)
                .filter(|(key, _)| alias_id.as_ref().is_none_or(|named| key.alias_id == *named))
                .map(|(_, execution)| execution)
                .collect();
            // One order for one store: the order the executions were started in, which is
            // what makes a cursor into them name the same execution on the next page.
            records.sort_by_key(|execution| execution.order);
            records
                .into_iter()
                .map(|execution| FlowExecutionSummary {
                    execution_arn: execution.execution_arn.clone(),
                    flow_alias_identifier: execution.alias_id.clone(),
                    flow_identifier: execution.flow_id.clone(),
                    flow_version: execution.flow_version.clone(),
                    status: execution.status.as_wire().to_string(),
                    created_at: execution.started_at,
                    ended_at: execution.ended_at,
                })
                .collect()
        };

        // The cursor is the position of the last summary already handed out, so a page resumes
        // strictly after it. It is bound to THIS listing — this flow and the alias it narrowed
        // to — so a token issued for another one is refused rather than silently resuming at
        // an unrelated offset.
        let scope = crate::state::pagination_scope(Self::NAME, &flow_id, alias_id.as_deref());
        let after = match input.next_token.as_deref() {
            None => 0,
            Some(token) => match crate::state::decode_next_token(&scope, token) {
                Some(position) => position as usize,
                None => {
                    return Err(ListFlowExecutionsErrorModeled::ValidationException(
                        crate::state::invalid_next_token(),
                    )
                    .into());
                }
            },
        };
        // Every `maxResults` that reaches here is one this listing accepts (the modelled
        // `@range` is the boundary validator's, the page size this listing serves is the check
        // above), and the OUTPUT list is modelled `@length(max: 10)`, so a page carries at most
        // that many however many were asked for — which is also what a request naming no
        // `maxResults` takes.
        let limit = input
            .max_results
            .filter(|requested| *requested > 0)
            .map_or(MAX_SUMMARIES_PER_PAGE, |requested| {
                (requested as usize).min(MAX_SUMMARIES_PER_PAGE)
            });
        let remaining = listed.len().saturating_sub(after);
        let page: Vec<FlowExecutionSummary> =
            listed.into_iter().skip(after).take(limit).collect();
        // A token is emitted ONLY when a further summary exists.
        let next_token = (remaining > page.len())
            .then(|| crate::state::encode_next_token(&scope, (after + page.len()) as u64));

        Ok(ListFlowExecutionsOutput {
            flow_execution_summaries: page,
            next_token,
        })
    }
}

/// The modelled error a listing whose flow — or whose named alias of it — did not resolve is
/// answered with: the not-found naming the resource the resolution failed on, stated through
/// the ONE frame this plane's flow surface words every unresolved resource with
/// (`crate::state::flow_resource_not_found`, as the start of a run states it), or the server
/// error for a store this engine does not carry. Nothing of the wording is spelled here.
fn unresolved_scope(unresolved: flows::UnresolvedFlow) -> ListFlowExecutionsError {
    match unresolved {
        flows::UnresolvedFlow::NotFound(resource) => {
            ListFlowExecutionsErrorModeled::ResourceNotFoundException(
                crate::state::flow_resource_not_found(resource.as_wire()),
            )
        }
        flows::UnresolvedFlow::StoreUnavailable => {
            ListFlowExecutionsErrorModeled::InternalServerException(InternalServerException {
                message: Some("the flow store is unavailable".to_string()),
                reason: None,
            })
        }
    }
    .into()
}

/// The most summaries one page carries: the modelled `FlowExecutionSummaries` list is
/// `@length(max: 10)`, so a page cannot hand back more however large a `maxResults` asks for.
const MAX_SUMMARIES_PER_PAGE: usize = 10;

/// The largest `maxResults` this listing accepts.
///
/// The modelled `@range` on the member (`1..1000`,
/// `smithy_query(query="operation",operation="ListFlowExecutions")`) is what the WIRE admits
/// and what the boundary validator checks; the page size this listing serves is smaller than
/// that, so a value between the two is refused here rather than silently served. It is the
/// member's own ceiling for THIS listing — the executions listing alone — and not a bound on
/// anything else the service pages.
const MAX_RESULTS_ACCEPTED: i32 = 50;

/// The member a refusal of a `maxResults` past [`MAX_RESULTS_ACCEPTED`] names, spelled as a
/// clause's member path spells it.
const MAX_RESULTS_MEMBER: &str = "maxResults";

/// The sentence that refusal states: the range clause the boundary validator words a value
/// past a maximum in (`smithy_server_runtime::Violation::message`), naming the maximum this
/// listing accepts and the value the request carried, inside the counting envelope every
/// constraint refusal of this service states
/// (`service_common::validation_message::envelope_over`).
///
/// Nothing of the wording is spelled here: the requirement, the clause, the envelope's count
/// word and its separator are all the framework's and the tree's, so a refusal this handler
/// words cannot drift from one the boundary validator wrote for the same member.
fn above_the_accepted_page_size(requested: i32) -> String {
    let clause = smithy_server_runtime::Violation {
        path: MAX_RESULTS_MEMBER.to_string(),
        kind: smithy_server_runtime::ViolationKind::MaxValue(MAX_RESULTS_ACCEPTED.to_string()),
        value: Some(requested.to_string()),
        sensitive: false,
    }
    .message();
    ::service_common::validation_message::envelope_over(::std::slice::from_ref(&clause))
        .unwrap_or(clause)
}
