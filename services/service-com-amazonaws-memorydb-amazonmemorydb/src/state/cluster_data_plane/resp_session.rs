// SPDX-License-Identifier: CC0-1.0

//! The SESSION a client has on a cluster's socket: the RESP server itself.
//!
//! One of these runs per accepted connection. It reads commands off the connection, decides
//! what the session may do — which cluster it reached, which user it is, and whether that
//! user may run this command on these keys — and answers out of the cluster's keyspace.
//! The core owns the socket, the TLS, the idle timeout and the connection caps; this owns
//! only the protocol.
//!
//! The protocol itself is the tree's one implementation of it: the framing, the command
//! catalog, the keyspace the commands run against and the reading of a Valkey / Redis OSS
//! ACL access string come from the ElastiCache crate's data plane, because a MemoryDB
//! cluster runs the same engine over the same wire. What is MemoryDB's own and lives here is
//! WHO a session is (the users the cluster's ACL holds) and WHAT the cluster is (the engine
//! identity, the shard layout and the parameters the control plane published for it).
//!
//! Every fact a session is judged by is read from the STORE on each command rather than
//! captured when the connection was accepted, so a change the control plane makes while a
//! session is open — a user's access string narrowed, a member removed from the ACL, the
//! cluster deleted — is in force on the next command that session sends.
//!
//! # Bounds
//!
//! * the buffer one connection may fill is capped (`resp_frame::MAX_COMMAND_BYTES`), and a
//!   connection past it is answered a protocol error and closed;
//! * one read is at most [`READ_CHUNK`] bytes;
//! * the keyspace behind every command is itself bounded;
//! * the connection's idle timeout, its lifetime and the cap on how many may be open are
//!   the CORE's, which owns the socket.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use ::emulator_server::{ListenerConn, NativeHandler};
use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::access_control::AccessRules;
use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::commands;
use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::keyspace::glob_matches;
use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::resp_frame::{
    encoded, next_command, FrameError, Reply,
};
use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::slot_routing;
use ::tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{ClusterFacts, SharedKeyspace};

/// How many bytes one read off a connection takes at most.
const READ_CHUNK: usize = 16 * 1024;

/// The protocol version this server speaks, which is the one a `HELLO` may ask for.
const PROTOCOL_VERSION: i64 = 2;

/// What a MemoryDB cluster's engine names ITSELF in the `HELLO` handshake, whichever engine
/// the control plane reports for the cluster.
///
/// MemoryDB serves a Redis-OSS-compatible server on every cluster, so the `server` field of
/// the handshake carries that one name on a Valkey cluster exactly as on a Redis OSS one — a
/// client fingerprinting the handshake is told the protocol family it is speaking, and not
/// which engine line the control plane provisioned. WHICH family that is, a client reads off
/// `INFO`'s own family-version line ([`Session::info`]).
const HANDSHAKE_SERVER_NAME: &str = crate::state::ENGINE_REDIS;

/// The commands this plane serves BESIDE the ones the shared catalog carries
/// ([`commands::CATALOG`]), each with the arity, key list and ACL categories the engine's own
/// record gives it.
///
/// `ACL` is the container command through which a client asks the engine about the access
/// control it is subject to. A MemoryDB cluster's ACL is the CONTROL plane's (`CreateACL` /
/// `UpdateACL`), so the subcommands that would edit it are not served; the one that reports
/// what the SESSION is subject to is, which is what a client confirms its identity with
/// after an `AUTH`.
const OWN_COMMANDS: &[commands::CommandSpec] = &[commands::CommandSpec {
    name: "acl",
    arity: -2,
    write: false,
    keys: None,
    categories: &["slow"],
}];

/// What every session on one cluster's socket is served from.
#[derive(Clone)]
pub struct ClusterSocket {
    /// The store, so each command is judged against the cluster as it is NOW.
    pub state: ::engine::ServiceState<crate::state::ComAmazonawsMemorydbAmazonmemorydbState>,
    /// Which cluster this socket serves, by its stored name.
    pub cluster_name: String,
    /// The cluster's data.
    pub keyspace: SharedKeyspace,
    /// The id the next connection on this socket reports as its `CLIENT ID`.
    pub next_connection_id: Arc<AtomicU64>,
}

impl ClusterSocket {
    /// The cluster as it is now: what the session's next command is judged against.
    fn facts(&self) -> ClusterFacts {
        super::cluster_facts(&self.settled_store(), &self.cluster_name)
    }

    /// The store with every change the CLOCK owes already materialised.
    ///
    /// A create or an update leaves the status it accepted owed by the clock; that change is
    /// due at its instant whether or not a control-plane read noticed it, so a session is
    /// judged against the cluster, the ACL and the users of THIS moment rather than the ones
    /// that were current when somebody last described them. It is the one write a session
    /// makes to the control plane's state.
    fn settled_store(
        &self,
    ) -> ::std::sync::MutexGuard<'_, crate::state::ComAmazonawsMemorydbAmazonmemorydbState> {
        let mut store = self.state.lock();
        store.settle(Instant::now());
        store
    }
}

/// The RESP server one cluster's socket answers with.
pub struct RespWire {
    socket: ClusterSocket,
}

impl RespWire {
    pub fn new(socket: ClusterSocket) -> Self {
        Self { socket }
    }
}

impl NativeHandler for RespWire {
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let socket = self.socket.clone();
        Box::pin(async move {
            let id = socket.next_connection_id.fetch_add(1, Ordering::Relaxed);
            let mut session = Session::new(socket, id);
            session.run(conn).await;
        })
    }
}

/// Who the session is: the user its last `AUTH` made it, and what that user may do.
#[derive(Debug, Clone)]
struct Identity {
    /// The user name the session acts as, as the engine's `ACL WHOAMI` reports it.
    user_name: String,
    rules: AccessRules,
    /// Whether the session has authenticated: a session acting as the cluster's default
    /// user has not.
    authenticated: bool,
}

/// One client's session on a cluster's socket.
struct Session {
    socket: ClusterSocket,
    connection_id: u64,
    /// What the session has authenticated as, if it has.
    identity: Option<Identity>,
    /// The name a `CLIENT SETNAME` gave this connection.
    client_name: String,
}

impl Session {
    fn new(socket: ClusterSocket, connection_id: u64) -> Self {
        Self {
            socket,
            connection_id,
            identity: None,
            client_name: String::new(),
        }
    }

    /// Read commands off `conn` and answer them until the client leaves, the command stream
    /// stops making sense, or the core severs the connection.
    async fn run(&mut self, mut conn: ListenerConn) {
        let mut buffered: Vec<u8> = Vec::new();
        let mut chunk = vec![0u8; READ_CHUNK];
        loop {
            // Everything already buffered, before another read: a client may pipeline.
            loop {
                match next_command(&buffered) {
                    Ok(Some((arguments, consumed))) => {
                        buffered.drain(..consumed);
                        if arguments.is_empty() {
                            continue;
                        }
                        let (reply, leaving) = self.answer(&arguments);
                        if let Some(reply) = reply {
                            if conn.write_all(&encoded(reply)).await.is_err() {
                                return;
                            }
                        }
                        if leaving {
                            let _ = conn.flush().await;
                            return;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        let message = match error {
                            FrameError::Protocol(message) => message,
                            FrameError::TooLong => {
                                "ERR Protocol error: invalid multibulk length".to_string()
                            }
                        };
                        let _ = conn.write_all(&encoded(Reply::Error(message))).await;
                        let _ = conn.flush().await;
                        return;
                    }
                }
            }
            if conn.flush().await.is_err() {
                return;
            }
            match conn.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(read) => buffered.extend_from_slice(&chunk[..read]),
            }
        }
    }

    /// The reply one command gets, and whether the session ends with it.
    fn answer(&mut self, arguments: &[Vec<u8>]) -> (Option<Reply>, bool) {
        let name = String::from_utf8_lossy(&arguments[0]).to_ascii_lowercase();
        let facts = self.socket.facts();
        if !facts.exists {
            // The cluster this socket served is gone; the port goes with it, and a command
            // that arrives in between is told so rather than answered out of a keyspace
            // nothing owns.
            return (
                Some(Reply::Error(
                    "ERR this cluster is no longer available".to_string(),
                )),
                true,
            );
        }
        let Some(spec) = command_spec(&name) else {
            // Quoted back as the client sent it.
            return (Some(commands::unknown_command(arguments)), false);
        };
        if !commands::arity_satisfied(spec, arguments) {
            return (Some(commands::wrong_arity(&name)), false);
        }
        // `AUTH`, `HELLO` and `QUIT` are what a session that has not authenticated may
        // send: the first two are how it does, and the third is how it leaves.
        if name == "quit" {
            return (Some(Reply::ok()), true);
        }
        if name == "auth" {
            return (Some(self.authenticate(&facts, arguments)), false);
        }
        if name == "hello" {
            return (Some(self.hello(&facts, arguments)), false);
        }
        // WHO the session is, now that a command needs it: what its `AUTH` made it, or the
        // cluster's own default user where its ACL holds a usable one.
        let identity = match self.identity.clone() {
            Some(identity) => identity,
            None => {
                match super::default_identity(&self.socket.settled_store(), &facts) {
                    Some(identity) => Identity {
                        user_name: identity.user_name,
                        rules: identity.rules,
                        authenticated: false,
                    },
                    // The cluster's ACL holds no user a session may act as without a
                    // credential, so nothing is served until it authenticates as one that
                    // can.
                    None => {
                        return (
                            Some(Reply::Error("NOAUTH Authentication required.".to_string())),
                            false,
                        )
                    }
                }
            }
        };
        if !identity.authenticated && !identity.rules.enabled {
            return (
                Some(Reply::Error("NOAUTH Authentication required.".to_string())),
                false,
            );
        }
        if !identity.rules.allows_command(spec.name, spec.categories) {
            return (
                Some(Reply::Error(format!(
                    "NOPERM User {} has no permissions to run the '{}' command",
                    identity.user_name, spec.name
                ))),
                false,
            );
        }
        let keys = commands::command_keys(spec, arguments);
        if keys
            .iter()
            .any(|key| !identity.rules.allows_key(key, spec.write))
        {
            return (Some(Reply::Error(NO_PERMISSION_FOR_A_KEY.to_string())), false);
        }
        let reply = match spec.name {
            "ping" => match arguments.len() {
                1 => Reply::Status("PONG".to_string()),
                _ => Reply::Bulk(arguments[1].clone()),
            },
            "echo" => Reply::Bulk(arguments[1].clone()),
            "reset" => {
                self.identity = None;
                Reply::Status("RESET".to_string())
            }
            "select" => match String::from_utf8_lossy(&arguments[1]).parse::<i64>() {
                // MemoryDB serves one database per cluster, which is database 0.
                Ok(0) => Reply::ok(),
                Ok(_) => Reply::Error("ERR DB index is out of range".to_string()),
                Err(_) => Reply::Error("ERR value is not an integer or out of range".to_string()),
            },
            "acl" => self.acl_command(&identity, arguments),
            "client" => self.client_command(arguments),
            "command" => command_command(arguments),
            "info" => Reply::Bulk(self.info(&facts).into_bytes()),
            "config" => self.config_command(&facts, arguments),
            "cluster" => self.cluster_command(arguments),
            // The engine's own slow log is not served: nothing of this cluster records
            // one, so a client is told the command is not served rather than answered an
            // empty log it could read as "nothing was slow". The refusal is the engine's
            // OWN unknown-command reply, built by the one formatter every other
            // unserved command is refused with, so it quotes the request the way a
            // client sent it instead of a second spelling of the same message.
            "slowlog" => commands::unknown_command(arguments),
            _ => {
                let now = SystemTime::now();
                let limits = facts.limits;
                let mut keyspace = super::lock_keyspace(&self.socket.keyspace);
                keyspace.count_command();
                commands::execute(spec, arguments, &mut keyspace, &limits, now)
            }
        };
        (Some(reply), false)
    }

    /// `AUTH [user] password`: who the session acts as from here on.
    ///
    /// A MemoryDB cluster's credentials are its ACL's users, so the two-argument form names
    /// one of them and the one-argument form is the cluster's `default` user — the user a
    /// password-only `AUTH` authenticates as on an engine whose access control is an ACL.
    fn authenticate(&mut self, facts: &ClusterFacts, arguments: &[Vec<u8>]) -> Reply {
        let (user_name, secret) = match arguments.len() {
            2 => (
                crate::state::DEFAULT_USER_NAME.to_string(),
                String::from_utf8_lossy(&arguments[1]).to_string(),
            ),
            3 => (
                String::from_utf8_lossy(&arguments[1]).to_string(),
                String::from_utf8_lossy(&arguments[2]).to_string(),
            ),
            _ => return commands::wrong_arity("auth"),
        };
        match super::authenticate_cluster_user(
            &self.socket.settled_store(),
            facts,
            &user_name,
            &secret,
        ) {
            Some(identity) => {
                self.identity = Some(Identity {
                    user_name: identity.user_name,
                    rules: identity.rules,
                    authenticated: true,
                });
                Reply::ok()
            }
            // The engine's own answer, which says nothing about WHICH half was wrong.
            None => Reply::Error(
                "WRONGPASS invalid username-password pair or user is disabled.".to_string(),
            ),
        }
    }

    /// `HELLO [protover [AUTH user pass]]`: the handshake a client opens with to learn what
    /// it is talking to.
    ///
    /// This server speaks RESP2, so a client asking for another protocol version is told so
    /// with the engine's own `NOPROTO` rather than served a protocol it did not ask for.
    fn hello(&mut self, facts: &ClusterFacts, arguments: &[Vec<u8>]) -> Reply {
        if let Some(version) = arguments.get(1) {
            match String::from_utf8_lossy(version).parse::<i64>() {
                Ok(PROTOCOL_VERSION) => {}
                Ok(_) => {
                    return Reply::Error(
                        "NOPROTO sorry, this protocol version is not supported".to_string(),
                    )
                }
                Err(_) => return Reply::Error("NOPROTO unsupported protocol version".to_string()),
            }
        }
        // `HELLO … AUTH user pass` authenticates in the handshake.
        if let Some(position) = arguments
            .iter()
            .position(|argument| argument.eq_ignore_ascii_case(b"auth"))
        {
            let credential: Vec<Vec<u8>> = std::iter::once(b"auth".to_vec())
                .chain(arguments.iter().skip(position + 1).take(2).cloned())
                .collect();
            if credential.len() == 3 {
                if let Reply::Error(error) = self.authenticate(facts, &credential) {
                    return Reply::Error(error);
                }
            }
        }
        Reply::Array(vec![
            Reply::text("server"),
            // What the engine calls ITSELF, which is the protocol family and not the engine
            // line the control plane provisioned ([`HANDSHAKE_SERVER_NAME`]).
            Reply::text(HANDSHAKE_SERVER_NAME),
            Reply::text("version"),
            Reply::text(facts.engine_version.clone()),
            Reply::text("proto"),
            Reply::Integer(PROTOCOL_VERSION),
            Reply::text("id"),
            Reply::Integer(i64::try_from(self.connection_id).unwrap_or(i64::MAX)),
            Reply::text("mode"),
            // Every MemoryDB cluster is a cluster: its keyspace is spread over the shards
            // the control plane laid out for it.
            Reply::text("cluster"),
            Reply::text("role"),
            Reply::text("master"),
            Reply::text("modules"),
            Reply::Array(Vec::new()),
        ])
    }

    /// `ACL WHOAMI`: which user the connection is acting as, as the engine reports it.
    ///
    /// The name is the SESSION's own identity — the user its last `AUTH` made it, or the
    /// cluster's default user where it has not authenticated — so a client that re-authed a
    /// pooled connection is told the identity its next command will really be judged as.
    ///
    /// The subcommands that would EDIT the access control are not served: a MemoryDB
    /// cluster's users and ACLs are the control plane's resources (`CreateUser`,
    /// `UpdateUser`, `CreateACL`), so one a client asks the engine for is answered the
    /// container's own unknown-subcommand refusal rather than silently accepted.
    fn acl_command(&self, identity: &Identity, arguments: &[Vec<u8>]) -> Reply {
        match String::from_utf8_lossy(&arguments[1])
            .to_ascii_lowercase()
            .as_str()
        {
            "whoami" => Reply::text(identity.user_name.clone()),
            _unknown => unknown_subcommand(arguments, "ACL"),
        }
    }

    /// `CLIENT ID | SETNAME | GETNAME | SETINFO | INFO`: the connection's own metadata,
    /// which every client library sets as it connects.
    fn client_command(&mut self, arguments: &[Vec<u8>]) -> Reply {
        match String::from_utf8_lossy(&arguments[1])
            .to_ascii_lowercase()
            .as_str()
        {
            "id" => Reply::Integer(i64::try_from(self.connection_id).unwrap_or(i64::MAX)),
            "setname" => match arguments.get(2) {
                Some(name) => {
                    self.client_name = String::from_utf8_lossy(name).to_string();
                    Reply::ok()
                }
                None => commands::wrong_arity("client|setname"),
            },
            "getname" => {
                if self.client_name.is_empty() {
                    Reply::Nil
                } else {
                    Reply::text(self.client_name.clone())
                }
            }
            // The library name and version a client announces, which this server keeps
            // nothing of.
            "setinfo" => Reply::ok(),
            "info" => Reply::text(format!(
                "id={} name={} resp={PROTOCOL_VERSION}",
                self.connection_id, self.client_name
            )),
            _unknown => unknown_subcommand(arguments, "CLIENT"),
        }
    }

    /// `CONFIG GET pattern`: the cluster's parameters, as the parameter group the cluster
    /// runs under holds them — the same values `DescribeParameters` reports, read out of the
    /// store rather than kept a second time here. `CONFIG SET` is the control plane's job on
    /// a MemoryDB cluster, so it is refused with where to do it instead.
    fn config_command(&mut self, facts: &ClusterFacts, arguments: &[Vec<u8>]) -> Reply {
        match String::from_utf8_lossy(&arguments[1])
            .to_ascii_lowercase()
            .as_str()
        {
            "get" => {
                let Some(pattern) = arguments.get(2) else {
                    return commands::wrong_arity("config|get");
                };
                let pattern = String::from_utf8_lossy(pattern).to_string();
                let mut answer = Vec::new();
                for (name, value) in self.cluster_parameters() {
                    if glob_matches(&pattern, &name) {
                        answer.push(Reply::text(name));
                        answer.push(Reply::text(value));
                    }
                }
                // `maxmemory` as this cluster is actually held to, which is what one
                // keyspace of this emulator may hold.
                if glob_matches(&pattern, "maxmemory") {
                    answer.push(Reply::text("maxmemory"));
                    answer.push(Reply::text(facts.limits.max_bytes.to_string()));
                }
                Reply::Array(answer)
            }
            "set" => Reply::Error(
                "ERR CONFIG SET is not available on a MemoryDB cluster: its parameters are set \
                 through UpdateParameterGroup"
                    .to_string(),
            ),
            _unknown => unknown_subcommand(arguments, "CONFIG"),
        }
    }

    /// The parameters the cluster runs with, by name: the values the parameter group the
    /// control plane attached to it reports, which is where a MemoryDB cluster's settings
    /// live. A cluster whose group this store does not hold runs with none to report.
    fn cluster_parameters(&self) -> Vec<(String, String)> {
        let store = self.socket.state.lock();
        let Some(group) = store
            .clusters
            .get(&self.socket.cluster_name)
            .and_then(|cluster| cluster.parameter_group_name.clone())
            .and_then(|name| store.parameter_groups.get(&name))
        else {
            return Vec::new();
        };
        group
            .parameters()
            .into_iter()
            .filter_map(|(name, parameter)| parameter.value.map(|value| (name, value)))
            .collect()
    }

    /// `INFO`: what this cluster is and what its keyspace holds, every line of it read off
    /// the cluster's own record and its keyspace's own counters.
    fn info(&self, facts: &ClusterFacts) -> String {
        let now = SystemTime::now();
        let mut keyspace = super::lock_keyspace(&self.socket.keyspace);
        let keys = keyspace.len(now);
        let used = keyspace.used_bytes();
        format!(
            "# Server\r\nredis_version:{version}\r\nserver_name:{engine}\r\n{family_version}\
             redis_mode:cluster\r\n\
             \r\n# Clients\r\nconnected_clients:1\r\n\
             \r\n# Memory\r\nused_memory:{used}\r\nmaxmemory:{maxmemory}\r\n\
             \r\n# Stats\r\ntotal_commands_processed:{commands}\r\nkeyspace_hits:{hits}\r\n\
             keyspace_misses:{misses}\r\nexpired_keys:{expired}\r\nevicted_keys:{evicted}\r\n\
             \r\n# Replication\r\nrole:master\r\n\
             \r\n# Cluster\r\ncluster_enabled:1\r\n\
             \r\n# Keyspace\r\ndb0:keys={keys},expires=0,avg_ttl=0\r\n",
            version = facts.engine_version,
            engine = facts.engine,
            family_version = family_version_line(facts),
            maxmemory = facts.limits.max_bytes,
            commands = keyspace.commands_processed,
            hits = keyspace.keyspace_hits,
            misses = keyspace.keyspace_misses,
            expired = keyspace.expired_keys,
            evicted = keyspace.evicted_keys,
        )
    }

    /// `CLUSTER <subcommand>`: the cluster's own partition, as a cluster-aware client
    /// discovers it.
    ///
    /// Every answer is built from the shard layout the control plane holds for this cluster
    /// and the address this emulator serves it at ([`super::cluster_shard_routing`]), so
    /// what a client discovers is where it really reaches the cluster.
    fn cluster_command(&self, arguments: &[Vec<u8>]) -> Reply {
        let map =
            &super::cluster_shard_routing(&self.socket.state.lock(), &self.socket.cluster_name);
        match String::from_utf8_lossy(&arguments[1])
            .to_ascii_lowercase()
            .as_str()
        {
            "info" => {
                let assigned: u32 = map
                    .iter()
                    .map(|shard| u32::from(shard.slots.1 - shard.slots.0) + 1)
                    .sum();
                let nodes: usize = map.iter().map(|shard| shard.nodes.len()).sum();
                Reply::Bulk(
                    format!(
                        "cluster_enabled:1\r\ncluster_state:ok\r\ncluster_slots_assigned:{}\r\n\
                         cluster_known_nodes:{}\r\ncluster_size:{}\r\n",
                        assigned,
                        nodes.max(1),
                        map.len().max(1),
                    )
                    .into_bytes(),
                )
            }
            "slots" => slot_routing::cluster_slots_reply(map),
            "shards" => slot_routing::cluster_shards_reply(map),
            "nodes" => slot_routing::cluster_nodes_reply(map, self.node_name().as_deref()),
            "myid" => match self.node_name() {
                Some(name) => Reply::text(name),
                None => Reply::Error("ERR This instance has no node id".to_string()),
            },
            "keyslot" => match arguments.get(2) {
                Some(key) => Reply::Integer(i64::from(slot_routing::key_slot(
                    &String::from_utf8_lossy(key),
                ))),
                None => commands::wrong_arity("cluster|keyslot"),
            },
            _unknown => unknown_subcommand(arguments, "CLUSTER"),
        }
    }

    /// The engine's own name for the node a session is talking to: the first node of the
    /// cluster's first shard, which is the node this socket serves — one socket serves the
    /// cluster's whole keyspace.
    fn node_name(&self) -> Option<String> {
        let store = self.socket.state.lock();
        let node = store
            .clusters
            .get(&self.socket.cluster_name)?
            .shards
            .first()?
            .nodes
            .first()?
            .name
            .clone();
        Some(slot_routing::node_name(&node))
    }
}

/// The record of the command `name` as this plane serves it: the shared catalog's
/// ([`commands::spec`]), and MemoryDB's own entries beside it — so a command this plane
/// answers is dispatched with an arity, a key list and the ACL categories of its own, rather
/// than being refused as one the engine does not have.
fn command_spec(name: &str) -> Option<&'static commands::CommandSpec> {
    commands::spec(name).or_else(|| OWN_COMMANDS.iter().find(|spec| spec.name == name))
}

/// The `INFO` line that announces the engine FAMILY the control plane reports for a cluster,
/// carrying the version it reports with it — and nothing at all for a cluster whose family
/// the Redis-OSS version line already names.
///
/// A MemoryDB cluster's handshake names the Redis-OSS-compatible server it serves
/// ([`HANDSHAKE_SERVER_NAME`]) whatever engine it runs, so this line is where a client that
/// asks which family the cluster really runs reads it: a Valkey cluster carries its own
/// family's version line, and a Redis OSS one carries none.
fn family_version_line(facts: &ClusterFacts) -> String {
    match facts.engine == crate::state::ENGINE_VALKEY {
        true => format!("valkey_version:{}\r\n", facts.engine_version),
        false => String::new(),
    }
}

/// What a session is refused a command with when one of the KEYS it names is outside the key
/// patterns of the user the session acts as.
///
/// Fixed text: it names neither the user nor the key nor the command, which is what keeps a
/// refusal about the keyspace out of the reply's own words. A refusal about the COMMAND is a
/// different class and names both the user and the command it ran.
const NO_PERMISSION_FOR_A_KEY: &str = "NOPERM No permissions to access a key";

/// `COMMAND` / `COMMAND COUNT` / `COMMAND DOCS`: how many commands this server serves,
/// counted off the catalog itself so what it reports is what it runs.
fn command_command(arguments: &[Vec<u8>]) -> Reply {
    let served = || commands::CATALOG.iter().chain(OWN_COMMANDS);
    let subcommand = arguments
        .get(1)
        .map(|argument| String::from_utf8_lossy(argument).to_ascii_lowercase());
    match subcommand.as_deref() {
        Some("count") => Reply::Integer(i64::try_from(served().count()).unwrap_or(i64::MAX)),
        // The catalog as a list of its names, which is what a client asking for the whole
        // thing can be told about a server that publishes no per-command metadata.
        None => Reply::Array(served().map(|spec| Reply::text(spec.name)).collect()),
        Some(_) => Reply::Array(Vec::new()),
    }
}

/// The engine's own answer to a subcommand a container command does not serve, quoting back
/// what the client sent.
fn unknown_subcommand(arguments: &[Vec<u8>], container: &str) -> Reply {
    let sent: Vec<String> = arguments
        .iter()
        .skip(1)
        .map(|argument| String::from_utf8_lossy(argument).to_string())
        .collect();
    Reply::Error(format!(
        "ERR Unknown {container} subcommand or wrong number of arguments for '{}'",
        sent.join(" ")
    ))
}
