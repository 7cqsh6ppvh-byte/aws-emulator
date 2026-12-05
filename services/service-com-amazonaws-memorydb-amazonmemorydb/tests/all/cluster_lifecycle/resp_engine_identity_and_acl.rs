// SPDX-License-Identifier: CC0-1.0

//! What a MemoryDB cluster's own RESP wire SAYS: the identity it announces in its handshake
//! and its introspection reply, the identity it reports a session as, and how it words a
//! refusal about the keyspace.
//!
//! The rules under test, each over a SET of inputs rather than one request:
//!
//! * the handshake names the Redis-OSS-compatible server MemoryDB serves — `HELLO`'s
//!   `server` field is that one name on every cluster, whichever engine the control plane
//!   reports — and the engine FAMILY a cluster runs is announced by `INFO`'s own
//!   family-version line, present with the cluster's engine version exactly for a
//!   Valkey-engine cluster and absent for a Redis OSS one;
//! * `ACL` is a container command the engine serves: `ACL WHOAMI` answers the name of the
//!   user the connection is acting as, a subcommand the SERVICE took away from the container
//!   is refused by naming the container alone, and one the container never had is refused as
//!   an unknown SUBCOMMAND, naming the subcommand that was asked for;
//! * a refusal about the KEYSPACE is fixed text that names nothing of the request, while a
//!   refusal about the COMMAND names the user and the command it ran.
//!
//! The harness is the parent suite's ([`super`]): one `MultiServiceRouter` with this service
//! mounted on one shared engine, the cluster stood up over `awsJson1_1` exactly as a client
//! stands one up, and the RESP session opened on the address the control plane published.

use serde_json::json;

use super::{available_cluster, command, ok, open_in_vpc, served_router, Resp, PASSWORD};

/// One row of the engine-identity table: a cluster to stand up, and the engine identity its
/// own wire must report for it.
struct Identity {
    case: &'static str,
    /// `Cluster$Engine`: which engine the control plane reports for the cluster.
    engine: &'static str,
    /// `Cluster$EngineVersion`: the version it reports, which every version line of the
    /// wire's own introspection must start with.
    version: &'static str,
    /// Whether the cluster is served TLS-from-the-first-byte (`TLSEnabled`).
    tls: bool,
}

/// The rows span what the rule generalises over: the engine FAMILY the cluster runs, the
/// version line within that family, and whether the wire is encrypted — including a Valkey
/// line and a Redis OSS line the issue's recorded case did not cite.
///
/// Every `(engine, version)` pair is one this service publishes
/// (`service_com_amazonaws_memorydb_amazonmemorydb::state::ENGINE_VERSIONS`, the catalog
/// `DescribeEngineVersions` answers from), because a cluster can only run a line the
/// service offers.
const IDENTITIES: &[Identity] = &[
    Identity {
        case: "a Valkey cluster with in-transit encryption",
        engine: "valkey",
        version: "7.3",
        tls: true,
    },
    Identity {
        case: "a Valkey cluster on the older published line, served in the clear",
        engine: "valkey",
        version: "7.2",
        tls: false,
    },
    Identity {
        case: "a Redis OSS cluster with in-transit encryption",
        engine: "redis",
        version: "7.0",
        tls: true,
    },
    Identity {
        case: "a Redis OSS cluster on the oldest published line, served in the clear",
        engine: "redis",
        version: "6.2",
        tls: false,
    },
];

/// The built-in ACL every account holds, whose `default` user a session may act as without a
/// credential — so the identity cases below need no `AUTH` of their own.
const OPEN_ACCESS: &str = "open-access";

/// The user a session that has not authenticated acts as on an `open-access` cluster, which
/// is what `ACL WHOAMI` must report for it.
const DEFAULT_USER: &str = "default";

/// The field `wanted` of a `HELLO` reply, read as a client reads the flat map RESP2 carries
/// it in.
fn hello_field(hello: &Resp, wanted: &str) -> Option<String> {
    let Resp::Array(fields) = hello else {
        return None;
    };
    fields
        .chunks(2)
        .find(|pair| pair.first().map(Resp::text) == Some(wanted))
        .and_then(|pair| pair.get(1))
        .map(|value| Resp::text(value).to_string())
}

/// The value of the `INFO` line `name`, or `None` when the reply carries no such line.
fn info_line(info: &str, name: &str) -> Option<String> {
    info.lines()
        .filter_map(|line| line.trim_end().split_once(':'))
        .find(|(line, _)| *line == name)
        .map(|(_, value)| value.to_string())
}

/// RULE: a MemoryDB cluster's RESP handshake names the Redis-OSS-compatible server the
/// service serves — `HELLO`'s `server` field carries that one name whichever engine
/// `Cluster$Engine` reports, and its `mode` is `cluster` — while the engine FAMILY the
/// cluster runs is announced by `INFO`'s own family-version line: a Valkey-engine cluster
/// carries a `valkey_version` line starting with the version `Cluster$EngineVersion`
/// reports, and a Redis-engine cluster carries none.
#[tokio::test]
async fn the_wire_names_the_server_in_its_handshake_and_the_family_in_its_info() {
    let (router, engine) = served_router();
    for (index, row) in IDENTITIES.iter().enumerate() {
        let Identity {
            case,
            engine: cluster_engine,
            version,
            tls,
        } = row;
        let name = format!("identity-{index}");
        let (address, port) = available_cluster(
            &router,
            &name,
            &[
                ("ACLName", json!(OPEN_ACCESS)),
                ("Engine", json!(cluster_engine)),
                ("EngineVersion", json!(version)),
                ("TLSEnabled", json!(tls)),
            ],
            case,
        )
        .await;
        let mut session = open_in_vpc(&engine, case, &address, port, *tls).await;

        let hello = command(case, &mut session, &["HELLO", "2"]).await;
        assert_eq!(
            hello_field(&hello, "server").as_deref(),
            Some("redis"),
            "case {case:?}: HELLO must name the server MemoryDB serves on every cluster, got \
             {hello:?}"
        );
        assert_eq!(
            hello_field(&hello, "mode").as_deref(),
            Some("cluster"),
            "case {case:?}: every MemoryDB cluster is a cluster on the wire, got {hello:?}"
        );
        let handshake_version = hello_field(&hello, "version").unwrap_or_default();
        assert!(
            handshake_version.starts_with(version),
            "case {case:?}: HELLO's version must start with the engine version the control \
             plane reports ({version}), got {handshake_version:?}"
        );

        let info = command(case, &mut session, &["INFO", "server"]).await;
        let info = info.text().to_string();
        let redis_version = info_line(&info, "redis_version");
        assert!(
            redis_version
                .as_deref()
                .is_some_and(|line| line.starts_with(version)),
            "case {case:?}: INFO's redis_version must start with {version}, got {info:?}"
        );
        let family_version = info_line(&info, "valkey_version");
        match *cluster_engine == "valkey" {
            true => assert!(
                family_version
                    .as_deref()
                    .is_some_and(|line| line.starts_with(version)),
                "case {case:?}: a Valkey cluster's INFO must announce the family with a \
                 valkey_version line starting with {version}, got {info:?}"
            ),
            false => assert_eq!(
                family_version, None,
                "case {case:?}: a Redis OSS cluster's INFO must carry no valkey_version line, \
                 got {info:?}"
            ),
        }

        // A session that has not authenticated acts as the cluster's own `default` user,
        // which is the identity the engine reports for it.
        assert_eq!(
            command(case, &mut session, &["ACL", "WHOAMI"]).await,
            Resp::Bulk(DEFAULT_USER.to_string()),
            "case {case:?}: ACL WHOAMI must name the user the connection acts as"
        );
    }
}

/// One row of the ACL table: a user to create, the access string it carries, and what the
/// wire must answer the commands it sends.
struct AclUser {
    case: &'static str,
    user: &'static str,
    /// `User$AccessString`: what the user may run, and on which keys.
    access_string: &'static str,
    /// The commands the session sends after authenticating as this user, each with the reply
    /// it must be answered.
    exchanges: &'static [(&'static [&'static str], Answer)],
}

/// What one command on an ACL-enforced session must be answered.
enum Answer {
    /// A status reply holding exactly this text.
    Status(&'static str),
    /// A bulk string holding exactly this text.
    Bulk(&'static str),
    /// The null reply.
    Nil,
    /// The engine's refusal about the KEYSPACE: fixed text naming nothing of the request.
    KeyRefusal,
    /// The engine's refusal about the COMMAND, which names the user and the command: the
    /// `'<command>'` the refusal quotes.
    CommandRefusal(&'static str),
    /// A bulk string holding the name of the user the session authenticated as.
    WhoAmI,
    /// An error whose first word is this code, and whose message contains this text.
    Refused(&'static str, &'static str),
}

/// The users span what the rule generalises over: whether the refusal is about a KEY or
/// about the COMMAND, whether the refused command reads or writes, how many keys it names,
/// and which pattern the user's access string restricts it to.
const ACL_USERS: &[AclUser] = &[
    AclUser {
        case: "a user restricted to one key pattern",
        user: "pattern-user",
        access_string: "on ~app:* +@all",
        exchanges: &[
            (&["SET", "app:in", "in"], Answer::Status("OK")),
            (&["GET", "app:in"], Answer::Bulk("in")),
            // Outside the pattern, written and read: both are about the KEY.
            (&["SET", "other:out", "out"], Answer::KeyRefusal),
            (&["GET", "other:out"], Answer::KeyRefusal),
            // A command naming MANY keys is refused for the one key outside the pattern.
            (&["MGET", "app:in", "other:out"], Answer::KeyRefusal),
            (&["DEL", "other:out"], Answer::KeyRefusal),
            // And the in-pattern key is untouched by the refusals around it.
            (&["GET", "app:in"], Answer::Bulk("in")),
            (&["ACL", "WHOAMI"], Answer::WhoAmI),
        ],
    },
    AclUser {
        case: "a user restricted to another key pattern",
        user: "cache-user",
        access_string: "on ~cache:* +@all",
        exchanges: &[
            (&["SET", "cache:one", "value"], Answer::Status("OK")),
            (&["GET", "cache:one"], Answer::Bulk("value")),
            // The key another user's pattern covers is outside this one's.
            (&["GET", "app:in"], Answer::KeyRefusal),
            (&["EXISTS", "cache:one", "app:in"], Answer::KeyRefusal),
        ],
    },
    AclUser {
        case: "a user with every key but only the reading commands",
        user: "reader-user",
        access_string: "on ~* +@read",
        exchanges: &[
            // Every key is in this user's patterns, so what it is refused is the COMMAND —
            // the other NOPERM class, which names the user and the command.
            (&["SET", "app:in", "second"], Answer::CommandRefusal("set")),
            (&["DEL", "app:in"], Answer::CommandRefusal("del")),
            // The refused writes changed nothing, and a key nothing wrote is still absent.
            (&["GET", "app:in"], Answer::Bulk("in")),
            (&["GET", "app:never-written"], Answer::Nil),
        ],
    },
    AclUser {
        case: "a user with full access",
        user: "full-user",
        access_string: "on ~* &* +@all",
        exchanges: &[
            (&["ACL", "WHOAMI"], Answer::WhoAmI),
            // A subcommand the SERVICE took away from the container is refused at the
            // container level, whatever the session's own access string grants it — the
            // whole surface is covered by this suite's sibling
            // ([`super::restricted_command_surface`]).
            (
                &["ACL", "SETUSER", "someone", "on"],
                Answer::Refused("ERR", "unknown command 'ACL'"),
            ),
            // A subcommand the container never had is the other class, which names the
            // subcommand that was asked for.
            (
                &["ACL", "NOSUCHSUBCOMMAND"],
                Answer::Refused("ERR", "NOSUCHSUBCOMMAND"),
            ),
            (&["ACL"], Answer::Refused("ERR", "wrong number of arguments")),
            // A command the engine does not serve at all is refused with its own
            // unknown-command reply, quoting the request as the client sent it.
            (
                &["SLOWLOG", "GET", "10"],
                Answer::Refused(
                    "ERR",
                    "unknown command 'SLOWLOG', with args beginning with: 'GET' '10' ",
                ),
            ),
            (&["PING"], Answer::Status("PONG")),
        ],
    },
];

/// The fixed text a refusal about the KEYSPACE carries: it names no user, no key and no
/// command, so nothing of the request appears in the reply.
const KEY_REFUSAL: &str = "NOPERM No permissions to access a key";

/// RULE: a MemoryDB cluster's data plane refuses a command its session's user may not run in
/// one of two classes, each with its own wording: a command naming a key outside the user's
/// key patterns is refused with the engine's FIXED key-permission text, which carries no
/// user, key or command name, while a command the user's access string does not grant at all
/// is refused with the text that names the user and the command. `ACL WHOAMI` reports the
/// user the connection authenticated as, an `ACL` subcommand the service removed is refused
/// by naming the container alone, and one the container never had is refused as an unknown
/// subcommand of it.
#[tokio::test]
async fn acl_refusals_word_the_key_class_and_the_command_class_differently() {
    let (router, engine) = served_router();
    let case = "acl wording";
    for row in ACL_USERS {
        ok(
            &router,
            "CreateUser",
            &json!({
                "UserName": row.user,
                "AccessString": row.access_string,
                "AuthenticationMode": { "Type": "password", "Passwords": [PASSWORD] },
            }),
            row.case,
        )
        .await;
    }
    let members: Vec<&str> = ACL_USERS.iter().map(|row| row.user).collect();
    ok(
        &router,
        "CreateACL",
        &json!({ "ACLName": "wording-acl", "UserNames": members }),
        case,
    )
    .await;
    let (address, port) = available_cluster(
        &router,
        "wording",
        &[
            ("ACLName", json!("wording-acl")),
            ("Engine", json!("valkey")),
            ("TLSEnabled", json!(true)),
        ],
        case,
    )
    .await;

    for row in ACL_USERS {
        let case = row.case;
        // A session of its OWN per user, which is how a client authenticates as one.
        let mut session = open_in_vpc(&engine, case, &address, port, true).await;
        assert_eq!(
            command(case, &mut session, &["AUTH", row.user, PASSWORD]).await,
            Resp::Status("OK".to_string()),
            "case {case:?}: the ACL's own user with its own password must be authenticated"
        );
        for (sent, expected) in row.exchanges {
            let answered = command(case, &mut session, sent).await;
            match expected {
                Answer::Status(text) => assert_eq!(
                    answered,
                    Resp::Status((*text).to_string()),
                    "case {case:?}: {sent:?} must answer +{text}, got {answered:?}"
                ),
                Answer::Bulk(text) => assert_eq!(
                    answered,
                    Resp::Bulk((*text).to_string()),
                    "case {case:?}: {sent:?} must answer {text:?}, got {answered:?}"
                ),
                Answer::Nil => assert_eq!(
                    answered,
                    Resp::Nil,
                    "case {case:?}: {sent:?} must answer the null reply, got {answered:?}"
                ),
                Answer::KeyRefusal => assert_eq!(
                    answered,
                    Resp::Error(KEY_REFUSAL.to_string()),
                    "case {case:?}: {sent:?} names a key outside the user's patterns, so it \
                     must be refused with the fixed key-permission text, got {answered:?}"
                ),
                Answer::CommandRefusal(command_name) => assert_eq!(
                    answered,
                    Resp::Error(format!(
                        "NOPERM User {} has no permissions to run the '{command_name}' command",
                        row.user
                    )),
                    "case {case:?}: {sent:?} is a command the access string does not grant, so \
                     the refusal must name the user and the command, got {answered:?}"
                ),
                Answer::WhoAmI => assert_eq!(
                    answered,
                    Resp::Bulk(row.user.to_string()),
                    "case {case:?}: {sent:?} must name the user the session authenticated as, \
                     got {answered:?}"
                ),
                Answer::Refused(code, contains) => {
                    assert_eq!(
                        answered.error_code(),
                        Some(*code),
                        "case {case:?}: {sent:?} must be refused {code}, got {answered:?}"
                    );
                    assert!(
                        matches!(&answered, Resp::Error(message) if message.contains(contains)),
                        "case {case:?}: {sent:?} must be refused with a message carrying \
                         {contains:?}, got {answered:?}"
                    );
                }
            }
        }
    }
}
