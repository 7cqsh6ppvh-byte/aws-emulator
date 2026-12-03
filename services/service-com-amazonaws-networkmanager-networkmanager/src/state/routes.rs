// SPDX-License-Identifier: CC0-1.0

//! The ROUTES a core network route table holds, derived from a policy's topology and the
//! attachments and peerings stored against the core network.
//!
//! Two operations report those routes and both derive them here, so the two cannot disagree
//! about what a table holds: `GetNetworkRoutes` reports the table of the policy IN FORCE,
//! and `ListCoreNetworkDryRunRoutes` reports the table a policy version WOULD produce
//! ("returns the routes that a core network policy version produces in a segment or network
//! function group at an edge location", `smithy_query query="doc"
//! shape="ListCoreNetworkDryRunRoutes"`). The only thing that differs between them is WHICH
//! topology the routes are derived from, so that topology is this module's argument.
//!
//! Nothing here writes: every route is a function of the stored policy, the stored
//! attachments and peerings and the clock, so reporting a table leaves the store exactly as
//! the next caller would have found it.

use super::*;

use ::ipnet::IpNet;

/// The values `RouteState` enumerates (`smithy_query shape=RouteState`, mirrored in
/// `ops::types::ROUTE_STATE_VALUES`): a route reached through at least one destination is
/// [`ROUTE_STATE_ACTIVE`], and one reached through none at all is [`ROUTE_STATE_BLACKHOLE`]
/// — which is what the policy's `blackhole` destination declares, and what a route whose
/// every destination has gone becomes.
pub const ROUTE_STATE_ACTIVE: &str = "ACTIVE";
/// See [`ROUTE_STATE_ACTIVE`].
pub const ROUTE_STATE_BLACKHOLE: &str = "BLACKHOLE";

/// The third value `RouteState` carries: "the route might not be installed, because routing
/// policies or service insertion act on an overlapping CIDR block. The route is resolved
/// only after the policy version is deployed. Only `ListCoreNetworkDryRunRoutes` returns
/// this value." (`smithy_query query="doc" shape="NetworkRoute" member="State"`).
///
/// So it is the state of a route of a policy version that has not been applied yet whose
/// block OVERLAPS another route's in the same table ([`overlapping_blocks`]): which of the
/// two forwards the traffic is not decided until the version is deployed. A table of the
/// policy in force reports no route in it — there the overlap has already been resolved.
pub const ROUTE_STATE_PENDING_DEPLOYMENT: &str = "PENDING_DEPLOYMENT";

/// The values `RouteType` enumerates (`smithy_query shape=RouteType`, mirrored in
/// `ops::types::ROUTE_TYPE_VALUES`): a route the policy DECLARES is [`ROUTE_TYPE_STATIC`],
/// and one a BGP peering of the table's attachments carries is [`ROUTE_TYPE_PROPAGATED`].
///
/// The third value is `SYSTEM`, "installed by the core network for the NAT CIDR block of an
/// attachment's NAT rule" (`smithy_query query="doc" shape="NetworkRoute" member="Type"`),
/// which nothing here reports: a NAT rule of an attachment names the block it translates
/// to, and this service holds no route of the core network for it.
pub const ROUTE_TYPE_STATIC: &str = "STATIC";
/// See [`ROUTE_TYPE_STATIC`].
pub const ROUTE_TYPE_PROPAGATED: &str = "PROPAGATED";

/// The parts of a route's DESTINATION a destination filter may select on, in the spelling a
/// filter name is written in.
///
/// The catalog is the published one: "Filter by route table destination. Possible Values:
/// TRANSIT_GATEWAY_ATTACHMENT_ID, RESOURCE_ID, or RESOURCE_TYPE." (`smithy_query
/// query="doc" shape="GetNetworkRoutesRequest" member="DestinationFilters"`, and the same
/// sentence on `ListCoreNetworkDryRunRoutesRequest$DestinationFilters`). A name outside this
/// set selects on no part of a destination at all, which is a field failure on the member
/// that carried it rather than a route list the filter was silently dropped from.
pub const ROUTE_DESTINATION_FILTER_NAMES: [&str; 3] = [
    "RESOURCE_ID",
    "RESOURCE_TYPE",
    "TRANSIT_GATEWAY_ATTACHMENT_ID",
];

/// The value the destination `destination` carries for the filter `name`, or `None` where it
/// carries none (or `name` is not one of [`ROUTE_DESTINATION_FILTER_NAMES`], which
/// [`check_destination_filters`] has already refused).
pub fn destination_member<'a>(
    destination: &'a NetworkRouteDestination,
    name: &str,
) -> Option<&'a str> {
    match name {
        "RESOURCE_ID" => destination.resource_id.as_deref(),
        "RESOURCE_TYPE" => destination.resource_type.as_deref(),
        "TRANSIT_GATEWAY_ATTACHMENT_ID" => destination.transit_gateway_attachment_id.as_deref(),
        _ => None,
    }
}

/// Check the destination filters a request carries, naming the member `member` they arrived
/// on.
///
/// A filter name that selects on no part of a destination is refused rather than dropped: a
/// caller that misspells one must not be answered a route list selected by fewer filters
/// than it asked for. The LENGTH of every value list is bounded too, before anything is
/// selected: selecting compares each route held against each value a filter carries, so the
/// work is the product of the two, and this is what caps the caller's factor of it — the same
/// bound every other filter of this service carries.
pub fn check_destination_filters(
    member: &str,
    filters: Option<&::std::collections::HashMap<String, Vec<String>>>,
) -> Result<(), ValidationException> {
    let Some(filters) = filters else {
        return Ok(());
    };
    for (name, values) in filters {
        if !ROUTE_DESTINATION_FILTER_NAMES.contains(&name.as_str()) {
            return Err(field_rejection(
                member,
                REASON_FIELD_VALIDATION_FAILED,
                format!(
                    "{name} names no part of a route destination; the filters are {}",
                    ROUTE_DESTINATION_FILTER_NAMES.join(", ")
                ),
            ));
        }
        check_filter_values(member, values)?;
    }
    Ok(())
}

/// Whether the route `route` is selected by the destination filters `filters`.
///
/// A destination filter selects a route reached through at least one destination carrying one
/// of its values: the route is what is reported, so one of its destinations matching is what
/// selects it.
pub fn destination_filters_select(
    route: &NetworkRoute,
    filters: Option<&::std::collections::HashMap<String, Vec<String>>>,
) -> bool {
    filters.is_none_or(|filters| {
        filters.iter().all(|(name, values)| {
            route
                .destinations
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|destination| {
                    destination_member(destination, name)
                        .is_some_and(|held| filter_holds(values, held))
                })
        })
    })
}

/// What a core network route table holds its routes FOR: the segment or the network function
/// group whose attachments propagate into it, which is the one coordinate the two forms of a
/// core network route table differ in.
#[derive(Debug, Clone, Copy)]
pub enum Membership<'a> {
    Segment(&'a str),
    NetworkFunctionGroup(&'a str),
}

/// The routes of one route table, keyed by the prefix each reaches — so the table is in one
/// stable order, a prefix held several ways is held once, and a page token can name a key
/// offset into it — each carrying the type it is held under and the destinations it is
/// reached through.
pub type RouteSet = BTreeMap<String, (&'static str, Vec<NetworkRouteDestination>)>;

/// Whether `attachment` is one of the attachments of the route table of `membership` at
/// `edge_location`, as of `now`: an attachment of that core network which the policy put in
/// that segment or network function group, which sits at that edge, and which is AVAILABLE —
/// an attachment still being created, or one awaiting the acceptance the policy asked for,
/// reaches nothing yet.
fn attached(
    attachment: &AttachmentRecord,
    core_network_id: &str,
    membership: Membership<'_>,
    edge_location: &str,
    now: SystemTime,
) -> bool {
    let joined = match membership {
        Membership::Segment(name) => attachment.segment_name.as_deref() == Some(name),
        Membership::NetworkFunctionGroup(name) => {
            attachment.network_function_group_name.as_deref() == Some(name)
        }
    };
    joined
        && attachment.core_network_id == core_network_id
        && attachment.sits_at(edge_location)
        && attachment.state_at(now) == STATE_AVAILABLE
}

/// The destination one attachment of the route table is reached through.
///
/// The resource the destination reaches is the one the attachment attaches, as that
/// resource's own ARN names it — the same derivation the routing information of a core
/// network makes rather than a second copy kept beside the ARN — and the segment and group it
/// names are the ones the policy put the attachment in.
fn attachment_destination(
    store: &ComAmazonawsNetworkmanagerNetworkmanagerState,
    attachment: &AttachmentRecord,
    edge_location: &str,
) -> NetworkRouteDestination {
    NetworkRouteDestination {
        core_network_attachment_id: Some(attachment.id.clone()),
        // A transit gateway route table is reached over the PEERING its attachment was
        // created on, and the peering leaves an attachment on the gateway side
        // (`TransitGatewayPeering$TransitGatewayPeeringAttachmentId`), which is the transit
        // gateway attachment this destination is reached through. Every other kind attaches a
        // resource that is not an attachment of a transit gateway and names none.
        transit_gateway_attachment_id: match &attachment.detail {
            AttachmentDetail::TransitGatewayRouteTable { peering_id } => store
                .peerings
                .get(peering_id)
                .map(|peering| peering.transit_gateway_peering_attachment_id.clone()),
            _ => None,
        },
        segment_name: attachment.segment_name.clone(),
        network_function_group_name: attachment.network_function_group_name.clone(),
        edge_location: Some(edge_location.to_string()),
        resource_type: arn_resource_kind(&attachment.resource_arn).map(str::to_string),
        resource_id: Some(arn_resource_id(&attachment.resource_arn).to_string()),
    }
}

/// The destination a route learned over a BGP peering is reached through: the Connect
/// attachment the peering is carried over, and the peering itself as the resource the
/// destination reaches — a Connect peer is a network resource of this service
/// ([`CONNECT_PEER_KIND`]), so it is named the way the global network's inventory names it.
fn peer_destination(
    peer: &ConnectPeerRecord,
    attachment: &AttachmentRecord,
) -> NetworkRouteDestination {
    NetworkRouteDestination {
        core_network_attachment_id: Some(attachment.id.clone()),
        transit_gateway_attachment_id: None,
        segment_name: attachment.segment_name.clone(),
        network_function_group_name: attachment.network_function_group_name.clone(),
        edge_location: Some(peer.edge_location.clone()),
        resource_type: Some(CONNECT_PEER_KIND.to_string()),
        resource_id: Some(peer.id.clone()),
    }
}

/// Hold the route `prefix`, of type `route_type`, reached through `destinations`.
///
/// A route table holds ONE route per prefix, so a prefix declared by two `create-route`
/// actions is held once, reached through what both of them name. A prefix the policy declares
/// STATICALLY is held as that static route and a prefix of the same block learned over a
/// peering adds nothing to it: a static route is what the core network's own policy puts in
/// the table, which is why the statics are held first and a propagated prefix one of them
/// already holds is dropped here rather than reported as a second route for the same block.
fn hold(
    routes: &mut RouteSet,
    prefix: &str,
    route_type: &'static str,
    destinations: Vec<NetworkRouteDestination>,
) {
    let held = routes
        .entry(prefix.to_string())
        .or_insert_with(|| (route_type, Vec::new()));
    if held.0 != route_type {
        return;
    }
    held.1.extend(destinations);
}

/// The routes the core network route table of `membership` at `edge_location` holds under the
/// policy `topology` describes, as of `now`.
///
/// Two things put a route in such a table, and nothing else does:
///
/// * the STATIC routes the policy declares for a segment — each `create-route` entry's
///   prefixes, reached through each destination it names. A destination naming an attachment
///   reaches the prefix only while that attachment is one of this table's ([`attached`]), and
///   a destination that names no attachment of it at all — the policy's own `blackhole`, an
///   attachment that has since gone, one of another segment or edge — reaches nothing, which
///   is what leaves the route BLACKHOLE. A network function group's route table holds no
///   static route: a `create-route` entry acts on a `segment` ([`POLICY_SEGMENT`]), so no
///   document declares one for a group.
/// * the prefixes the table's BGP PEERINGS at this edge carry: a Connect peer peers one edge
///   of the core network with an appliance over the inside IP addresses its create named, so
///   each of those prefixes is PROPAGATED into the table of the segment or group the peering's
///   Connect attachment belongs to. A peering carries routes only once its session is up,
///   which is the transition the clock owes the peer.
///
/// What a VPC, a VPN connection or a transit gateway route table an attachment attaches would
/// itself advertise is NOT a route of this table: those prefixes belong to the resource's own
/// service, which this service holds no record of, so none is reported.
pub fn core_network_routes(
    store: &ComAmazonawsNetworkmanagerNetworkmanagerState,
    core_network_id: &str,
    topology: &PolicyTopology,
    membership: Membership<'_>,
    edge_location: &str,
    now: SystemTime,
) -> RouteSet {
    let mut routes: RouteSet = BTreeMap::new();
    if let Membership::Segment(segment) = membership {
        for route in topology.static_routes_of(segment) {
            let destinations: Vec<NetworkRouteDestination> = route
                .destinations
                .iter()
                .filter_map(|destination| store.attachments.get(destination))
                .filter(|attachment| {
                    attached(attachment, core_network_id, membership, edge_location, now)
                })
                .map(|attachment| attachment_destination(store, attachment, edge_location))
                .collect();
            for prefix in &route.destination_cidr_blocks {
                hold(&mut routes, prefix, ROUTE_TYPE_STATIC, destinations.clone());
            }
        }
    }

    for peer in store.connect_peers.values().filter(|peer| {
        peer.core_network_id == core_network_id
            && peer.edge_location == edge_location
            && peer.state_at(now) == STATE_AVAILABLE
    }) {
        let Some(attachment) = store.attachments.get(&peer.connect_attachment_id) else {
            continue;
        };
        if !attached(attachment, core_network_id, membership, edge_location, now) {
            continue;
        }
        for block in &peer.inside_cidr_blocks {
            hold(
                &mut routes,
                block,
                ROUTE_TYPE_PROPAGATED,
                vec![peer_destination(peer, attachment)],
            );
        }
    }
    routes
}

/// The modelled `NetworkRoute` for the route `block` of type `route_type` reached through
/// `destinations`.
///
/// `PrefixListId` stays absent: a route carries one where the prefix it reaches is a managed
/// prefix list's rather than a block of its own, and nothing this service stores puts such a
/// route in a table — a core network's prefix-list association ties a list of Amazon VPC's to
/// the core network and holds none of its entries, and a transit gateway's own route tables
/// are that gateway's — so every route reported carries a block and no list.
///
/// The two members the model binds to the dry-run listing alone ("Only
/// `ListCoreNetworkDryRunRoutes` returns this value", `smithy_query shape=NetworkRoute`) are
/// left at the absent change state and the modelled default; the dry-run listing fills them
/// in from its comparison.
pub fn network_route(
    block: &str,
    route_type: &str,
    destinations: Vec<NetworkRouteDestination>,
) -> NetworkRoute {
    NetworkRoute {
        destination_cidr_block: Some(block.to_string()),
        state: Some(
            if destinations.is_empty() {
                ROUTE_STATE_BLACKHOLE
            } else {
                ROUTE_STATE_ACTIVE
            }
            .to_string(),
        ),
        destinations: Some(destinations),
        prefix_list_id: None,
        r#type: Some(route_type.to_string()),
        is_overlapping_route: false,
        dry_run_change_state: None,
    }
}

/// Which of the blocks `blocks` names OVERLAP another of them: a block that contains, or is
/// contained in, a different block of the same table.
///
/// Two routes for the same prefix cannot both be in a table — a table holds one route per
/// prefix ([`hold`]) — so an overlap is always between two DIFFERENT blocks, one of which
/// covers the other. A block this service cannot read as a prefix ([`prefix`]) overlaps
/// nothing: it names no range to compare.
///
/// Every block is compared with every other, which the caller does not get to choose the size
/// of: a table's blocks are the prefixes one segment's `create-route` actions declare plus the
/// inside addresses of its peerings, and both are bounded where they are stored — by the caps
/// [`validate_policy_document`] puts on a document ([`MAX_POLICY_SEGMENT_ACTIONS`] actions of
/// [`MAX_POLICY_ROUTE_PREFIXES`] prefixes each) and by
/// [`MAX_INSIDE_CIDR_BLOCKS_PER_CONNECT_PEER`] per peer.
pub fn overlapping_blocks<'a>(blocks: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let read: Vec<(&str, IpNet)> = blocks
        .into_iter()
        .filter_map(|block| prefix(block).map(|net| (block, net)))
        .collect();
    read.iter()
        .filter(|(_, net)| {
            read.iter().any(|(_, other)| {
                other != net && (other.contains(net) || net.contains(other))
            })
        })
        .map(|(block, _)| (*block).to_string())
        .collect()
}
