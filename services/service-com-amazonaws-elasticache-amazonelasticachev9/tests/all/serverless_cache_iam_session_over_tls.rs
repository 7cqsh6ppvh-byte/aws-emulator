// SPDX-License-Identifier: CC0-1.0

//! That the endpoint a SERVERLESS cache publishes is one a client INSIDE the cache's VPC opens a
//! TLS connection to — dialled exactly as it was published, host and port — and that the user
//! group attached to the cache decides who the session on it is.
//!
//! RULE: the endpoint a service publishes for a resource's data plane is an address a connection
//! to that resource is ACCEPTED at, dialled exactly as published, with nothing resolving,
//! rewriting or re-spelling it on the way (`ServerlessCache$Endpoint` /
//! `$ReaderEndpoint` target `Endpoint`, "represents the information required for client programs
//! to connect to a cache node", `Endpoint$Address` "the DNS hostname of the cache node" and
//! `Endpoint$Port` "the port number that the cache engine is listening on"). A serverless cache
//! is reached through a VPC endpoint in the account's own subnets and is served TLS-only, so once
//! it reports `Status` `available` with an `Endpoint`, a TLS connection opened to that address
//! and port from inside that VPC — the vantage point such an endpoint is reachable from, which
//! for this emulator is the code it runs there — is accepted, and what answers it is this cache's
//! own engine, governed by the user group the cache carries
//! (`ServerlessCache$UserGroupId`): an IAM-authenticated user is admitted by a presigned connect
//! token made out for it, the same token presented under another user's name authenticates
//! nobody, and a session that has not authenticated at all is served nothing while the group's
//! `default`-named user is `off`.
//!
//! The rows span what the rule generalises over: the ENGINE the cache runs (both spellings of
//! the engine this emulator serves a RESP data plane for), the ROLE the endpoint is published
//! for (the writer's and the reader's, which are two sockets over one keyspace) and the
//! CREDENTIAL a session presents (none, a token made out for another user of the same group, and
//! the user's own token). The recorded case — a Valkey cache whose IAM user's token opens a
//! session on its writer endpoint — is one row of it.
//!
//! Every assertion here goes over a connection opened at the published endpoint through the
//! register of the planes this emulator serves, after a TLS handshake this emulator's own
//! certificate answers; the control plane is driven through the production router and nothing
//! reaches into the service's state except the account's IAM records, which are what a presigned
//! token's credential is resolved against.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::cache_cluster_lifecycle::{account_subnet_ids, subnet_pairs};
use crate::cache_data_plane::{
    command, endpoint_of, given_account_access_key, iam_token, open_tls_in_vpc, Resp, Session,
    CLIENT_KEY_ID,
};
use crate::harness::{params, poll_until, settle_pending_changes, Emulator, Reply, REGION};

/// One engine row: the engine the cache runs, and the names its fixture resources carry.
#[derive(Debug, Clone, Copy)]
struct EngineRow {
    /// What this row is, named in every assertion.
    case: &'static str,
    /// The `Engine` every resource of the row is created with, in the spelling the client wrote.
    engine: &'static str,
    /// The prefix the row's cache, group and users are named with, so two rows of one account
    /// never share a resource.
    prefix: &'static str,
}

/// The engines this emulator serves a serverless cache's RESP data plane for.
const ROWS: &[EngineRow] = &[
    EngineRow {
        case: "valkey",
        engine: "valkey",
        prefix: "tls-valkey",
    },
    EngineRow {
        case: "redis OSS",
        engine: "redis",
        prefix: "tls-redis",
    },
];

/// The password the group's `default`-named user holds. It never authenticates anything here:
/// the user is `off`, which is what makes an unauthenticated session a session that is served
/// nothing.
const DEFAULT_USER_PASSWORD: &str = "the-default-users-password";

/// The key every row writes through its writer endpoint and reads back through both.
const KEY: &str = "session:key";
/// See [`KEY`].
const VALUE: &str = "written-over-the-published-endpoint";

/// The user ids of one row: the group's `default`-named member, the IAM user whose token opens
/// the session, and a SECOND IAM user of the same group, whose name the first user's token is
/// then presented under.
fn user_ids(row: &EngineRow) -> (String, String, String) {
    (
        format!("{}-default", row.prefix),
        format!("{}-iam-user", row.prefix),
        format!("{}-other-user", row.prefix),
    )
}

/// Create the three users of `row` and the user group holding them, and wait for the group to
/// reach `active` — the only status a cache may be attached to one in.
async fn user_group(emulator: &Emulator, row: &EngineRow) -> String {
    let (default_user, iam_user, other_user) = user_ids(row);
    // The group's `default`-named member is `off -@all`, which is the RBAC posture AWS
    // documents for a cache whose clients all authenticate: traffic that presents no
    // credential is served nothing.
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
        assert_eq!(
            created.text("Status"),
            Some("active"),
            "case {:?}: a created user must report its status, got {}",
            row.case,
            created.body
        );
    }
    let group_id = format!("{}-group", row.prefix);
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
    // The clock owes the group `active` a span after that call, and the suite drives that clock
    // rather than waiting for it to pass — then looks again until the group reports it.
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

/// Create the serverless cache of `row` in the account's own subnets, guarded by a security
/// group that admits its clients, and read it back until it reports itself `available`.
///
/// The ports the group admits are the ports the ENGINE behind such a cache listens on for its
/// two roles (`state::serverless_endpoint_ports`), which is the figure a rule guarding a
/// serverless cache names — asked of the service rather than written here, so the rule a client
/// writes is the rule the cache is judged by.
async fn available_cache(emulator: &Emulator, row: &EngineRow, group_id: &str) -> Reply {
    let name = format!("{}-cache", row.prefix);
    let subnets = account_subnet_ids(emulator).await;
    let security_group = emulator
        .security_groups(row.prefix, 1)
        .await
        .pop()
        .expect("EC2 must mint the security group the cache is guarded by");
    let (writer_port, reader_port) = state::serverless_endpoint_ports(row.engine);
    for port in ::std::collections::BTreeSet::from([writer_port, reader_port]) {
        emulator
            .authorize_tcp_ingress_from_anywhere(&security_group, port)
            .await;
    }
    let mut pairs = params(&[
        ("ServerlessCacheName", name.as_str()),
        ("Engine", row.engine),
        ("UserGroupId", group_id),
    ]);
    pairs.extend(subnet_pairs("SubnetId", &subnets[..2]));
    pairs.push((
        "SecurityGroupIds.SecurityGroupId.1".to_string(),
        security_group,
    ));
    let created = emulator.call("CreateServerlessCache", &pairs).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: CreateServerlessCache must answer 200, got {} {}",
        row.case, created.status, created.body
    );
    assert_eq!(
        created.text("UserGroupId"),
        Some(group_id),
        "case {:?}: the cache must report the user group it carries, got {}",
        row.case,
        created.body
    );
    // The create answers the transient status and the clock owes the cache `available`, which
    // is the moment a client takes its endpoint and dials it.
    settle_pending_changes(emulator);
    poll_until(
        emulator,
        REGION,
        row.case,
        "the serverless cache reaching available",
        "DescribeServerlessCaches",
        &params(&[("ServerlessCacheName", name.as_str())]),
        |reply| reply.text("Status") == Some("available"),
    )
    .await
}

/// Open a TLS session at the endpoint the control plane published, as a client INSIDE the cache's
/// VPC opens one — which for this emulator is the code it runs there, the one client a serverless
/// cache endpoint is reachable from.
///
/// This crate's own in-VPC client ([`crate::cache_data_plane::open_tls_in_vpc`]) is what dials it,
/// so a published endpoint is held to exactly what that client requires: the EXACT published
/// authority has to be the one this cache's own plane is held under, and the connection opened to
/// it has to be answered. An endpoint carrying anything else fails there, naming the address and
/// the port it published.
async fn dial(
    emulator: &Emulator,
    case: &str,
    what: &str,
    address: &str,
    port: &str,
) -> Session {
    open_tls_in_vpc(emulator, &format!("{case:?}: {what}"), address, port).await
}

/// Assert that a session which has NOT authenticated is served nothing, whichever command it
/// sends.
async fn assert_serves_nothing(case: &str, what: &str, session: &mut Session, sent: &[&str]) {
    let refused = command(case, session, sent).await;
    assert_eq!(
        refused.error_code(),
        Some("NOAUTH"),
        "case {case:?}: {sent:?} on {what}, on a session that has not authenticated, must be \
         refused NOAUTH while the group's default user is off, got {refused:?}"
    );
}

#[tokio::test]
async fn an_iam_users_token_opens_a_session_on_the_endpoint_a_serverless_cache_publishes() {
    // IAM is mounted beside this service on the one shared engine, the way the assembled
    // emulator mounts it: the credential a presigned connect token names is resolved against the
    // account's own records.
    let emulator = Emulator::with_identity();
    given_account_access_key(&emulator, CLIENT_KEY_ID);

    for row in ROWS {
        let (_, iam_user, other_user) = user_ids(row);
        let group_id = user_group(&emulator, row).await;
        let described = available_cache(&emulator, row, &group_id).await;
        assert_eq!(
            described.text("UserGroupId"),
            Some(group_id.as_str()),
            "case {:?}: the available cache must still report its user group, got {}",
            row.case,
            described.body
        );
        let (writer_address, writer_port) = endpoint_of(
            &described,
            "Endpoint/Address",
            "Endpoint/Port",
            row.case,
        );
        let (reader_address, reader_port) = endpoint_of(
            &described,
            "ReaderEndpoint/Address",
            "ReaderEndpoint/Port",
            row.case,
        );

        // The token the session presents, and the one the SAME token is presented under another
        // user's name as: a credential is a request to connect as the user it names.
        let own_token = iam_token(&iam_user, CLIENT_KEY_ID);

        for (what, address, port) in [
            ("the writer endpoint", &writer_address, &writer_port),
            ("the reader endpoint", &reader_address, &reader_port),
        ] {
            // A client inside the cache's VPC opens a TLS connection to exactly the pair it
            // was handed: a serverless cache is served TLS-only, so that handshake is the
            // connection.
            let mut session = dial(&emulator, row.case, what, address, port).await;
            assert_serves_nothing(row.case, what, &mut session, &["GET", KEY]).await;

            // The user's own token, presented under ANOTHER user of the same group: a token is
            // a credential only for the user it is made out for, so it authenticates nobody
            // here and leaves the session unauthenticated.
            let refused = command(
                row.case,
                &mut session,
                &["AUTH", other_user.as_str(), own_token.as_str()],
            )
            .await;
            assert_eq!(
                refused.error_code(),
                Some("WRONGPASS"),
                "case {:?}: a token made out for {iam_user} must authenticate nobody as \
                 {other_user} on {what}, got {refused:?}",
                row.case
            );
            assert_serves_nothing(row.case, what, &mut session, &["GET", KEY]).await;

            // And the user's own token on the same connection opens the session: `+OK`.
            let authenticated = command(
                row.case,
                &mut session,
                &["AUTH", iam_user.as_str(), own_token.as_str()],
            )
            .await;
            assert_eq!(
                authenticated,
                Resp::Status("OK".to_string()),
                "case {:?}: {iam_user}'s own token must open a session on {what}, got \
                 {authenticated:?}",
                row.case
            );

            // What that session then does is the role's: the writer takes the write, and the
            // reader answers what the writer wrote and refuses a write of its own.
            match what {
                "the writer endpoint" => {
                    let unwritten = command(row.case, &mut session, &["GET", KEY]).await;
                    assert_eq!(
                        unwritten,
                        Resp::Nil,
                        "case {:?}: a key the cache does not hold must answer the null reply on \
                         {what}, got {unwritten:?}",
                        row.case
                    );
                    let written = command(row.case, &mut session, &["SET", KEY, VALUE]).await;
                    assert_eq!(
                        written,
                        Resp::Status("OK".to_string()),
                        "case {:?}: the session must take a write on {what}, got {written:?}",
                        row.case
                    );
                }
                _ => {
                    let refused = command(row.case, &mut session, &["SET", KEY, "from-a-reader"])
                        .await;
                    assert_eq!(
                        refused.error_code(),
                        Some("READONLY"),
                        "case {:?}: a write on {what} must be refused READONLY, got {refused:?}",
                        row.case
                    );
                }
            }
            let read = command(row.case, &mut session, &["GET", KEY]).await;
            assert_eq!(
                read,
                Resp::Bulk(VALUE.to_string()),
                "case {:?}: a session on {what} must read what was written through the writer \
                 endpoint, got {read:?}",
                row.case
            );
        }
    }
}
