// SPDX-License-Identifier: CC0-1.0

//! The DATA PLANE of a cluster: the socket a client of a MemoryDB cluster connects to, the
//! keyspace behind it, and the address the control plane publishes for it.
//!
//! An endpoint a service advertises is an address the service ANSWERS on. A name under
//! MemoryDB's own DNS zone resolves to nothing on the machine this emulator runs on, so a
//! cluster that reported one published an address no client could reach — the one thing a
//! published endpoint must never be. So every cluster this emulator creates is given a
//! socket of the EMULATOR's own, opened through the core (`engine.listeners()`, which owns
//! the socket, the bind interface, the port range, the TLS certificate and the connection
//! caps), and what `Cluster$ClusterEndpoint` — and every `Node$Endpoint` of the cluster —
//! reports is an address that socket is reached at: this cluster's own address in the
//! loopback block the socket is dialable on ([`own_cluster_address`]), carrying the port the
//! cluster's engine listens on. A client dials exactly what it was told, and what answers
//! there is the RESP server [`resp_session`] serves out of the cluster's own keyspace.
//!
//! ONE socket per cluster, serving the cluster's one keyspace: a MemoryDB cluster's nodes
//! read and write one data set, so a connection to any of its endpoints reaches the same
//! engine, and each node endpoint reports the address that engine answers at rather than a
//! second address nothing is listening on. Which shard serves which slots is still the
//! cluster's own layout, which a cluster-aware client discovers through `CLUSTER`
//! ([`cluster_shard_routing`]).
//!
//! The wire follows the cluster's own `TLSEnabled`: a cluster with in-transit encryption is
//! served TLS-from-the-first-byte, which is how a Valkey / Redis OSS client connects to one
//! (`engine.listeners().tcp`), and a cluster without it is served in the clear
//! (`tcp_plaintext`).
//!
//! The same RESP server also answers the connections an IN-PROCESS client of this emulator
//! opens to the published address ([`::service_common::dialable_data_planes`]): a MemoryDB
//! cluster endpoint is reachable only from inside the VPC the cluster was placed in, so the
//! client that reads the endpoint out of the control plane and dials it is code this
//! emulator itself runs — the handler of a function attached to that VPC — and what answers
//! it is this cluster's own server over this cluster's own keyspace.
//!
//! The socket's life is the cluster's: the handle lives on the store under the cluster's own
//! name, and dropping it (the delete) closes the port and severs every connection on it.
//!
//! The PROTOCOL itself is not implemented here. The RESP framing, the command catalog, the
//! bounded keyspace and the reading of a Valkey / Redis OSS ACL access string are
//! implemented once in this tree, by the ElastiCache crate's data plane, and a MemoryDB
//! cluster runs the same engine over the same wire — so this module drives those modules
//! and adds only what is MemoryDB's own: which cluster a socket serves, which ACL governs
//! it, which users that ACL holds, and the engine identity the control plane published.

mod resp_session;

use std::collections::BTreeMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};

use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::access_control::AccessRules;
use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::keyspace::{Keyspace, Limits};
use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::slot_routing::{
    RoutedNode, ShardRouting,
};

/// The SigV4 signing name of this service, which is what the register of the data planes
/// this emulator serves names as the service answering at an address this service opened a
/// listener at (`smithy_query(query="service_info")`: `sigv4Name: memorydb`).
const SIGNING_NAME: &str = "memorydb";

/// The keyspace handle shared between the cluster's data plane and every session on its
/// socket.
pub type SharedKeyspace = Arc<Mutex<Keyspace>>;

/// Lock a keyspace, recovering from a poisoned lock the way the engine's own state handle
/// does: one session that panicked must not wedge the cluster for every later client.
pub fn lock_keyspace(keyspace: &SharedKeyspace) -> std::sync::MutexGuard<'_, Keyspace> {
    keyspace.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The address one cluster's own socket answers on, as the control plane publishes it.
///
/// The port comes from the core listener and the host from the interface the core bound it
/// on, never from a `format!` of a service hostname: it is an address a client of this
/// emulator can reach the cluster at — one a connection to that socket is accepted at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedEndpoint {
    pub host: String,
    pub port: i32,
}

/// One cluster's data plane, as the store holds it: the keyspace, and the socket's handle.
///
/// Dropping it closes the port, so it is held for exactly as long as the cluster it belongs
/// to.
pub struct ClusterDataPlane {
    /// The address this cluster answers on, which the control plane publishes.
    endpoint: ServedEndpoint,
    /// The cluster's data. Shared with every session on the socket.
    keyspace: SharedKeyspace,
    /// The socket itself. Never read: it is held because dropping it closes the port.
    _listener: ::emulator_server::ResourceListener,
    /// The record that makes the published address one an IN-PROCESS client of this
    /// emulator can open a RESP session on — the same RESP server as the socket's, over
    /// this same keyspace. Never read: it is held because dropping it withdraws the
    /// address, exactly as dropping the listener closes the port. `None` on an engine that
    /// vends no such register.
    _dialable: Option<::service_common::dialable_data_planes::OpenedPlanes>,
}

impl std::fmt::Debug for ClusterDataPlane {
    /// Everything about this record that is not a live socket: where it answers and how
    /// much its keyspace holds. `ResourceListener` is not `Debug`.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ClusterDataPlane")
            .field("endpoint", &self.endpoint)
            .field("used_bytes", &lock_keyspace(&self.keyspace).used_bytes())
            .finish_non_exhaustive()
    }
}

impl ClusterDataPlane {
    /// The address a client reaches this cluster at.
    pub fn endpoint(&self) -> &ServedEndpoint {
        &self.endpoint
    }

    /// The cluster's keyspace, for a caller that reads or writes the data itself.
    pub fn keyspace(&self) -> &SharedKeyspace {
        &self.keyspace
    }
}

/// The sockets this emulator has open for its clusters, keyed by the cluster they serve.
///
/// Kept beside the cluster records rather than on them, because a record is a cloneable
/// value and a live socket is not. The key is the cluster's stored (folded) name, so there
/// is exactly one entry per served cluster.
#[derive(Debug, Default)]
pub struct ClusterDataPlanes {
    open: BTreeMap<String, ClusterDataPlane>,
}

impl ClusterDataPlanes {
    /// The data plane of the cluster `cluster_name`, if this emulator opened one for it.
    pub fn get(&self, cluster_name: &str) -> Option<&ClusterDataPlane> {
        self.open.get(cluster_name)
    }

    /// Hold `plane` as the data plane of `cluster_name`, closing whatever was held for it
    /// before.
    pub fn insert(&mut self, cluster_name: &str, plane: ClusterDataPlane) {
        self.open.insert(cluster_name.to_string(), plane);
    }

    /// Close the data plane of `cluster_name`: the port and every connection on it go with
    /// the handle.
    pub fn remove(&mut self, cluster_name: &str) -> Option<ClusterDataPlane> {
        self.open.remove(cluster_name)
    }

    /// How many sockets are open, which is what bounds this map: one per served cluster.
    pub fn len(&self) -> usize {
        self.open.len()
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    /// The clusters this emulator holds a socket for, by name.
    pub fn names(&self) -> Vec<String> {
        self.open.keys().cloned().collect()
    }
}

/// The ONE reading of a credential this emulator holds for a cluster's user: the digest the
/// tree already reads one as.
///
/// A cluster that authenticates a client has to be able to check what the client sent, and a
/// user's password is never read back by any operation — so what is kept is a one-way digest
/// of it and not the secret: enough to answer an `AUTH`, and nothing a reader of this
/// emulator's state could use as a credential.
pub fn credential_digest(secret: &str) -> String {
    ::service_com_amazonaws_elasticache_amazonelasticachev9::state::credential_digest(secret)
}

/// What a session on a cluster's socket is judged by, read off the store on every command —
/// so a change the control plane makes while a session is open (a user's access string
/// narrowed, a member taken out of the ACL, the cluster deleted) is in force on the next
/// command that session sends.
#[derive(Debug, Clone, Default)]
pub struct ClusterFacts {
    /// Whether the cluster this socket was opened for is still there.
    pub exists: bool,
    /// The engine the cluster runs, as `Cluster$Engine` reports it.
    pub engine: String,
    /// The engine version, as `Cluster$EngineVersion` reports it: what a client reads as
    /// `redis_version`.
    pub engine_version: String,
    /// The ACL governing the cluster, as `Cluster$ACLName` reports it: whose members are the
    /// users a session may authenticate as.
    pub acl_name: String,
    /// What the cluster's keyspace may grow to. This emulator's own ceiling: MemoryDB
    /// publishes no per-node memory figure through its API, so nothing of the control plane
    /// decides it.
    pub limits: Limits,
}

/// The cluster `cluster_name` as it is now, for the session serving one of its connections.
pub fn cluster_facts(
    store: &super::ComAmazonawsMemorydbAmazonmemorydbState,
    cluster_name: &str,
) -> ClusterFacts {
    let Some(cluster) = store.clusters.get(cluster_name) else {
        return ClusterFacts::default();
    };
    ClusterFacts {
        exists: true,
        // The engine identity the CONTROL PLANE serializes, so `HELLO` and `INFO` cannot
        // disagree with `DescribeClusters`. A cluster created without either member runs
        // the newest line of this service's own published catalog, which is also what the
        // catalog answers a caller asking what the service offers.
        engine: cluster
            .engine
            .clone()
            .unwrap_or_else(|| newest_engine_line().engine.to_string()),
        engine_version: cluster
            .engine_version
            .clone()
            .unwrap_or_else(|| default_engine_version(cluster.engine.as_deref())),
        acl_name: cluster.acl_name.clone(),
        limits: Limits::default(),
    }
}

/// The newest engine line this service publishes ([`super::ENGINE_VERSIONS`]), which is what
/// a cluster created without an `Engine` runs.
fn newest_engine_line() -> super::EngineVersion {
    // The catalog is a non-empty constant; the fallback keeps this panic-free rather than
    // standing for a line the service offers.
    super::ENGINE_VERSIONS
        .last()
        .copied()
        .unwrap_or(super::EngineVersion {
            engine: super::ENGINE_VALKEY,
            major: 0,
            minor: 0,
            patch: 0,
        })
}

/// The `<major>.<minor>` version a cluster created without an `EngineVersion` runs: the
/// newest release of its own engine in this service's published catalog, so the version a
/// session reports is one the catalog offers.
fn default_engine_version(engine: Option<&str>) -> String {
    let newest = engine
        .and_then(|engine| {
            super::ENGINE_VERSIONS
                .iter()
                .rfind(|line| line.engine == engine)
                .copied()
        })
        .unwrap_or_else(newest_engine_line);
    format!("{}.{}", newest.major, newest.minor)
}

/// The cluster's shards and their nodes, as a cluster-aware client discovers them: the slot
/// range each shard serves, out of the cluster's stored layout, and the address each of its
/// nodes answers at — which is this plane's own, because one socket serves the cluster's
/// whole keyspace.
///
/// Built only for the `CLUSTER` commands that report it, so an ordinary command on a cluster
/// of many shards walks no layout.
pub fn cluster_shard_routing(
    store: &super::ComAmazonawsMemorydbAmazonmemorydbState,
    cluster_name: &str,
) -> Vec<ShardRouting> {
    let Some(cluster) = store.clusters.get(cluster_name) else {
        return Vec::new();
    };
    let host = cluster.endpoint_address.clone();
    let port = cluster.port;
    cluster
        .shards
        .iter()
        .map(|shard| ShardRouting {
            node_group_id: shard.name.clone(),
            slots: shard_slots(&shard.slots),
            nodes: shard
                .nodes
                .iter()
                .enumerate()
                .map(|(index, node)| RoutedNode {
                    // The node's own name in the control plane, which is what names it in
                    // the engine's own node list too.
                    cache_cluster_id: node.name.clone(),
                    host: host.clone(),
                    port,
                    // The first node of a shard holds its primary role, which is the order
                    // the layout stores them in.
                    primary: index == 0,
                })
                .collect(),
        })
        .collect()
}

/// The first and last slot of a stored shard's `Slots` ("`<first>-<last>`"), which is the
/// form the layout writes and the pair a discovery reply reports.
fn shard_slots(slots: &str) -> (u16, u16) {
    let (first, last) = slots.split_once('-').unwrap_or((slots, slots));
    (
        first.trim().parse().unwrap_or(0),
        last.trim().parse().unwrap_or(0),
    )
}

/// WHO a session is: the user it acts as, and what that user may do.
#[derive(Debug, Clone)]
pub struct SessionIdentity {
    pub user_name: String,
    pub rules: AccessRules,
}

/// The identity a session that has NOT authenticated acts as: the `default` user, when the
/// cluster's ACL holds it and it can be used without a credential.
///
/// A MemoryDB cluster governed by the built-in `open-access` ACL serves its clients as that
/// user, which is what makes such a cluster usable with no `AUTH` at all. A cluster whose
/// ACL does not hold a usable `default` user serves nothing until a session authenticates,
/// which is the engine's own `NOAUTH`.
pub fn default_identity(
    store: &super::ComAmazonawsMemorydbAmazonmemorydbState,
    facts: &ClusterFacts,
) -> Option<SessionIdentity> {
    let user = acl_member(store, &facts.acl_name, super::DEFAULT_USER_NAME)?;
    let rules = AccessRules::parse(&user.access_string);
    let usable_without_a_credential =
        user.authentication_type == super::NO_PASSWORD_AUTHENTICATION || rules.no_password;
    (rules.enabled && usable_without_a_credential).then(|| SessionIdentity {
        user_name: user.name.clone(),
        rules,
    })
}

/// The identity an `AUTH <user> <secret>` on this cluster makes a session, or `None` when
/// that pair authenticates nobody.
///
/// WHICH users a cluster has is its ACL's membership, so a user the cluster's ACL does not
/// hold authenticates on it however correct its credential is. HOW a user authenticates is
/// its own `Authentication$Type`: a password user is authenticated by a secret whose digest
/// is one of the digests stored for it, and a `no-password` user (or one whose access string
/// carries `nopass`) by any secret. An `off` user is refused whatever it sent.
pub fn authenticate_cluster_user(
    store: &super::ComAmazonawsMemorydbAmazonmemorydbState,
    facts: &ClusterFacts,
    user_name: &str,
    secret: &str,
) -> Option<SessionIdentity> {
    let user = acl_member(store, &facts.acl_name, user_name)?;
    let rules = AccessRules::parse(&user.access_string);
    if !rules.enabled {
        return None;
    }
    let accepted = match user.authentication_type.as_str() {
        password_less if password_less == super::NO_PASSWORD_AUTHENTICATION => true,
        _ => rules.no_password || user.password_digests.contains(&credential_digest(secret)),
    };
    accepted.then(|| SessionIdentity {
        user_name: user.name.clone(),
        rules,
    })
}

/// The user named `user_name` that the ACL `acl_name` holds, or `None` when that ACL does
/// not hold one.
///
/// The membership is the ACL's own, read through the store on every `AUTH`, so a user taken
/// out of the ACL stops authenticating on the clusters that ACL governs.
fn acl_member<'store>(
    store: &'store super::ComAmazonawsMemorydbAmazonmemorydbState,
    acl_name: &str,
    user_name: &str,
) -> Option<&'store super::StoredUser> {
    let folded = super::fold_name(user_name);
    let acl = store.acls.get(acl_name)?;
    acl.user_names
        .iter()
        .find(|member| **member == folded)
        .and_then(|member| store.users.get(member))
}

/// Open the socket the cluster `cluster_name` is served on and publish its address on the
/// cluster's record, so the endpoint `DescribeClusters` reports is one a client can reach.
///
/// Called by the create once the record is stored. Does nothing for a cluster that already
/// has a socket, or on an engine that vends no listeners (and could open none) — in which
/// case the cluster keeps the name MemoryDB's own zone would carry, because a plane that
/// could not be opened must not be reported as served.
pub async fn serve_cluster<Eng: Send + Sync + 'static>(
    engine: &Eng,
    state: &::engine::ServiceState<super::ComAmazonawsMemorydbAmazonmemorydbState>,
    cluster_name: &str,
) {
    let (tls, engine_port) = {
        let store = state.lock();
        let Some(cluster) = store.clusters.get(cluster_name) else {
            return;
        };
        if store.data_planes.get(cluster_name).is_some() {
            return;
        }
        (
            super::tls_enabled_or_default(cluster.tls_enabled),
            cluster.port,
        )
    };
    let Some(plane) =
        open_cluster_data_plane(engine, state, cluster_name, tls, engine_port, None).await
    else {
        return;
    };
    let mut store = state.lock();
    // The store was NOT held while the socket was opened, so the cluster may have left in
    // the meantime — a delete imposes no status precondition, so it removes a cluster that
    // is still `creating`. A socket held for a cluster that is gone is a port nothing would
    // ever close again (the delete that would close it has already run and found no entry),
    // so the plane is DROPPED here rather than inserted, which closes it. The same guard
    // bounds the map by the number of clusters the store may hold, which is what bounds the
    // sockets this emulator keeps open: one per cluster that exists, and the cluster store
    // is itself capped.
    let held = store.data_planes.get(cluster_name).is_some();
    if held || !store.clusters.contains_key(cluster_name) {
        // The register of served addresses is taken LAST, which dropping the plane does, so
        // this service's own guard is released first.
        drop(store);
        drop(plane);
        return;
    }
    store.data_planes.insert(cluster_name, plane);
    publish_cluster_endpoint(&mut store, cluster_name);
}

/// Publish the address the data plane of `cluster_name` answers at onto the cluster's own
/// record: its configuration endpoint and every node endpoint
/// ([`super::StoredCluster::publish_served_endpoint`]).
///
/// Called when the socket is opened, and again by any operation that RE-LAYS the cluster's
/// nodes (a reshape), so a node list rebuilt after the socket was opened still reports the
/// address the cluster is reached at. Does nothing for a cluster this emulator serves no
/// data plane for, which keeps the name MemoryDB's own zone would carry.
pub fn publish_cluster_endpoint(
    store: &mut super::ComAmazonawsMemorydbAmazonmemorydbState,
    cluster_name: &str,
) {
    let Some(endpoint) = store
        .data_planes
        .get(cluster_name)
        .map(|plane| plane.endpoint().clone())
    else {
        return;
    };
    if let Some(cluster) = store.clusters.get_mut(cluster_name) {
        cluster.publish_served_endpoint(&endpoint);
    }
}

/// Close the data plane of `cluster_name`: the port, every connection on it and the
/// keyspace behind it go with the handle, which is what deleting a cluster does to its
/// nodes' sockets.
pub fn close_cluster_data_plane(
    store: &mut super::ComAmazonawsMemorydbAmazonmemorydbState,
    cluster_name: &str,
) {
    store.data_planes.remove(cluster_name);
    // And every socket whose cluster is no longer in the store, whichever path removed it:
    // a port held for a cluster that does not exist is one nothing else would ever close,
    // so the sockets this emulator keeps open stay bounded by the clusters it holds.
    let orphaned: Vec<String> = store
        .data_planes
        .names()
        .into_iter()
        .filter(|name| !store.clusters.contains_key(name))
        .collect();
    for name in orphaned {
        store.data_planes.remove(&name);
    }
}

/// Open the socket one cluster is served on, and report the address it answers at — `None`
/// when this engine vends no listeners or the core could not bind.
///
/// `tls` chooses the wire, as the cluster's own `TLSEnabled` does: a cluster with in-transit
/// encryption is served TLS-from-the-first-byte (`engine.listeners().tcp`), which is how a
/// Valkey / Redis OSS client connects to one, and a cluster without it is served in the
/// clear (`tcp_plaintext`). The core owns the socket, the bind interface, the port range,
/// the certificate and the connection caps in both cases.
///
/// `keyspace` is the data the socket serves; `None` starts it empty.
///
/// `engine_port` is the port the cluster's own `Port` names — "The port number on which each
/// of the nodes accepts connections" — which is the port the control plane publishes beside
/// the host, because what a client is told the engine listens on is the engine's and not the
/// port the core happened to assign this socket.
///
/// The address the socket answers on is also recorded as one this emulator serves in process
/// ([`::service_common::dialable_data_planes`]), so a client of this emulator that cannot
/// open a host socket — the code of a function attached to the cluster's VPC, which is the
/// vantage point a MemoryDB cluster endpoint is reachable from — opens its connection to the
/// published address and is served by this same RESP server. BOTH addresses are recorded:
/// the socket's own, and the pair the control plane publishes ([`own_cluster_address`]).
pub async fn open_cluster_data_plane<Eng: Send + Sync + 'static>(
    engine: &Eng,
    state: &::engine::ServiceState<super::ComAmazonawsMemorydbAmazonmemorydbState>,
    cluster_name: &str,
    tls: bool,
    engine_port: i32,
    keyspace: Option<SharedKeyspace>,
) -> Option<ClusterDataPlane> {
    let shared = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()?;
    let listeners = shared.listeners();
    let keyspace = keyspace.unwrap_or_else(|| Arc::new(Mutex::new(Keyspace::default())));
    // ONE RESP server per cluster, served at BOTH ends of its address: the socket the core
    // accepts a client's connections on, and the connections an IN-PROCESS client of this
    // emulator opens to the address the control plane publishes. Both are the same server
    // over the same keyspace.
    let served = Arc::new(resp_session::RespWire::new(resp_session::ClusterSocket {
        state: state.clone(),
        cluster_name: cluster_name.to_string(),
        keyspace: Arc::clone(&keyspace),
        next_connection_id: Arc::new(AtomicU64::new(1)),
    }));
    // The handshake an in-process connection meets at byte 0: a cluster with in-transit
    // encryption is terminated by the CORE on its socket, so the core's own server runs the
    // handshake on the pipe too; a cluster served in the clear negotiates nothing.
    let upgrader = if tls { listeners.tls_upgrader().ok() } else { None };
    // A cluster whose TLS the core could not prepare at all is served on its SOCKET only: a
    // plaintext plane recorded for an address a client opens a handshake on would answer
    // that handshake with RESP bytes instead of failing cleanly.
    let in_process = !tls || upgrader.is_some();
    let handler = ::service_common::dialable_data_planes::SharedHandler(Arc::clone(&served));
    // Opened on a task of its OWN, so a runtime that cannot bind a socket at all — one built
    // with no IO driver, which is what a host driving this emulator in process may hand a
    // request — leaves this create without an address of its own instead of taking the
    // request down with it.
    let opened = ::tokio::spawn(async move {
        match tls {
            true => listeners.tcp(handler).await.ok(),
            false => listeners.tcp_plaintext(handler).await.ok(),
        }
    })
    .await;
    let listener = opened.ok().flatten()?;
    // The address the CORE says the listener is dialable at, read through the one shared
    // reading of it: a wildcard bind has no single address to dial and is published as
    // loopback, and an IPv6 bind keeps its brackets.
    let authority = ::service_common::data_plane_addressing::listener_authority(&listener);
    let host = ::service_common::data_plane_addressing::host_only(&authority).to_string();
    let port = ::service_common::data_plane_addressing::addressed_port(Some(&authority))
        .unwrap_or_else(|| i32::from(listener.port()));
    // WHAT the control plane publishes: this cluster's OWN address in the loopback block the
    // socket is dialable on, carrying the port the cluster's engine listens on
    // ([`own_cluster_address`]) — a MemoryDB cluster endpoint is reached from inside the
    // cluster's VPC, and the port a client is told the engine listens on is the engine's. A
    // bind this emulator has no second address of that family for keeps the socket's own
    // address and port, which is the pair a connection to it is accepted at.
    let endpoint = match own_cluster_address(&host, port) {
        Some(address) => ServedEndpoint {
            host: address,
            port: engine_port,
        },
        None => ServedEndpoint {
            host: host.clone(),
            port,
        },
    };
    // The published pair, as an address of this same server, beside the socket's own: a
    // client is handed that pair and opens its connection to it, so it has to be one this
    // cluster answers at.
    let published_authority = (endpoint.host != host || endpoint.port != port)
        .then(|| u16::try_from(endpoint.port).ok())
        .flatten()
        .map(|port| {
            ::service_common::data_plane_addressing::host_port_authority(&endpoint.host, port)
        });
    let authorities: Vec<String> = [Some(authority), published_authority]
        .into_iter()
        .flatten()
        .collect();
    // The published address is now recorded as one this emulator SERVES, so an in-process
    // client dialling it reaches this cluster's own RESP server instead of being answered as
    // a client of an address nothing listens at. The record goes with the handle, exactly as
    // the port goes with the listener.
    let dialable = in_process
        .then(|| ::service_common::dialable_data_planes::DialablePlanes::of(engine))
        .flatten()
        .map(|planes| {
            let plane = ::service_common::dialable_data_planes::served_in_process(served, upgrader);
            planes.opening(authorities, SIGNING_NAME, &plane)
        });
    Some(ClusterDataPlane {
        endpoint,
        keyspace,
        _listener: listener,
        _dialable: dialable,
    })
}

/// The address ONE cluster of this emulator is published at: its own address in the IPv4
/// loopback block the core bound its socket on, which is unique to this cluster because it
/// is derived from the port the core assigned that socket.
///
/// A MemoryDB cluster runs in the subnets of its subnet group and is reachable only from
/// inside that VPC — on AWS at the addresses of the interfaces its nodes hold there. This
/// emulator's listeners are all bound on the one interface the operator chose, so a cluster
/// cannot be given a socket of its own on an address of its own; what it is given instead is
/// its own address out of the `127.0.0.0/8` block RFC 1122 reserves for host loopback,
/// derived from its own port so that it is unique per cluster and the same on every read.
///
/// That address is one a connection to THIS cluster is accepted at, because this cluster's
/// own plane is recorded as answering there: [`open_cluster_data_plane`] records the RESP
/// server under the address the control plane publishes for it as well as under the socket's
/// own, and the client of a VPC-only cluster endpoint is code this emulator itself runs
/// inside that VPC, which opens its connections through that register. A socket of the host
/// reaches it as well wherever the core's bind takes every local address of the interface
/// (`0.0.0.0`, `::`).
///
/// `host` is the address the socket is dialable at: `None` for one outside the IPv4 loopback
/// block — a routable bind, or an IPv6 one — where this emulator has no second address of
/// that same interface and family to give a cluster, so the cluster keeps the address and
/// port its own socket answers on.
fn own_cluster_address(host: &str, port: i32) -> Option<String> {
    let dialable: ::std::net::IpAddr = host.trim_matches(['[', ']']).parse().ok()?;
    if !matches!(dialable, ::std::net::IpAddr::V4(address) if address.is_loopback()) {
        return None;
    }
    let port = u16::try_from(port).ok()?;
    Some(format!("127.0.{}.{}", port >> 8, port & 0xff))
}
