// SPDX-License-Identifier: CC0-1.0

//! What a MANAGED cluster's command surface does NOT carry.
//!
//! MemoryDB runs the engine for its customers, so the capabilities it owns itself — a
//! cluster's parameters, its users and ACLs, its shard layout and its persistence — are not
//! reachable on the connection: they are the control plane's resources. A cluster's command
//! table is the engine's MINUS those commands, and a client that sends one is answered as if
//! the server had no such command rather than as a caller who may not run it or who called
//! it wrongly, because that is what tells a client the capability is absent here and lives in
//! the API instead.
//!
//! Two shapes of removal, each with its own reply:
//!
//! * a TOP-LEVEL command that is gone ([`is_removed_command`]) never resolves to a command at
//!   all, so it takes the engine's own unknown-command path, which quotes the verb and the
//!   arguments the client sent;
//! * a SUBCOMMAND taken away from a container command the cluster otherwise serves
//!   ([`removed_subcommand_refusal`]) is refused at the CONTAINER level: the reply names the
//!   container alone, with neither the subcommand nor its arguments in it.
//!
//! Neither is an unknown SUBCOMMAND of a served container, and neither is a wrong-arity
//! error; those remain the separate classes the engine words them as for the subcommands the
//! cluster really serves.

use ::service_com_amazonaws_elasticache_amazonelasticachev9::state::resp_frame::Reply;

/// The top-level commands a managed cluster's table does not carry, whatever engine and
/// version the control plane provisioned for it.
///
/// `CONFIG` is the engine's parameter surface in every form it takes (`GET`, `SET`,
/// `RESETSTAT`, …): a cluster's parameters are the ones the parameter group attached to it
/// publishes, read with `DescribeParameters` and changed with `UpdateParameterGroup`, so
/// neither reading nor tuning them is served on the connection. `SLOWLOG` is the engine's own
/// slow log, which nothing of a managed cluster records.
///
/// The persistence, replication, diagnostic and module verbs a managed cluster also withholds
/// (`SAVE`, `BGSAVE`, `BGREWRITEAOF`, `SHUTDOWN`, `DEBUG`, `MODULE`, `REPLICAOF`, `SLAVEOF`,
/// `MIGRATE`, `SYNC`, `PSYNC`, `MONITOR`, `FAILOVER`) need no entry: the catalog this plane
/// serves from carries no record for them at all, so they already take this same
/// unknown-command path. A verb needs naming here only once something would otherwise serve
/// it.
const REMOVED_COMMANDS: &[&str] = &["config", "slowlog"];

/// The subcommands taken away from the container commands a managed cluster otherwise serves:
/// the ones that would edit the access control or move hash slots behind the service's back.
///
/// The access control a session is judged by is the cluster's ACL and its users (`CreateUser`,
/// `UpdateUser`, `CreateACL`, `UpdateACL`), and the slots are the shard layout the cluster was
/// created with and `UpdateCluster` reshapes — so each of these subcommands names a capability
/// the API owns. The subcommands that merely REPORT what the session is subject to
/// (`ACL WHOAMI`, which is how a client confirms the identity its `AUTH` made it) or where the
/// cluster's slots are (`CLUSTER INFO` / `SLOTS` / `SHARDS` / `NODES` / `MYID` / `KEYSLOT`,
/// which is how a cluster-aware client discovers the cluster) stay served.
const REMOVED_SUBCOMMANDS: &[(&str, &[&str])] = &[
    ("acl", &["deluser", "load", "save", "setuser"]),
    (
        "cluster",
        &[
            "addslots",
            "addslotsrange",
            "bumpepoch",
            "delslots",
            "delslotsrange",
            "failover",
            "flushslots",
            "forget",
            "meet",
            "replicate",
            "reset",
            "set-config-epoch",
            "setslot",
        ],
    ),
];

/// Whether `name` (lowercase, as the dispatch reads a verb) is a command a managed cluster
/// does not have — so it resolves to no command record and is refused as unknown.
pub(super) fn is_removed_command(name: &str) -> bool {
    REMOVED_COMMANDS.contains(&name)
}

/// The refusal `arguments` gets when it asks a container command for a subcommand the service
/// took away, or `None` when the container serves the subcommand surface it was asked for.
///
/// The reply names the CONTAINER as the client wrote it and nothing else of the request: the
/// capability is missing from the container, not mis-called on it, so neither the subcommand
/// nor its arguments appear. Only a request whose first token IS one of the containers above,
/// in whatever case the client typed it, can be answered this way, so the one token the reply
/// quotes is that container's own name — letters, and nothing else a client chose.
pub(super) fn removed_subcommand_refusal(container: &str, arguments: &[Vec<u8>]) -> Option<Reply> {
    let asked = String::from_utf8_lossy(arguments.get(1)?).to_ascii_lowercase();
    let removed = REMOVED_SUBCOMMANDS.iter().any(|(name, removed)| {
        name.eq_ignore_ascii_case(container) && removed.contains(&asked.as_str())
    });
    if !removed {
        return None;
    }
    // The container as the client wrote it: a verb the dispatch resolved to a command record,
    // so the request carries it, and the container's own name where a request somehow does
    // not.
    let sent = arguments
        .first()
        .map(|token| String::from_utf8_lossy(token).to_string())
        .unwrap_or_else(|| container.to_string());
    Some(Reply::Error(format!("ERR unknown command '{sent}'")))
}
