// SPDX-License-Identifier: CC0-1.0

//! The address a DB cluster or DB instance publishes when its DATA PLANE is an AWS API this
//! emulator serves at its OWN endpoint, rather than a native engine wire on a listener of
//! its own.
//!
//! A cluster's `Endpoint` is "the connection endpoint for the primary instance of the DB
//! cluster" and its `Port` is "the port that the database engine is listening on". For the
//! engines whose native wire this emulator speaks the pair is the resource's own listener
//! ([`super::data_plane`]): the host it is bound to and the port it was assigned. An Amazon
//! Neptune cluster's data plane is not a native wire at all: it is the graph API (restJson1,
//! signing name `neptune-db`), which has no regional endpoint of its own and is addressed at
//! the cluster's connection endpoint and nowhere else — and this emulator serves that API on
//! its own endpoint. Such a cluster therefore publishes the HOST this process is reached at,
//! for every one of its endpoints — its two members and each custom endpoint in front of it —
//! because a name published under the engine's AWS DNS domain
//! ([`super::endpoint_domain`]) resolves to nothing here and would be no connection endpoint
//! at all.
//!
//! Its `Port` is that address's too. `Port` is "the port that the database engine is
//! listening on", and `Endpoint` carries no port of its own, so the two members together are
//! the ONE address a client dials — `https://<Endpoint>:<Port>` is the only address any of
//! the graph API's operations can be reached at. A port nothing answers on, published beside
//! a host that does, is therefore no connection endpoint at all: a client doing exactly the
//! documented thing is sent to an address that refuses the connection. The port the CREATE
//! configured is kept on the resource ([`super::DbClusterRecord::port`]) and is what a
//! modification moves and what a cluster this emulator answers no plane for publishes; a
//! cluster whose plane this emulator DOES answer publishes the port of the address it answers
//! it at ([`super::DbClusterRecord::published_port`]) — the core owns the port its listeners
//! and its own data port are bound on (`vendor/server/src/listeners.rs` takes no port from a
//! service), so that is the only port such a plane can be reached on. It is the same reading
//! a cluster served a native engine WIRE already follows, where the port published is the
//! listener's and not the configured one.
//!
//! WHICH address is this emulator's own is the tree's one reading of that question
//! (`service_common::data_plane_addressing::reached_emulator_host_and_port`), so this
//! service writes no second rule for it; what lives here is only which engines are served
//! that way.

use super::{ServedEndpoint, NEPTUNE_ENGINE};

/// Whether the data plane of `engine` is an AWS API this emulator serves at its own
/// endpoint instead of a native wire of its own.
///
/// Amazon Neptune's is: `CreateDBCluster$Engine` accepts `neptune`, and a Neptune cluster's
/// graph queries, bulk loader, statistics, ML endpoints and fast reset are all operations
/// of its data-plane API, which this emulator serves.
#[must_use]
pub fn engine_data_plane_is_an_api(engine: &str) -> bool {
    engine.eq_ignore_ascii_case(NEPTUNE_ENGINE)
}

/// The HOST this request reached this emulator at: the address a resource whose plane this
/// process serves publishes, rather than a name in a zone AWS serves.
///
/// One reading for every such member of this service ([`api_plane_endpoint`] composes the
/// same address with the port beside it), so no two resources answer a different question
/// about which address is this emulator's own.
///
/// `None` for an emulator served on no port that no request addressed directly — an
/// in-process call with no socket behind it, and a call addressed to a host AWS itself
/// publishes — where there is no address of this process to publish at all.
#[must_use]
pub fn reached_emulator_host(ctx: &::smithy_server_runtime::OperationContext<'_>) -> Option<String> {
    ::service_common::data_plane_addressing::reached_emulator_host_and_port(
        ctx.parts(),
        ctx.endpoint().as_str(),
    )
    .map(|(host, _)| host)
}

/// The address a cluster or instance running `engine` publishes, for an engine whose data
/// plane this emulator serves as an API at its own endpoint: the HOST and the PORT this
/// request reached this emulator at, which is the whole address that plane is answered at —
/// the pair a client composes out of the resource's endpoint and its `Port`
/// ([`super::DbClusterRecord::published_port`]), and the single `Endpoint` string of a custom
/// endpoint, which has no port member of its own.
///
/// `None` for an engine whose data plane is a native wire (the resource's own listener is
/// its address), and for an emulator served on no port at all that no request addressed
/// directly — an in-process call with no socket behind it, where there is no address of this
/// process to publish, so the resource keeps its AWS DNS-form endpoint and its configured
/// port.
#[must_use]
pub fn api_plane_endpoint(
    engine: &str,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> Option<ServedEndpoint> {
    if !engine_data_plane_is_an_api(engine) {
        return None;
    }
    let (host, port) = ::service_common::data_plane_addressing::reached_emulator_host_and_port(
        ctx.parts(),
        ctx.endpoint().as_str(),
    )?;
    Some(ServedEndpoint {
        host,
        port: i32::from(port),
    })
}
