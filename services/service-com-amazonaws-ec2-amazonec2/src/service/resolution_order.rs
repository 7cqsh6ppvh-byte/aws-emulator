// SPDX-License-Identifier: CC0-1.0

//! The ORDER an operation resolves the resource its call is OF in, where EC2 resolves it ahead
//! of reporting a `@required` member the request left out.
//!
//! ## The rule this implements
//!
//! A refusal states the FIRST thing the service found wrong, and WHICH of two faults it finds
//! first is part of the contract: a client probing whether a resource is still there has to
//! read "that resource is gone" rather than "your request was malformed", or it fixes a
//! parameter that was never the problem. EC2's recorded refusal of a route search naming a
//! transit gateway route table the account does not hold, sent with no filter at all, is the
//! route table's own `InvalidRouteTableID.NotFound` — so that operation resolves its route
//! table BEFORE it answers for the absent `Filters` member, and both members being `@required`
//! the divergence is one of ORDER rather than of which members a request must carry.
//!
//! ## Where it falls in the sequence
//!
//! In front of dispatch, beside the gates that decide a fact of the REQUEST rather than of one
//! operation's input ([`super::authorization`], [`super::injected_faults`]), because that is
//! the only place where both halves of the order are reachable at once: the framework's own
//! reader refuses an absent `@required` member while it builds the input, so by the time a
//! handler runs there is nothing left to resolve first. The gate reads the request and this
//! service's store and answers the resolution's own refusal; it writes nothing of its own, and
//! the refusal it answers is worded by the SAME `crate::state` constructors the handler answers
//! with, so the two cannot drift apart.
//!
//! ## What it costs a request it is not about
//!
//! One comparison of the routing key for every operation but the one named here, and for that
//! one a single pass over the request's form fields; the store is read only once the request is
//! known to be one the framework would refuse for the absent member.

use aws_smithy_runtime_api::http::Request as RtRequest;
use smithy_server_runtime::Refused;

use crate::scaffolded::Scaffolded;

/// The operation whose recorded refusal resolves its route table ahead of the absent-member
/// report: `SearchTransitGatewayRoutes`, whose `TransitGatewayRouteTableId` and `Filters` are
/// both `@required`
/// (`smithy_query(query="operation",operation="SearchTransitGatewayRoutes")`).
const SEARCH_TRANSIT_GATEWAY_ROUTES: &str = "SearchTransitGatewayRoutes";

/// The form-field prefix ec2Query flattens that operation's `Filters` list into: the member's
/// own wire name followed by the index separator, as a client writes `Filter.1.Name=…`.
const FILTER_FIELD_PREFIX: &str = "Filter.";

/// The field a client sends the route table this search is of under, as the ec2Query wire
/// spells the member. Matched without regard to case, the way this front door reads every
/// request key.
const ROUTE_TABLE_FIELD: &str = "TransitGatewayRouteTableId";

/// The field carrying the `DryRun` flag, whose own verdict this gate never stands in front of.
const DRY_RUN_FIELD: &str = "DryRun";

/// The refusal the resolution this request's operation makes FIRST answers, or `None` when
/// nothing about this request needs resolving ahead of the framework's own reader — which is
/// every request but one naming [`SEARCH_TRANSIT_GATEWAY_ROUTES`] with no filter at all.
///
/// `operation` is the operation's own name, which is the routing key the request named and only
/// for a key the routing table serves, so nothing here can be reached by a value the body chose.
pub fn order_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    operation: &str,
    req: &RtRequest,
) -> Option<Refused> {
    if operation != SEARCH_TRANSIT_GATEWAY_ROUTES {
        return None;
    }
    // The one reading of an ec2Query parameter list this front door's gates share, under the
    // bound they all read it with ([`super::request_parameters`]).
    let fields: Vec<(String, String)> = super::request_parameters::request_parameters(
        req,
        super::request_parameters::MAX_PARAMETERS_READ,
    )
    .map(|(name, value)| (name.into_owned(), value.into_owned()))
    .collect();
    let field = |wanted: &str| {
        fields
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.as_str())
    };
    // A request that carries a filter is one the framework's reader builds, so the operation
    // itself resolves everything in its own order and there is nothing to answer here. The name
    // is percent-decoded caller text of any shape, so the prefix is compared over BYTES: a
    // character boundary inside the prefix's width is not an index this may take.
    if fields.iter().any(|(name, _)| {
        name.as_bytes()
            .get(..FILTER_FIELD_PREFIX.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(FILTER_FIELD_PREFIX.as_bytes()))
    }) {
        return None;
    }
    // "Checks whether you have the required permissions for the action, without actually making
    // the request" (`DryRun`): the flag's verdict is about the CALLER, and the operation answers
    // it before it reads any member of the request, so a dry run is left to it.
    if field(DRY_RUN_FIELD).is_some_and(|value| value.eq_ignore_ascii_case("true")) {
        return None;
    }
    // A route table the request did not really carry is the member IT is refused for — the
    // absent-member sentence this operation's surface words — so there is nothing to resolve
    // ahead of that refusal.
    let route_table_id = field(ROUTE_TABLE_FIELD).filter(|value| !value.is_empty())?;
    refused(unresolved_route_table(engine, route_table_id)?)
}

/// The refusal resolving `route_table_id` gives, or `None` when it resolves.
///
/// The crate's ONE resolution of a request-named route table
/// ([`crate::state::require_known_transit_gateway_route_table`]) — the FORM of the id and then
/// whether the account holds a table under it — which is the very resolution the operation's own
/// handler makes, so the answer given here and the answer given there cannot drift apart.
fn unresolved_route_table<Eng: Send + Sync + 'static>(
    engine: &Eng,
    route_table_id: &str,
) -> Option<Scaffolded<()>> {
    let handle = crate::state::service_state(engine)?;
    let mut store = handle.lock();
    // A move the clock already made due was owed whether or not anybody called, so it is
    // applied before this read, exactly as the handler applies it.
    store.materialize_due_transitions();
    crate::state::require_known_transit_gateway_route_table(&store, route_table_id).err()
}

/// `refusal` as the code and the sentence the caller is answered with.
///
/// Only this service's own coded refusals can be stated this way, which is every refusal the
/// resolution above answers; anything else keeps the framework's own rendering rather than
/// being restated here.
fn refused(refusal: Scaffolded<()>) -> Option<Refused> {
    match refusal {
        Scaffolded::ServiceError(error) => Some(Refused {
            code: error.code.to_string(),
            message: error.message,
        }),
        _ => None,
    }
}
