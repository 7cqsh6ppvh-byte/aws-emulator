// SPDX-License-Identifier: CC0-1.0

//! That each endpoint a SERVERLESS cache publishes is a pair an ordinary socket of THIS MACHINE
//! opens a TLS connection to — dialled exactly as it was published, host and port — and that the
//! user group the cache carries then decides who the session on it is.
//!
//! RULE: the endpoint a service publishes for a resource's data plane is an address a connection
//! to that resource is ACCEPTED at, dialled exactly as published, with nothing resolving,
//! rewriting or re-spelling it on the way (`ServerlessCache$Endpoint` / `$ReaderEndpoint` target
//! `Endpoint`, "represents the information required for client programs to connect to a cache
//! node", `Endpoint$Address` "the DNS hostname of the cache node" and `Endpoint$Port` "the port
//! number that the cache engine is listening on"). So both members of the pair are the host and
//! the port one of this emulator's own sockets really answers at — the port included, because a
//! socket accepts a connection on the port it listens on and on no other — and a cache the
//! control plane reports `available` answers a client's FIRST connection there. A serverless cache
//! is served TLS-only, which is the only way ElastiCache serves one.
//!
//! The rows span what the rule generalises over: the ENGINE the cache runs (both spellings of the
//! engine this emulator serves a RESP data plane for, plus one it serves no wire for at all, which
//! keeps the name ElastiCache's own DNS zone would give it beside the port that engine's clients
//! connect to), the ROLE the endpoint is published for (the writer's and the reader's, two sockets
//! over one keyspace), WHICH cache of the account published it (two per engine, which never share
//! an endpoint), the OPERATION the pair is read from (the create's own answer, a
//! `DescribeServerlessCaches` poll and `ModifyServerlessCache`'s answer) and the CREDENTIAL a
//! session presents (none, a token made out for another user of the same group, and the user's
//! own). The recorded case — an available Valkey cache whose IAM user's presigned connect token
//! opens a session on the endpoint it published, writes a key and reads it back — is one row of it.
//!
//! WHO is served at such an endpoint is the cache's SECURITY GROUPS' to say, and the port those
//! rules are read against is the port the cache ENGINE accepts connections on
//! (`state::serverless_endpoint_ports`) rather than the port of the socket serving it: every
//! guarded cache here is admitted by a rule naming that engine port alone, so a connection the
//! rules did not admit would be dropped and the dial below would fail.
//!
//! Every data-plane assertion goes over a socket of this machine dialled at the published pair and
//! a TLS handshake this emulator's own certificate answers; the control plane is driven through
//! the production router, nothing waits a fixed time for a status, and nothing reaches into the
//! service's state except the account's IAM records, which are what a presigned token's credential
//! is resolved against.

use std::collections::BTreeSet;

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::cache_cluster_lifecycle::{account_subnet_ids, subnet_pairs};
use crate::cache_data_plane::{
    command, endpoint_of, given_account_access_key, iam_token, open_tls, Resp, Session,
    CLIENT_KEY_ID,
};
use crate::harness::{
    assert_own_endpoint, params, poll_until, settle_pending_changes, Emulator, Reply, REGION,
};

/// One engine row: the engine the caches of the row run, and what their endpoints must carry.
#[derive(Debug, Clone, Copy)]
struct EngineRow {
    /// What this row is, named in every assertion.
    case: &'static str,
    /// The `Engine` every cache of the row is created with, in the spelling the client wrote.
    engine: &'static str,
    /// Whether this emulator serves that engine's wire: a Valkey / Redis OSS cache is served a
    /// RESP data plane of its own, and a Memcached cache — whose clients speak another protocol —
    /// is served none, so it keeps the name ElastiCache's own zone would give it.
    served: bool,
    /// The port that engine's clients WRITE through, which an unserved cache publishes beside
    /// that name. Source: the engines' own client ports (Valkey / Redis OSS 6379, Memcached
    /// 11211 — `state::default_port`, read off the service here so the figure is not written
    /// down twice).
    unserved_ports: Option<(&'static str, &'static str)>,
}

/// Every engine a serverless cache runs on.
const ENGINES: &[EngineRow] = &[
    EngineRow {
        case: "valkey",
        engine: "valkey",
        served: true,
        unserved_ports: None,
    },
    EngineRow {
        case: "redis OSS",
        engine: "redis",
        served: true,
        unserved_ports: None,
    },
    EngineRow {
        case: "memcached",
        engine: "memcached",
        served: false,
        unserved_ports: Some(("11211", "11211")),
    },
];

/// The key a dialled session writes and reads back.
const KEY: &str = "host-socket:key";

/// The password the `default`-named member of a group holds. It authenticates nothing in the IAM
/// case below: that user is `off`, which is what makes an unauthenticated session a session that
/// is served nothing.
const DEFAULT_USER_PASSWORD: &str = "the-default-users-password";

/// Create the serverless cache `name` on `row`'s engine, guarded by `security_group` in the
/// account's own subnets when one is given, and answer the create's own reply.
async fn create(
    emulator: &Emulator,
    row: &EngineRow,
    name: &str,
    placement: Option<(&str, &[String])>,
    user_group: Option<&str>,
) -> Reply {
    let mut pairs = params(&[("ServerlessCacheName", name), ("Engine", row.engine)]);
    if let Some(group) = user_group {
        pairs.extend(params(&[("UserGroupId", group)]));
    }
    if let Some((security_group, subnets)) = placement {
        pairs.extend(subnet_pairs("SubnetId", subnets));
        pairs.push((
            "SecurityGroupIds.SecurityGroupId.1".to_string(),
            security_group.to_string(),
        ));
    }
    let created = emulator.call("CreateServerlessCache", &pairs).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: CreateServerlessCache must answer 200, got {} {}",
        row.case, created.status, created.body
    );
    created
}

/// Read the cache `name` back until it reports itself `available`, as a client's own convergence
/// loop does — the moment it takes the endpoint and dials it.
async fn available(emulator: &Emulator, case: &str, name: &str) -> Reply {
    poll_until(
        emulator,
        REGION,
        case,
        "the serverless cache reaching available",
        "DescribeServerlessCaches",
        &params(&[("ServerlessCacheName", name)]),
        |reply| reply.text("Status") == Some("available"),
    )
    .await
}

/// The writer and the reader endpoint one reply publishes, as `(address, port)` pairs.
fn both_endpoints(reply: &Reply, case: &str) -> ((String, String), (String, String)) {
    (
        endpoint_of(reply, "Endpoint/Address", "Endpoint/Port", case),
        endpoint_of(reply, "ReaderEndpoint/Address", "ReaderEndpoint/Port", case),
    )
}

/// Assert both endpoints `reply` publishes are what `row` requires of them, and answer the two
/// pairs.
///
/// A SERVED role is published at a pair of this emulator's own — an address it answers on and a
/// port the core assigned one of its sockets — which [`dialed`] then opens a connection to. An
/// unserved role keeps the name ElastiCache's own zone would give the cache, which names the
/// cache, beside the port that engine's clients connect to.
fn assert_published_pairs(
    row: &EngineRow,
    where_from: &str,
    name: &str,
    reply: &Reply,
) -> ((String, String), (String, String)) {
    let case = row.case;
    let (writer, reader) = both_endpoints(reply, case);
    let unserved = row.unserved_ports;
    for (what, endpoint, unserved_port) in [
        ("the writer endpoint", &writer, unserved.map(|ports| ports.0)),
        ("the reader endpoint", &reader, unserved.map(|ports| ports.1)),
    ] {
        let (address, port) = endpoint;
        match unserved_port {
            None => assert_own_endpoint(
                case,
                &format!("{what} ({where_from})"),
                address,
                Some(port.as_str()),
            ),
            Some(expected) => {
                assert!(
                    address.starts_with(&format!("{name}-")),
                    "case {case:?} ({where_from}): {what} of a cache this emulator serves no \
                     wire for must name the cache, got {address:?}"
                );
                assert_eq!(
                    port, expected,
                    "case {case:?} ({where_from}): {what} of a cache this emulator serves no \
                     wire for must carry the port the {} engine listens on for its role \
                     ({expected}), got {port}",
                    row.engine
                );
            }
        }
    }
    assert_ne!(
        (writer.0.as_str(), writer.1.as_str()),
        (reader.0.as_str(), reader.1.as_str()),
        "case {case:?} ({where_from}): the reader endpoint must be an endpoint of its own, got \
         the writer's {}:{} twice",
        writer.0,
        writer.1
    );
    (writer, reader)
}

/// Open a TLS session at the pair the control plane published, over an ordinary socket of this
/// machine — the client every caller of this emulator that is not code this emulator itself runs
/// has.
///
/// This crate's own socket client ([`crate::cache_data_plane::open_tls`]) is what dials it, so the
/// published pair is held to exactly what that client requires: an address that IS the interface
/// the core binds its listeners on, a port a connection to is accepted at, and a TLS handshake
/// answered there. A pair carrying anything else fails here, naming the address and the port it
/// published — the one thing a published endpoint must never be.
async fn dialed(case: &str, what: &str, address: &str, port: &str) -> Session {
    open_tls(&format!("{case:?}: {what}"), address, port).await
}

/// The ports the security group guarding a serverless cache admits: the ports the ENGINE behind
/// such a cache listens on for its two roles, asked of the service rather than written here, so
/// the rule a client writes is the rule the cache is judged by.
async fn admit_the_caches_clients(emulator: &Emulator, engine: &str, security_group: &str) {
    let (writer, reader) = state::serverless_endpoint_ports(engine);
    for port in BTreeSet::from([writer, reader]) {
        emulator
            .authorize_tcp_ingress_from_anywhere(security_group, port)
            .await;
    }
}

#[tokio::test]
async fn every_serverless_cache_endpoint_answers_a_tls_socket_of_this_machine() {
    let emulator = Emulator::new();
    let subnets = account_subnet_ids(&emulator).await;

    // Two caches per engine, placed in the account's own subnets and guarded by a security group
    // of its own: what the suite sees is what an account with more than one cache sees.
    let mut named: Vec<(&EngineRow, String)> = Vec::new();
    for row in ENGINES {
        let security_group = emulator
            .security_group_named(&format!("host-socket-serverless-{}", row.engine))
            .await;
        admit_the_caches_clients(&emulator, row.engine, &security_group).await;
        for which in ["first", "second"] {
            let name = format!("host-socket-{}-{which}", row.engine);
            let created = create(
                &emulator,
                row,
                &name,
                Some((security_group.as_str(), &subnets[..2])),
                None,
            )
            .await;
            // The create's OWN answer already publishes both pairs, while the cache is creating.
            assert_published_pairs(row, "the create's own answer", &name, &created);
            named.push((row, name));
        }
    }
    // The clock owes each cache `available`, and the suite drives that clock rather than waiting
    // for it to pass.
    settle_pending_changes(&emulator);

    // Every pair the account's caches published, so no two of them are reached at one endpoint
    // while they are all reachable.
    let mut endpoints: BTreeSet<(String, String)> = BTreeSet::new();
    for (row, name) in &named {
        let described = available(&emulator, row.case, name).await;
        let (writer, reader) = assert_published_pairs(row, "the poll", name, &described);

        // A read changes nothing a later reader sees: the second poll publishes the same pairs.
        let again = available(&emulator, row.case, name).await;
        assert_eq!(
            both_endpoints(&again, row.case),
            (writer.clone(), reader.clone()),
            "case {:?}: a second poll of {name} must publish the endpoints the first did",
            row.case
        );
        for (what, endpoint) in [("the writer endpoint", &writer), ("the reader endpoint", &reader)]
        {
            assert!(
                endpoints.insert(endpoint.clone()),
                "case {:?}: {what} of {name}, {}:{}, is already published by another endpoint of \
                 the account",
                row.case,
                endpoint.0,
                endpoint.1
            );
        }

        if !row.served {
            continue;
        }
        // The pair the client was handed is dialled exactly as published, over a socket of this
        // machine: the writer takes the write, the reader answers what the writer wrote and
        // refuses a write of its own, and the key belongs to THIS cache's keyspace.
        let key = format!("{name}:{KEY}");
        let mut writer_session = dialed(row.case, "the writer endpoint", &writer.0, &writer.1).await;
        assert_eq!(
            command(row.case, &mut writer_session, &["PING"]).await,
            Resp::Status("PONG".to_string()),
            "case {:?}: the writer endpoint {}:{} must answer PING",
            row.case,
            writer.0,
            writer.1
        );
        assert_eq!(
            command(row.case, &mut writer_session, &["SET", &key, name]).await,
            Resp::Status("OK".to_string()),
            "case {:?}: the writer endpoint {}:{} must take a write",
            row.case,
            writer.0,
            writer.1
        );
        let mut reader_session = dialed(row.case, "the reader endpoint", &reader.0, &reader.1).await;
        assert_eq!(
            command(row.case, &mut reader_session, &["GET", &key]).await,
            Resp::Bulk(name.clone()),
            "case {:?}: the reader endpoint {}:{} must answer what the writer wrote",
            row.case,
            reader.0,
            reader.1
        );
        let refused = command(row.case, &mut reader_session, &["SET", &key, "at-the-reader"]).await;
        assert_eq!(
            refused.error_code(),
            Some("READONLY"),
            "case {:?}: a write on the reader endpoint must be refused READONLY, got {refused:?}",
            row.case
        );
    }

    // The keys each served cache holds are its own: a key written at one cache's writer endpoint
    // is in no other cache's keyspace, which is what makes two published pairs two caches.
    let served: Vec<&(&EngineRow, String)> = named.iter().filter(|(row, _)| row.served).collect();
    for (row, name) in &served {
        let described = available(&emulator, row.case, name).await;
        let ((address, port), _) = both_endpoints(&described, row.case);
        let mut session = dialed(row.case, "the writer endpoint", &address, &port).await;
        for (other_row, other_name) in &served {
            let key = format!("{other_name}:{KEY}");
            let answered = command(row.case, &mut session, &["GET", &key]).await;
            let expected = match other_name == name {
                true => Resp::Bulk((*name).clone()),
                false => Resp::Nil,
            };
            assert_eq!(
                answered, expected,
                "case {:?}: {address}:{port} must answer {expected:?} for the key written at \
                 {other_name} ({}), got {answered:?}",
                row.case, other_row.case
            );
        }
    }
}

#[tokio::test]
async fn a_serverless_cache_moved_onto_a_served_engine_publishes_a_pair_a_socket_reaches() {
    let emulator = Emulator::new();
    let unserved = &ENGINES[2];
    let served = &ENGINES[0];
    let name = "host-socket-moved";
    create(&emulator, unserved, name, None, None).await;
    settle_pending_changes(&emulator);
    let before = available(&emulator, unserved.case, name).await;
    let (writer_before, reader_before) =
        assert_published_pairs(unserved, "the poll before the move", name, &before);

    // "Modifies the engine listed in a serverless cache request": a cache moved onto an engine
    // this emulator serves is published at the pairs the sockets it gains answer at, rather than
    // left reporting a pair nothing listens at.
    let modified = emulator
        .call(
            "ModifyServerlessCache",
            &params(&[
                ("ServerlessCacheName", name),
                ("Engine", served.engine),
                ("MajorEngineVersion", "8"),
            ]),
        )
        .await;
    assert_eq!(
        modified.status, 200,
        "case {:?}: ModifyServerlessCache must answer 200, got {} {}",
        served.case, modified.status, modified.body
    );
    let (writer_after, reader_after) =
        assert_published_pairs(served, "the modify's own answer", name, &modified);
    for (what, before, after) in [
        ("the writer endpoint", &writer_before, &writer_after),
        ("the reader endpoint", &reader_before, &reader_after),
    ] {
        assert_ne!(
            before, after,
            "case {:?}: {what} must be the endpoint the cache gained on the engine it was moved \
             onto, not the pair it was published at before the move",
            served.case
        );
    }

    // And the read past the modify publishes the same pairs, because they are the stored ones —
    // each of them dialled over a socket of this machine.
    settle_pending_changes(&emulator);
    let described = available(&emulator, served.case, name).await;
    assert_eq!(
        both_endpoints(&described, served.case),
        (writer_after.clone(), reader_after.clone()),
        "case {:?}: the poll after the modify must publish what the modify did",
        served.case
    );
    let mut writer_session = dialed(
        served.case,
        "the writer endpoint after the move",
        &writer_after.0,
        &writer_after.1,
    )
    .await;
    assert_eq!(
        command(served.case, &mut writer_session, &["SET", KEY, "after-the-move"]).await,
        Resp::Status("OK".to_string()),
        "case {:?}: the writer endpoint the cache gained must take a write",
        served.case
    );
    let mut reader_session = dialed(
        served.case,
        "the reader endpoint after the move",
        &reader_after.0,
        &reader_after.1,
    )
    .await;
    assert_eq!(
        command(served.case, &mut reader_session, &["GET", KEY]).await,
        Resp::Bulk("after-the-move".to_string()),
        "case {:?}: the reader endpoint the cache gained must answer what the writer wrote",
        served.case
    );
}

/// The user ids of one row: the group's `default`-named member, the IAM user whose token opens
/// the session, and a SECOND IAM user of the same group, whose name that token is then presented
/// under.
fn user_ids(row: &EngineRow) -> (String, String, String) {
    (
        format!("iam-{}-default", row.engine),
        format!("iam-{}-user", row.engine),
        format!("iam-{}-other", row.engine),
    )
}

/// Create the three users of `row` and the user group holding them, and wait for the group to
/// reach `active` — the only status a cache may be attached to one in.
async fn user_group(emulator: &Emulator, row: &EngineRow) -> String {
    let (default_user, iam_user, other_user) = user_ids(row);
    // The group's `default`-named member is `off -@all`, the RBAC posture AWS documents for a
    // cache whose clients all authenticate: traffic that presents no credential is served nothing.
    let mut requests = vec![params(&[
        ("UserId", default_user.as_str()),
        ("UserName", "default"),
        ("Engine", row.engine),
        ("AccessString", "off -@all"),
        ("Passwords.member.1", DEFAULT_USER_PASSWORD),
    ])];
    // The IAM-authenticated users: ElastiCache requires such a user's id and name to be
    // identical, and its credential is a presigned request to connect as itself.
    for id in [&iam_user, &other_user] {
        requests.push(params(&[
            ("UserId", id.as_str()),
            ("UserName", id.as_str()),
            ("Engine", row.engine),
            ("AccessString", "on ~* +@all"),
            ("AuthenticationMode.Type", "iam"),
        ]));
    }
    for request in &requests {
        let created = emulator.call("CreateUser", request).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: CreateUser {request:?} must answer 200, got {} {}",
            row.case, created.status, created.body
        );
    }
    let group_id = format!("iam-{}-group", row.engine);
    let created = emulator
        .call(
            "CreateUserGroup",
            &params(&[
                ("UserGroupId", group_id.as_str()),
                ("Engine", row.engine),
                ("UserIds.member.1", default_user.as_str()),
                ("UserIds.member.2", iam_user.as_str()),
                ("UserIds.member.3", other_user.as_str()),
            ]),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {:?}: CreateUserGroup must answer 200, got {} {}",
        row.case, created.status, created.body
    );
    settle_pending_changes(emulator);
    poll_until(
        emulator,
        REGION,
        row.case,
        "the user group reaching active",
        "DescribeUserGroups",
        &params(&[("UserGroupId", group_id.as_str())]),
        |reply| reply.text("member/Status") == Some("active"),
    )
    .await;
    group_id
}

/// Assert that a session which has NOT authenticated is served nothing, whichever command it
/// sends.
async fn assert_serves_nothing(case: &str, what: &str, session: &mut Session, sent: &[&str]) {
    let refused = command(case, session, sent).await;
    assert_eq!(
        refused,
        Resp::Error("NOAUTH Authentication required.".to_string()),
        "case {case:?}: {sent:?} on {what}, on a session that has not authenticated, must be \
         refused NOAUTH while the group's default user is off, got {refused:?}"
    );
}

#[tokio::test]
async fn an_iam_token_opens_a_session_on_the_endpoint_a_serverless_cache_publishes_to_the_host() {
    // IAM is mounted beside this service on the one shared engine, the way the assembled emulator
    // mounts it: the credential a presigned connect token names is resolved against the account's
    // own records.
    let emulator = Emulator::with_identity();
    given_account_access_key(&emulator, CLIENT_KEY_ID);
    let subnets = account_subnet_ids(&emulator).await;

    for row in ENGINES.iter().filter(|row| row.served) {
        let (_, iam_user, other_user) = user_ids(row);
        let group_id = user_group(&emulator, row).await;
        let security_group = emulator
            .security_group_named(&format!("iam-session-{}", row.engine))
            .await;
        admit_the_caches_clients(&emulator, row.engine, &security_group).await;
        let name = format!("iam-{}-cache", row.engine);
        create(
            &emulator,
            row,
            &name,
            Some((security_group.as_str(), &subnets[..2])),
            Some(group_id.as_str()),
        )
        .await;
        settle_pending_changes(&emulator);
        let described = available(&emulator, row.case, &name).await;
        assert_eq!(
            described.text("UserGroupId"),
            Some(group_id.as_str()),
            "case {:?}: the available cache must report the user group it carries, got {}",
            row.case,
            described.body
        );
        let (writer, reader) = assert_published_pairs(row, "the poll", &name, &described);

        // The token the session presents: a credential is a presigned request to connect as the
        // user it names.
        let own_token = iam_token(&iam_user, CLIENT_KEY_ID);
        let key = format!("{name}:{KEY}");
        for (what, endpoint) in [("the writer endpoint", &writer), ("the reader endpoint", &reader)]
        {
            let (address, port) = endpoint;
            // A client of this machine opens a TLS connection to exactly the pair it was handed,
            // and is accepted there.
            let mut session = dialed(row.case, what, address, port).await;
            // Nothing is served before a credential: every command is refused, and the refused
            // write stores nothing. The write is sent at the endpoint whose role takes writes, so
            // what refuses it is the missing credential rather than the read-only role.
            if what == "the writer endpoint" {
                assert_serves_nothing(row.case, what, &mut session, &["SET", &key, "anonymous"])
                    .await;
            }
            assert_serves_nothing(row.case, what, &mut session, &["GET", &key]).await;

            // The user's own token presented under ANOTHER user of the same group: a token is a
            // credential only for the user it is made out for, so it authenticates nobody here…
            let refused = command(
                row.case,
                &mut session,
                &["AUTH", other_user.as_str(), own_token.as_str()],
            )
            .await;
            assert_eq!(
                refused,
                Resp::Error(
                    "WRONGPASS invalid username-password pair or user is disabled.".to_string()
                ),
                "case {:?}: a token made out for {iam_user} must authenticate nobody as \
                 {other_user} on {what}, got {refused:?}",
                row.case
            );
            // … and leaves the session unauthenticated rather than silently authorized.
            assert_serves_nothing(row.case, what, &mut session, &["GET", &key]).await;

            // The user's own token on the same connection opens the session.
            let opened = command(
                row.case,
                &mut session,
                &["AUTH", iam_user.as_str(), own_token.as_str()],
            )
            .await;
            assert_eq!(
                opened,
                Resp::Status("OK".to_string()),
                "case {:?}: {iam_user}'s own token must open a session on {what}, got {opened:?}",
                row.case
            );

            // What the session then does is the role's. The key the refused session "wrote" is
            // not there: an unauthenticated write stored nothing.
            match what {
                "the writer endpoint" => {
                    let unwritten = command(row.case, &mut session, &["GET", &key]).await;
                    assert_eq!(
                        unwritten,
                        Resp::Nil,
                        "case {:?}: the refused write must have stored nothing, so {key} must \
                         answer the null reply on {what}, got {unwritten:?}",
                        row.case
                    );
                    let written = command(row.case, &mut session, &["SET", &key, "authenticated"])
                        .await;
                    assert_eq!(
                        written,
                        Resp::Status("OK".to_string()),
                        "case {:?}: the authenticated session must take a write on {what}, got \
                         {written:?}",
                        row.case
                    );
                }
                _ => {
                    let refused =
                        command(row.case, &mut session, &["SET", &key, "at-the-reader"]).await;
                    assert_eq!(
                        refused.error_code(),
                        Some("READONLY"),
                        "case {:?}: a write on {what} must be refused READONLY, got {refused:?}",
                        row.case
                    );
                }
            }
            let read = command(row.case, &mut session, &["GET", &key]).await;
            assert_eq!(
                read,
                Resp::Bulk("authenticated".to_string()),
                "case {:?}: a session on {what} must read what the authenticated session wrote \
                 through the writer endpoint, got {read:?}",
                row.case
            );
        }
    }
}
