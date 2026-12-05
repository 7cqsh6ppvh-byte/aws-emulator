// SPDX-License-Identifier: CC0-1.0

//! What a FLOW INVOCATION reads: the flow an alias routes to, and the path the request's
//! input really travels through that flow's own definition.
//!
//! A flow, its versions and its aliases belong to the Bedrock Agent build-time plane, so
//! every one of them is read THERE and never assumed from the request:
//!
//! * the `flowIdentifier` names a stored flow, in either form the modelled shape admits
//!   (a flow ARN or the bare id), through that plane's own reader;
//! * the `flowAliasIdentifier` names an alias STORED ON THAT FLOW — an alias of another
//!   flow is a resource the addressed flow does not hold;
//! * the alias's `routingConfiguration` names the VERSION the invocation runs, and the
//!   definition that version packages is the one that is walked: the DRAFT version is the
//!   flow record itself, a numbered version its own snapshot. So a flow whose draft has
//!   moved since the version was cut still runs what the version packages;
//! * a flow that is not PREPARED runs nothing: preparation is what turns a definition into
//!   something invocable, and its status is the build-time plane's.
//!
//! The flow, the alias and the version are three separate resources, and a request naming one
//! this plane does not hold is a not-found for THAT resource: the refusal names the type of
//! the resource the resolution failed on ([`FlowResourceType`]), which is the only place a
//! caller can read it from, since the status and the error code are the same for all three.
//!
//! The RUN itself — which node of the definition ran, what reached it and what it produced —
//! is [`super::flow_graph`]; this module is the RESOLUTION that hands that walk the one
//! definition the alias routed to at the instant it resolved it, and the wording of every
//! refusal the resolution earns.
//!
//! An operation that reports the EXECUTIONS of a flow rather than running it resolves the
//! same resources, as far as it depends on them: [`resolve_execution_scope`] reads the flow —
//! and the alias of it the request names — in that same plane, so a request naming one it does
//! not hold is answered the not-found of that resource instead of a report of a flow that does
//! not exist.
//!
//! An input that addresses a node which is not the flow's own input node is one of those
//! refusals ([`FlowRefusal::NotTheInputNode`]): the flow is invocable and the request is well
//! formed, but the node the input names is not where this flow is entered, so the request is
//! at fault rather than anything the run depended on.
//!
//! READ-ONLY for everything a later caller can observe: the one write on its path is the
//! build-time plane materialising the status transitions its own clock had already made
//! due, which is owed whether or not anybody calls.

use std::time::SystemTime;

use ::aws_smithy_types::Document;

use ::service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::ops::types::FlowDefinition;
use ::service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::state as agent_state;

pub use super::flow_graph::{
    CarriedBy, FlowOutputValue, FlowRunStep, FlowRunStepInput, FlowRunStepOutput, FlowRunTrace,
};

use super::flow_graph::{self, EntryProblem};

/// Why a flow invocation cannot be served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowRefusal {
    /// The store the flows live in is not on this engine, so nothing can be said about the
    /// flow — reported as a server error, never as a not-found.
    StoreUnavailable,
    /// The Bedrock Agent plane holds no flow of that identifier, no such alias on it, or
    /// no version the alias routes to. The value is the TYPE of resource the resolution
    /// failed on, which is what the refusal names.
    NotFound(FlowResourceType),
    /// The flow exists and the request is well formed, but this service cannot run it: the
    /// string is the sentence the refusal states, naming what about the flow or the request
    /// it could not compute.
    Unservable(String),
    /// The request's input does not address the flow's own input node, so the flow cannot be
    /// entered: the name the request submitted, and the name of the flow's own input node
    /// where its definition declares one.
    NotTheInputNode {
        submitted: String,
        input_node: Option<String>,
    },
}

/// Which resource of the flow surface a resolution failed on.
///
/// A request to this surface addresses a chain of resources — the flow its path names, the
/// alias of that flow, and the version that alias routes to — and every one of them is a
/// separate resource of the Bedrock Agent plane, answered 404 on its own. The refusal names
/// which one did not resolve, because the status and the error code are identical for all
/// three, so the message is the only place a caller can read it from.
///
/// Each variant is spelled the way the build-time model spells the resource itself
/// (`smithy_query(query="operation",operation="GetFlow,GetFlowAlias,GetFlowVersion")`), which
/// is the spelling this plane's own execution resource already uses
/// ([`super::flow_execution::execution_not_found`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowResourceType {
    /// The flow the `flowIdentifier` names.
    Flow,
    /// The alias of that flow the `flowAliasIdentifier` names.
    FlowAlias,
    /// The version that alias routes to.
    FlowVersion,
}

impl FlowResourceType {
    /// The resource type as the refusal names it.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Flow => "Flow",
            Self::FlowAlias => "FlowAlias",
            Self::FlowVersion => "FlowVersion",
        }
    }
}

/// The `FlowStatus` a flow has to be in to be invoked: preparation is what turns a
/// definition into something invocable
/// (`smithy_query(query="shape",shape="FlowStatus")` -> Failed, Prepared, Preparing,
/// NotPrepared).
const PREPARED: &str = "Prepared";

/// Run `document` through the flow the alias routes to, entering at `input_node` on the
/// output `input_output_name`.
///
/// The resolution is keyed to the PRINCIPAL the authorization decision was made about, not
/// to the request's identifiers alone, and `ctx` is where both halves of that key come from:
///
/// * the ACCOUNT the caller acts in (`crate::state::caller_account`). Every flow, alias and
///   version this plane runs belongs to the one account this emulator serves
///   ([`::engine::emulator_account_id`]), so a principal of any other account names none of
///   them and is answered not-found whatever identifiers it carries;
/// * the REGION the caller signed for (`crate::state::request_region`), the scope the
///   authorization resource was built in (`alias_resource_arn`).
///
/// An identifier in ARN form names ONE resource in ONE place, so an ARN whose partition,
/// service, Region or account is not that pair names no flow this call can run and is
/// answered not-found rather than reduced to a bare id that would resolve in the caller's
/// own place ([`names_this_place`]). This is the rule the sibling knowledge-base lookup of
/// this plane keeps (`crate::state::knowledge_base_retrieval::knowledge_base_id_from_identifier`).
pub async fn run<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
    flow_alias_identifier: &str,
    input_node: &str,
    input_output_name: Option<&str>,
    document: &Document,
) -> Result<Vec<FlowOutputValue>, FlowRefusal> {
    let run = run_resolved(
        engine,
        ctx,
        flow_identifier,
        flow_alias_identifier,
        input_node,
        input_output_name,
        document,
    )
    .await?;
    run.outcome.map_err(FlowRefusal::Unservable)
}

/// What one run of a flow really ran: the flow and the alias the identifiers named, the
/// version that alias routed to at that instant, and what the walk of that version's
/// definition came to.
///
/// An operation that PERSISTS a run (`StartFlowExecution`) records the three identities
/// beside the outcome, so what it stored is the flow, the alias and the version the run was
/// resolved against rather than the identifier forms the request happened to carry.
#[derive(Debug)]
pub struct FlowRun {
    /// The flow the run resolved to, as the build-time plane identifies it.
    pub flow_id: String,
    /// The alias of that flow the run was addressed through.
    pub alias_id: String,
    /// The `flowVersion` the alias routed to when the run was resolved.
    pub flow_version: String,
    /// The flow metadata and definition that version packaged at that instant
    /// ([`super::flow_snapshot::FlowSnapshot`]), copied so that an operation which PERSISTS
    /// a run can report what the run went through however the flow moves afterwards.
    pub snapshot: super::flow_snapshot::FlowSnapshot,
    /// What the walk came to: the values it delivered, or the sentence saying what the run
    /// failed on.
    ///
    /// The two are a RUN's outcome rather than a refusal of the call, because the flow was
    /// invocable and the request was well formed: a synchronous invocation has to deliver one
    /// or the other inside its stream ([`run`]), while an EXECUTION records which of them the
    /// run came to as its own status.
    pub outcome: Result<Vec<FlowOutputValue>, String>,
    /// What the walk of that definition really did, node by node ([`FlowRunTrace`]), so an
    /// operation that PERSISTS a run can report the events of it afterwards.
    pub trace: FlowRunTrace,
}

/// [`run`], reporting the identities the run was resolved against beside its outcome.
///
/// The `Err` channel is for a call that cannot run the flow AT ALL — a flow, alias or
/// version this plane does not hold, a version nothing has prepared, an input that addresses
/// no input node of the flow — while what the walk of a runnable flow came to is the RUN's
/// own outcome ([`FlowRun::outcome`]).
pub async fn run_resolved<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
    flow_alias_identifier: &str,
    input_node: &str,
    input_output_name: Option<&str>,
    document: &Document,
) -> Result<FlowRun, FlowRefusal> {
    // The definition the alias routes to, copied out under ONE hold of the build-time plane's
    // store, so what is walked is what that alias routed to at that instant and no later edit
    // of the flow moves it. The walk itself holds no store: a node of it may invoke another
    // service of this emulator, which must not happen under another plane's lock.
    let routed = routed_definition(engine, ctx, flow_identifier, flow_alias_identifier)?;
    let walked = flow_graph::walk(
        &routed.definition,
        input_node,
        input_output_name,
        document,
        ctx,
    )
    .await
    .map_err(|problem| match problem {
        EntryProblem::NotTheInputNode {
            submitted,
            input_node,
        } => FlowRefusal::NotTheInputNode {
            submitted,
            input_node,
        },
    })?;
    Ok(FlowRun {
        flow_id: routed.flow_id,
        alias_id: routed.alias_id,
        flow_version: routed.flow_version,
        snapshot: super::flow_snapshot::FlowSnapshot {
            definition: routed.definition,
            execution_role_arn: routed.execution_role_arn,
            customer_encryption_key_arn: routed.customer_encryption_key_arn,
        },
        outcome: walked.outcome,
        trace: walked.trace,
    })
}

/// Resolve what an invocation of these identifiers WOULD run, without running any of it:
/// the flow, its alias and the version that alias routes to.
///
/// The resolution of the resources a call addresses is what decides whether the call has
/// anything to run at all, so an operation that judges something else about its request —
/// the session the request asks to carry on, the input it carries — asks this FIRST and
/// states its own refusal only for a call whose resources resolved. A caller is told the
/// flow, alias or version it named does not exist whatever else its request carries, which
/// is the same answer it gets for the identical request carrying nothing else.
///
/// Reads the same stores, and refuses with the same [`FlowRefusal`] values, as the run
/// itself ([`run_resolved`]), so the two cannot disagree about which calls resolve.
pub fn resolve_invocation<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
    flow_alias_identifier: &str,
) -> Result<(), FlowRefusal> {
    routed_definition(engine, ctx, flow_identifier, flow_alias_identifier).map(|_| ())
}

/// The flow, the alias, the version and the definition one pair of identifiers resolves to,
/// for a flow that may be invoked at all.
#[derive(Debug)]
struct RoutedFlow {
    flow_id: String,
    alias_id: String,
    flow_version: String,
    definition: FlowDefinition,
    execution_role_arn: String,
    customer_encryption_key_arn: Option<String>,
}

/// Resolve the identifiers to the definition the alias routes to, under one hold of the
/// build-time plane's store.
fn routed_definition<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
    flow_alias_identifier: &str,
) -> Result<RoutedFlow, FlowRefusal> {
    let placed = placement(engine, ctx, flow_identifier, flow_alias_identifier)?;
    let (flow_id, alias_id) = (placed.flow_id, placed.alias_id);
    let Some(agents) = agent_state::service_state(engine) else {
        return Err(FlowRefusal::StoreUnavailable);
    };
    let mut store = agents.lock();
    store.materialise_due_transitions(SystemTime::now());

    let flow_id = flow_id.as_str();
    let Some(flow) = store.flows.get(flow_id) else {
        return Err(FlowRefusal::NotFound(FlowResourceType::Flow));
    };
    let Some(alias) = store.flow_alias_of(flow_id, &alias_id) else {
        return Err(FlowRefusal::NotFound(FlowResourceType::FlowAlias));
    };
    // The alias resolved, so what is missing is the VERSION it routes to: an alias carrying
    // no routing entry names none.
    let Some(routed) = alias
        .routing_configuration
        .first()
        .and_then(|item| item.flow_version.clone())
    else {
        return Err(FlowRefusal::NotFound(FlowResourceType::FlowVersion));
    };

    // The definition the alias routes to, and the status of the thing that packages it.
    // The two members that travel WITH that definition in the execution's snapshot are read
    // from the same thing, so an execution on a published version reports that version's
    // role and key rather than the draft's (`super::flow_snapshot`).
    let (definition, status, execution_role_arn, encryption_key) = if routed
        == agent_state::DRAFT_VERSION
    {
        (
            flow.definition.clone(),
            flow.status.as_wire(),
            flow.execution_role_arn.clone(),
            flow.customer_encryption_key_arn.clone(),
        )
    } else {
        let Some(version) = routed
            .parse::<u32>()
            .ok()
            .and_then(|number| store.flow_versions.get(&(flow_id.to_string(), number)))
        else {
            return Err(FlowRefusal::NotFound(FlowResourceType::FlowVersion));
        };
        (
            version.definition.clone(),
            version.status.as_wire(),
            version.execution_role_arn.clone(),
            version.customer_encryption_key_arn.clone(),
        )
    };
    if status != PREPARED {
        return Err(FlowRefusal::Unservable(alias_not_prepared_message()));
    }
    let Some(definition) = definition else {
        return Err(FlowRefusal::Unservable(format!(
            "the flow version {routed} this alias routes to carries no definition, so there \
             is no node for the input to enter at"
        )));
    };
    Ok(RoutedFlow {
        flow_id: flow_id.to_string(),
        alias_id,
        flow_version: routed,
        definition,
        execution_role_arn,
        customer_encryption_key_arn: encryption_key,
    })
}

/// The flow and the alias a pair of modelled identifiers names, for a caller that may name
/// them at all.
///
/// This is the half of the resolution that reads NO store: the account the caller acts in,
/// the place an identifier in ARN form names, and the two ids the identifier forms carry. It
/// is decided before any flow store is read, so an identifier naming another account or
/// another place is answered the same way whether or not a flow of that id exists here, and
/// an operation that only addresses a resource of this plane's OWN store (an execution of a
/// flow alias) resolves its identifiers through it without reading the build-time plane at
/// all.
pub fn placement<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
    flow_alias_identifier: &str,
) -> Result<FlowPlacement, FlowRefusal> {
    let caller = crate::state::caller(engine, ctx);
    let account = crate::state::caller_account(&caller).unwrap_or_default();
    // A principal of another account names no flow of this place, so the resolution fails on
    // the first resource the path addresses: the flow.
    if account != ::engine::emulator_account_id() {
        return Err(FlowRefusal::NotFound(FlowResourceType::Flow));
    }
    let region = crate::state::request_region(ctx);
    // Each identifier is resolved on its own, so an ARN of another place fails on the
    // resource THAT identifier addresses rather than on whichever the chain starts with.
    if !names_this_place(flow_identifier, &account, &region) {
        return Err(FlowRefusal::NotFound(FlowResourceType::Flow));
    }
    if !names_this_place(flow_alias_identifier, &account, &region) {
        return Err(FlowRefusal::NotFound(FlowResourceType::FlowAlias));
    }
    let Some(flow_id) = agent_state::flow_id_from_identifier(flow_identifier) else {
        return Err(FlowRefusal::NotFound(FlowResourceType::Flow));
    };
    let Some((aliased_flow, alias_id)) =
        agent_state::flow_alias_from_identifier(flow_alias_identifier)
    else {
        return Err(FlowRefusal::NotFound(FlowResourceType::FlowAlias));
    };
    // An alias ARN carries the flow it belongs to: one naming another flow addresses a
    // resource the flow in the path does not hold.
    if aliased_flow.is_some_and(|named| named != flow_id) {
        return Err(FlowRefusal::NotFound(FlowResourceType::FlowAlias));
    }
    Ok(FlowPlacement {
        flow_id: flow_id.to_string(),
        alias_id: alias_id.to_string(),
    })
}

/// Why the flow a request addresses — or the alias of it the request names — did not resolve.
///
/// The two outcomes a RESOLUTION can come to, which are the two of [`FlowRefusal`] that do not
/// depend on running anything: an operation that reports the executions of a flow enters no
/// flow and walks no definition, so it cannot refuse a request for the input it carries. It is
/// that refusal NARROWED rather than a second vocabulary, so the refusals a caller can be
/// answered stay one set, and the two each operation words are the two it can really be handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedFlow {
    /// The plane that owns flows holds no flow of that identifier, or that flow carries no
    /// such alias. The value is the TYPE of resource the resolution failed on, which is what
    /// the not-found names.
    NotFound(FlowResourceType),
    /// The store the flows live in is not on this engine, so nothing can be said about the
    /// flow — reported as a server error, never as a not-found.
    StoreUnavailable,
}

/// The flow, and the alias of it a request names, that one request's identifiers resolve to.
#[derive(Debug, Clone)]
pub struct ExecutionScope {
    /// The flow the `flowIdentifier` names, as the build-time plane identifies it.
    pub flow_id: String,
    /// The alias the request named, where it named one: an operation whose path addresses one
    /// always names it, and a listing of a flow's executions narrows to it only when asked.
    pub alias_id: Option<String>,
}

/// Resolve the resources an operation over a flow's EXECUTIONS is scoped to: the flow its
/// `flowIdentifier` names, and the alias of that flow its `flowAliasIdentifier` names where
/// the request carries one.
///
/// Both are read in the plane that OWNS them, never inferred from the shape of the identifier
/// the request carried: an identifier the modelled pattern admits names a flow only while
/// that plane holds one of that id, so the executions of a flow nothing created cannot be
/// reported — not as an empty collection and not as a missing execution. That is the
/// resolution an operation makes BEFORE it reads this plane's execution index, so the answer
/// to a request naming an unheld flow is the modelled not-found rather than a successful
/// report of a resource that does not exist.
///
/// The chain is resolved in the order the request addresses it — the flow, then the alias of
/// that flow — so the refusal names the FIRST resource that did not resolve, which is the
/// order a run of a flow resolves them in ([`routed_definition`]).
pub fn resolve_execution_scope<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
    flow_alias_identifier: Option<&str>,
) -> Result<ExecutionScope, UnresolvedFlow> {
    let scope = match flow_alias_identifier {
        Some(alias) => {
            let placed = placement(engine, ctx, flow_identifier, alias).map_err(narrowed)?;
            ExecutionScope {
                flow_id: placed.flow_id,
                alias_id: Some(placed.alias_id),
            }
        }
        None => ExecutionScope {
            flow_id: flow_placement(engine, ctx, flow_identifier).map_err(narrowed)?,
            alias_id: None,
        },
    };
    held(engine, &scope.flow_id, scope.alias_id.as_deref())?;
    Ok(scope)
}

/// Whether the Bedrock Agent plane HOLDS the flow `flow_id`, and the alias `alias_id` of that
/// flow when the request named one.
///
/// Reads the same two stores, keyed the same way, as the resolution a RUN of a flow makes
/// ([`routed_definition`]), so the two cannot disagree about which flows and aliases exist:
/// whether a record is THERE is not something the clock moves — the transitions that plane
/// owes move a flow's status and its findings and neither add nor remove one — so this reads
/// existence without materialising them, while a run materialises them because the STATUS is
/// what it depends on.
///
/// It stops at the flow and the alias: the version an alias routes to and the preparation of it
/// are what RUNNING a flow depends on, and an operation that reports the executions of one
/// depends on neither.
fn held<Eng: Send + Sync + 'static>(
    engine: &Eng,
    flow_id: &str,
    alias_id: Option<&str>,
) -> Result<(), UnresolvedFlow> {
    let Some(agents) = agent_state::service_state(engine) else {
        return Err(UnresolvedFlow::StoreUnavailable);
    };
    let store = agents.lock();
    if !store.flows.contains_key(flow_id) {
        return Err(UnresolvedFlow::NotFound(FlowResourceType::Flow));
    }
    if alias_id.is_some_and(|alias| store.flow_alias_of(flow_id, alias).is_none()) {
        return Err(UnresolvedFlow::NotFound(FlowResourceType::FlowAlias));
    }
    Ok(())
}

/// A [`FlowRefusal`] raised by the half of the resolution that reads no store
/// ([`placement`], [`flow_placement`]), narrowed to the outcomes a resolution has.
///
/// Every variant is named rather than caught by a wildcard, so a refusal added to the run's
/// vocabulary is a decision made here instead of silently becoming one of these.
fn narrowed(refusal: FlowRefusal) -> UnresolvedFlow {
    match refusal {
        FlowRefusal::NotFound(resource) => UnresolvedFlow::NotFound(resource),
        FlowRefusal::StoreUnavailable => UnresolvedFlow::StoreUnavailable,
        // The two refusals of RUNNING a flow, which that half cannot raise: it reads no store
        // and walks no definition, so it judges neither the status of the flow nor the input
        // the request carries. Stated as an assertion as well as an arm, so a refusal added
        // to the run's vocabulary and routed through here fails the tests rather than quietly
        // becoming a server error.
        FlowRefusal::Unservable(_) | FlowRefusal::NotTheInputNode { .. } => {
            debug_assert!(
                false,
                "the store-free half of the resolution refuses only an unresolved resource"
            );
            UnresolvedFlow::StoreUnavailable
        }
    }
}

/// The flow and the alias [`placement`] resolved a request's identifiers to.
#[derive(Debug, Clone)]
pub struct FlowPlacement {
    /// The flow the `flowIdentifier` names, as the build-time plane identifies it.
    pub flow_id: String,
    /// The alias the `flowAliasIdentifier` names.
    pub alias_id: String,
}

/// The flow alone, for an operation whose request names no alias: the same resolution
/// [`placement`] makes of a `flowIdentifier`, reading no store.
pub fn flow_placement<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
) -> Result<String, FlowRefusal> {
    let caller = crate::state::caller(engine, ctx);
    let account = crate::state::caller_account(&caller).unwrap_or_default();
    if account != ::engine::emulator_account_id() {
        return Err(FlowRefusal::NotFound(FlowResourceType::Flow));
    }
    let region = crate::state::request_region(ctx);
    if !names_this_place(flow_identifier, &account, &region) {
        return Err(FlowRefusal::NotFound(FlowResourceType::Flow));
    }
    agent_state::flow_id_from_identifier(flow_identifier)
        .map(str::to_string)
        .ok_or(FlowRefusal::NotFound(FlowResourceType::Flow))
}

/// The resource an identity-based policy for a `bedrock:` action on a FLOW names, for an
/// operation that addresses the flow rather than one of its aliases.
///
/// An identifier that is already an ARN IS that resource; a bare id names the flow of that id
/// in the region the caller signed for. Built without a store lookup, for the reason
/// [`alias_resource_arn`] states.
pub fn flow_resource_arn(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
) -> String {
    if flow_identifier.starts_with("arn:") {
        return flow_identifier.to_string();
    }
    ::engine::emulator_arn(
        crate::state::ARN_NAMESPACE,
        &crate::state::request_region(ctx),
        &format!("flow/{flow_identifier}"),
    )
}

/// Whether `identifier` names a resource of THIS caller's place: a bare identifier always
/// does — it names the resource of that id in the account and Region the caller acts in —
/// and an ARN only when its partition, its service, its Region and its account are the ones
/// this emulator would have minted for a principal of `account` signing for `region`.
///
/// Read through the ONE ARN parse this tree has (`service_common::arn`), against an ARN this
/// emulator itself mints, so nothing here spells an ARN form of its own.
fn names_this_place(identifier: &str, account: &str, region: &str) -> bool {
    if !identifier.starts_with("arn:") {
        return true;
    }
    let own = ::engine::emulator_arn(crate::state::ARN_NAMESPACE, region, "flow/own");
    let (Some(named), Some(own)) = (
        ::service_common::arn::parse(identifier),
        ::service_common::arn::parse(&own),
    ) else {
        return false;
    };
    named.partition == own.partition
        && named.vendor == own.vendor
        && named.region == own.region
        && named.account == own.account
        && named.account == account
}

/// The message this surface states when the flow, the alias or the version the alias routes
/// to is one the Bedrock Agent plane does not hold — answered as the HTTP error of its
/// modelled class by an operation that refuses the call, and delivered inside the stream by
/// one that has already begun answering.
///
/// Fixed text for this error class, stated through the ONE frame this plane's flow surface
/// words every unresolved resource with ([`crate::state::flow_resource_not_found_message`]):
/// the sentence names the TYPE of resource the resolution failed on
/// ([`FlowResourceType`]) and no identifier at all.
pub fn not_found_message(resource: FlowResourceType) -> String {
    crate::state::flow_resource_not_found_message(resource.as_wire())
}

/// The message an invocation of an alias whose version nothing has prepared is refused with.
///
/// Fixed text for this class, as AWS words it: preparation is what turns a definition into
/// something invocable, and the caller's move is to prepare the flow and call again. Neither
/// the version the alias routes to nor the status it stands in is interpolated — the sentence
/// is the whole message.
pub fn alias_not_prepared_message() -> String {
    "The flow alias is not in prepared state. Retry the request when the state is prepared."
        .to_string()
}

/// The message a call whose `inputs[].nodeName` is not the flow's own input node is refused
/// with.
///
/// Fixed text for this class, as AWS words it, with the two names that tell the caller what to
/// change: the node the request submitted, and the input node of the flow version being
/// executed, read from that version's own definition.
pub fn not_the_input_node_message(submitted: &str, input_node: &str) -> String {
    format!(
        "Node '{submitted}' is not the flow input node of the flow version being executed. \
         Provide '{input_node}'."
    )
}

/// The message a flow invocation delivers when the input it carries addresses no input node
/// of the flow AT ALL — a definition that declares none, so there is no node to name in the
/// refusal above and nothing the run could depend on.
///
/// Fixed text for this error class, as the model words `DependencyFailedException`
/// (`smithy_query(query="shape",shape="DependencyFailedException")`).
pub fn dependency_failed_message() -> String {
    DEPENDENCY_FAILED.to_string()
}

/// The sentence [`dependency_failed_message`] answers with.
const DEPENDENCY_FAILED: &str = "There was an issue with a dependency. Check the resource \
                                 configurations and retry the request.";

/// The resource an identity-based policy for `bedrock:InvokeFlow` names: the flow alias the
/// call invokes.
///
/// An identifier that is already an ARN IS that resource; a bare pair names the alias of
/// that flow in the region the caller signed for. Built without a store lookup, so a
/// decision made with it is made before — and independently of — whether the flow exists.
pub fn alias_resource_arn(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    flow_identifier: &str,
    flow_alias_identifier: &str,
) -> String {
    if flow_alias_identifier.starts_with("arn:") {
        return flow_alias_identifier.to_string();
    }
    let flow = agent_state::flow_id_from_identifier(flow_identifier).unwrap_or(flow_identifier);
    ::engine::emulator_arn(
        crate::state::ARN_NAMESPACE,
        &crate::state::request_region(ctx),
        &format!("flow/{flow}/alias/{flow_alias_identifier}"),
    )
}
