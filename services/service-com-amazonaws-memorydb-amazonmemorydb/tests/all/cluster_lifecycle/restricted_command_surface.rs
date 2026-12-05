// SPDX-License-Identifier: CC0-1.0

//! What a MANAGED cluster's RESP wire does NOT serve.
//!
//! MemoryDB runs the engine for its customers, so the capabilities the SERVICE owns — a
//! cluster's parameters, its users and ACLs, its shard layout, its persistence — are not on
//! the connection at all: they are the control plane's resources. The rules under test, each
//! over a SET of command lines rather than one recorded request:
//!
//! * a top-level command a managed cluster does not carry is refused as a command the server
//!   does not have, in the engine's own wording: the verb quoted as the client wrote it, then
//!   each argument of THAT request single-quoted and followed by a space;
//! * a subcommand taken away from a container command the cluster otherwise serves is refused
//!   at the CONTAINER level — the reply names the container as the client wrote it and nothing
//!   else of the request, neither the subcommand nor its arguments nor any arity wording;
//! * the two refusals are their own classes: a subcommand a served container simply does not
//!   have still names the subcommand asked for, and the subcommands the cluster DOES serve
//!   keep answering out of the cluster's own state;
//! * what the server reports it serves is what it answers, so a removed command is in no
//!   `COMMAND` reply.
//!
//! The harness is the parent suite's ([`super`]): one `MultiServiceRouter` with this service
//! mounted on one shared engine, the cluster stood up over `awsJson1_1` exactly as a client
//! stands one up, and the RESP session opened on the address the control plane published.

use serde_json::json;

use super::{acl_with_user, available_cluster, command, open_in_vpc, served_router, Resp, PASSWORD};

/// One cluster to probe: the command surface is the SERVICE's, so it is the same on every
/// engine line, encrypted or not, and whichever ACL governs the session.
struct Probed {
    case: &'static str,
    /// `Cluster$Engine`: which engine the control plane reports for the cluster.
    engine: &'static str,
    /// `Cluster$EngineVersion`: the line it runs, one this service publishes.
    version: &'static str,
    /// Whether the cluster is served TLS-from-the-first-byte (`TLSEnabled`).
    tls: bool,
    /// The user the session acts as: `Some(name)` for a customer ACL the session `AUTH`s
    /// into, `None` for the built-in `open-access` ACL, whose `default` user a session acts
    /// as without a credential.
    user: Option<&'static str>,
}

/// The rows span what the rule generalises over: the engine FAMILY the cluster runs, the
/// version line within it, whether the wire is encrypted, and whether the session
/// authenticated as a customer user with full access or acts as the built-in `default` one.
const PROBED: &[Probed] = &[
    Probed {
        case: "a Valkey cluster with in-transit encryption, authenticated as a full-access user",
        engine: "valkey",
        version: "7.3",
        tls: true,
        user: Some("restricted-probe-user"),
    },
    Probed {
        case: "a Redis OSS cluster served in the clear, acting as the built-in default user",
        engine: "redis",
        version: "6.2",
        tls: false,
        user: None,
    },
];

/// The user `ACL WHOAMI` reports for a session that has not authenticated, which is the
/// `default` user of the built-in `open-access` ACL.
const DEFAULT_USER: &str = "default";

/// Command lines a managed cluster does not carry AT ALL.
///
/// `CONFIG` is the engine's parameter surface in every form it takes: a cluster's parameters
/// are the ones the parameter group attached to it publishes (`DescribeParameters`,
/// `UpdateParameterGroup`), so none of the forms reads or tunes them here. The rest are the
/// persistence, replication, diagnostic, module and slot-moving commands a managed engine
/// does not expose — including lines the issue's recorded case did not cite — and the rows
/// span the shape of the refusal's own argument list: none, one, and several arguments, and
/// a verb written in lower case to pin that the reply quotes what the CLIENT sent.
const REMOVED_COMMANDS: &[&[&str]] = &[
    &["CONFIG", "GET", "maxmemory"],
    &["CONFIG", "GET", "*"],
    &["CONFIG", "SET", "maxmemory", "0"],
    &["CONFIG", "RESETSTAT"],
    &["CONFIG"],
    &["config", "get", "appendonly"],
    &["SLOWLOG", "GET", "10"],
    &["BGSAVE"],
    &["SAVE"],
    &["BGREWRITEAOF"],
    &["DEBUG", "SLEEP", "0"],
    &["MODULE", "LIST"],
    &["REPLICAOF", "NO", "ONE"],
    &["SLAVEOF", "NO", "ONE"],
    &["MIGRATE", "127.0.0.1", "1", "never-created", "0", "100"],
    &["SHUTDOWN", "NOSAVE"],
    &["MONITOR"],
];

/// Command lines asking a container command the cluster SERVES for a subcommand the service
/// took away: the ones that would create or edit the access control (whose users and ACLs are
/// `CreateUser` / `UpdateUser` / `CreateACL` / `UpdateACL`), or move hash slots and change the
/// topology behind the service's back (the cluster's own shard layout, which `CreateCluster`
/// lays out and `UpdateCluster` reshapes).
///
/// The rows span both containers, subcommands with no arguments and with several, a
/// subcommand sent in lower case, and entries the issue's recorded case did not cite.
const REMOVED_SUBCOMMANDS: &[&[&str]] = &[
    &["ACL", "SETUSER", "never-created"],
    &["ACL", "SETUSER", "never-created", "on", "~*", "+@all"],
    &["ACL", "DELUSER", "never-created"],
    &["ACL", "SAVE"],
    &["ACL", "LOAD"],
    &["acl", "setuser", "never-created"],
    &["CLUSTER", "SETSLOT", "0", "STABLE"],
    &["CLUSTER", "ADDSLOTS", "0", "1"],
    &["CLUSTER", "DELSLOTS", "0"],
    &["CLUSTER", "FORGET", "never-a-node"],
    &["CLUSTER", "MEET", "127.0.0.1", "6379"],
    &["CLUSTER", "RESET", "HARD"],
    &["CLUSTER", "FAILOVER"],
    &["CLUSTER", "BUMPEPOCH"],
    &["CLUSTER", "REPLICATE", "never-a-node"],
    &["CLUSTER", "SET-CONFIG-EPOCH", "1"],
    &["cluster", "setslot", "0", "stable"],
];

/// The refusal a command the server does not have is answered with: the verb as the client
/// wrote it, then the arguments it began with, each single-quoted and followed by a space —
/// so the trailing space after the last argument is part of the reply, and a line with no
/// arguments ends the message right after the colon and its space.
fn unknown_command(sent: &[&str]) -> Resp {
    let mut began = String::new();
    for argument in sent.iter().skip(1) {
        began.push('\'');
        began.push_str(argument);
        began.push_str("' ");
    }
    Resp::Error(format!(
        "ERR unknown command '{}', with args beginning with: {began}",
        sent[0]
    ))
}

/// The refusal a container command carrying a subcommand the service removed is answered
/// with: the container as the client wrote it, and nothing else of the request.
fn unknown_container_command(sent: &[&str]) -> Resp {
    Resp::Error(format!("ERR unknown command '{}'", sent[0]))
}

/// RULE: a managed cluster's command table is the engine's MINUS the commands whose
/// capability the service itself owns, so one of those is answered as a command the server
/// does not have — a removed TOP-LEVEL command in the engine's own unknown-command wording,
/// quoting the verb and the arguments that request sent, and a subcommand removed from a
/// container the cluster otherwise serves by naming the container alone, with neither the
/// subcommand, its arguments nor any arity wording in the reply. Whether the session may run
/// the container, and whether it called it with the right number of arguments, never comes
/// into it, and the subcommands that ARE served keep answering out of the cluster's state.
#[tokio::test]
async fn the_commands_the_service_owns_are_not_on_the_wire() {
    let (router, engine) = served_router();
    for (index, row) in PROBED.iter().enumerate() {
        let Probed {
            case,
            engine: cluster_engine,
            version,
            tls,
            user,
        } = row;
        let acl = match user {
            Some(user) => {
                let acl = format!("restricted-acl-{index}");
                acl_with_user(&router, &acl, user, case).await;
                acl
            }
            None => "open-access".to_string(),
        };
        let name = format!("restricted-{index}");
        let (address, port) = available_cluster(
            &router,
            &name,
            &[
                ("ACLName", json!(acl)),
                ("Engine", json!(cluster_engine)),
                ("EngineVersion", json!(version)),
                ("TLSEnabled", json!(tls)),
            ],
            case,
        )
        .await;
        let mut session = open_in_vpc(&engine, case, &address, port, *tls).await;
        if let Some(user) = user {
            assert_eq!(
                command(case, &mut session, &["AUTH", user, PASSWORD]).await,
                Resp::Status("OK".to_string()),
                "case {case:?}: the ACL's own user with its own password must be authenticated"
            );
        }

        // Something in the keyspace first, so a refused command that WROTE anything, or one
        // that answered a parameter array out of thin air, is visible as a change below.
        assert_eq!(
            command(case, &mut session, &["SET", "probe:key", "before"]).await,
            Resp::Status("OK".to_string()),
            "case {case:?}: a SET on the published endpoint must be accepted"
        );

        for sent in REMOVED_COMMANDS {
            let answered = command(case, &mut session, sent).await;
            assert_eq!(
                answered,
                unknown_command(sent),
                "case {case:?}: {sent:?} is a command this service does not serve on the wire, \
                 so it must be refused as a command the server does not have, got {answered:?}"
            );
        }

        for sent in REMOVED_SUBCOMMANDS {
            let answered = command(case, &mut session, sent).await;
            assert_eq!(
                answered,
                unknown_container_command(sent),
                "case {case:?}: {sent:?} asks a container for a subcommand the service took \
                 away, so the refusal must name the container alone, got {answered:?}"
            );
        }

        // A subcommand a served container simply does not have is its OWN class: whatever
        // its wording, it names the subcommand that was asked for, which is exactly what the
        // container-level refusal must not do.
        for sent in [
            ["ACL", "NOSUCHSUBCOMMAND"],
            ["CLUSTER", "NOSUCHSUBCOMMAND"],
            ["CLIENT", "NOSUCHSUBCOMMAND"],
        ] {
            let answered = command(case, &mut session, &sent).await;
            assert_ne!(
                answered,
                unknown_container_command(&sent),
                "case {case:?}: {sent:?} is a subcommand the container never had, not one the \
                 service removed, so it must not be refused at the container level, got \
                 {answered:?}"
            );
            assert!(
                matches!(&answered, Resp::Error(message) if message.contains(sent[1])),
                "case {case:?}: {sent:?} must be refused naming the subcommand asked for, got \
                 {answered:?}"
            );
        }

        // The served side of the same containers still answers out of the cluster's own
        // state, and out of the identity of the session that asked.
        let whoami = command(case, &mut session, &["ACL", "WHOAMI"]).await;
        assert_eq!(
            whoami,
            Resp::Bulk(user.unwrap_or(DEFAULT_USER).to_string()),
            "case {case:?}: ACL WHOAMI must name the user the session acts as, got {whoami:?}"
        );
        let info = command(case, &mut session, &["CLUSTER", "INFO"]).await;
        assert!(
            info.text().contains("cluster_enabled:1"),
            "case {case:?}: CLUSTER INFO must still report the cluster's own state, got {info:?}"
        );
        let slots = command(case, &mut session, &["CLUSTER", "SLOTS"]).await;
        assert!(
            matches!(&slots, Resp::Array(shards) if !shards.is_empty()),
            "case {case:?}: CLUSTER SLOTS must still answer the cluster's slot map, got \
             {slots:?}"
        );
        assert_eq!(
            command(case, &mut session, &["PING"]).await,
            Resp::Status("PONG".to_string()),
            "case {case:?}: the session is still usable after the refusals"
        );
        // Nothing the refused commands touched: the keyspace is as the session left it.
        assert_eq!(
            command(case, &mut session, &["GET", "probe:key"]).await,
            Resp::Bulk("before".to_string()),
            "case {case:?}: a refused command must change nothing of the keyspace"
        );

        // What the server reports it serves is what it answers: a command it does not carry
        // is in no COMMAND reply, and the ones it does carry are.
        let listed = command(case, &mut session, &["COMMAND"]).await;
        let Resp::Array(listed) = &listed else {
            panic!("case {case:?}: COMMAND must answer a list, got {listed:?}");
        };
        let listed: Vec<&str> = listed.iter().map(Resp::text).collect();
        for absent in ["config", "slowlog"] {
            assert!(
                !listed.contains(&absent),
                "case {case:?}: {absent:?} is not served, so COMMAND must not advertise it, got \
                 {listed:?}"
            );
        }
        for present in ["acl", "cluster", "ping", "get", "set"] {
            assert!(
                listed.contains(&present),
                "case {case:?}: {present:?} is served, so COMMAND must advertise it, got \
                 {listed:?}"
            );
        }
        let counted = command(case, &mut session, &["COMMAND", "COUNT"]).await;
        assert_eq!(
            counted,
            Resp::Integer(i64::try_from(listed.len()).unwrap_or_default()),
            "case {case:?}: COMMAND COUNT must count the commands COMMAND lists, got {counted:?}"
        );
    }
}
