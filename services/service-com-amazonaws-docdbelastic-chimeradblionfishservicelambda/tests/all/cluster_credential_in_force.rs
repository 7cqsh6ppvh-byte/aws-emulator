// SPDX-License-Identifier: CC0-1.0

//! The CREDENTIAL an open session on an elastic cluster's endpoint is judged by, across an
//! `UpdateCluster` that changes it.
//!
//! RULE: a session on a cluster's document endpoint is authorized by the credential the
//! control plane holds at the time of EACH command — not by the one it presented when it
//! connected — so a command from a session that credential no longer authenticates is refused
//! as an unauthorized one, and a credential the control plane still names the administrator and
//! password of stays in force. `UpdateCluster` "includes updating admin-username/password" and
//! its `authType` "determine[s] where to fetch the password used for accessing the elastic
//! cluster" (`smithy_query(query="operation", operation="UpdateCluster")`), so both the
//! administrator's password and the authentication type decide what that credential is.
//!
//! The rows span what the rule generalises over: which member of the update changed the
//! credential (the password, the authentication type, both at once with another member), which
//! command the superseded session then sends (a read, a write, a listing, the endpoint's own
//! `shardCollection`), which update left the credential alone (another member, the same
//! password re-recorded), and which password a session opened AFTER the change presents.
//!
//! Every assertion goes over a real socket the core opened for the cluster, dialled at the
//! address the control plane published; nothing reaches into the service's state.

use ::bson::{doc, Document};
use ::serde_json::{json, Value};

use crate::cluster_mongo_data_plane::{
    code, errmsg, first_batch, label, member, ok, Emulator, Session, ADMIN_PASSWORD, ADMIN_USER,
    SCRAM_SHA_1,
};

/// The database the suite's documents live in.
const DATABASE: &str = "shop";

/// Apply one update to a cluster and answer the `cluster` it reported.
async fn update_cluster(emulator: &Emulator, case: &str, cluster_arn: &str, patch: Value) -> Value {
    let (status, body) = emulator
        .call(
            "PUT",
            &format!("/cluster/{}", label(cluster_arn)),
            Some(patch),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case}: expected UpdateCluster to answer 200, got {status} with {body}"
    );
    body.get("cluster")
        .cloned()
        .unwrap_or_else(|| panic!("case {case}: the update answers a cluster, got {body}"))
}

/// A session on `endpoint` that has authenticated as `user` with `password`.
async fn admitted(
    emulator: &Emulator,
    case: &str,
    endpoint: &str,
    user: &str,
    password: &str,
) -> Session {
    let mut session = Session::open(emulator, case, endpoint).await;
    let reply = session
        .authenticate(case, SCRAM_SHA_1, user, password)
        .await;
    assert_eq!(
        ok(&reply),
        1.0,
        "case {case}: expected {user} with the password in force to authenticate, got {reply:?}"
    );
    session
}

/// That a reply is the endpoint's refusal of a session it does not authorize: the engine's own
/// `AuthorizationFailed`, which is what an unauthenticated session meets too.
fn assert_unauthorized(case: &str, reply: &Document) {
    assert_eq!(
        ok(reply),
        0.0,
        "case {case}: expected the command to be refused, got {reply:?}"
    );
    assert_eq!(
        code(reply),
        13,
        "case {case}: expected the authorization refusal's code, got {reply:?}"
    );
    assert_eq!(
        reply.get_str("codeName").ok(),
        Some("AuthorizationFailed"),
        "case {case}: expected the authorization refusal's code name, got {reply:?}"
    );
    assert_eq!(
        errmsg(reply),
        "Authorization failed.",
        "case {case}: expected the authorization refusal's sentence, got {reply:?}"
    );
}

/// The commands a superseded session is refused, one per kind the endpoint serves: a read, a
/// write, a listing and the elastic endpoint's own sharding command.
fn commands_outside_the_handshake(collection: &str) -> Vec<(&'static str, &'static str, Document)> {
    vec![
        (
            "a read",
            DATABASE,
            doc! { "find": collection.to_string(), "filter": {} },
        ),
        (
            "a write",
            DATABASE,
            doc! {
                "insert": collection.to_string(),
                "documents": [ doc! { "tenant": "globex" } ],
            },
        ),
        ("a listing", DATABASE, doc! { "listCollections": 1_i32 }),
        (
            "the endpoint's own sharding command",
            "admin",
            doc! {
                "shardCollection": format!("{DATABASE}.{collection}"),
                "key": { "tenant": "hashed" },
            },
        ),
    ]
}

/// RULE: an `UpdateCluster` that changes the credential the cluster's endpoint authenticates a
/// session against is in force on an already-open session's NEXT command, whichever command
/// that is.
#[::tokio::test(flavor = "multi_thread")]
async fn a_changed_credential_is_in_force_on_an_open_sessions_next_command() {
    let emulator = Emulator::new();
    // Each row: the cluster it runs on, and the update that supersedes the credential.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "the administrator's password changed",
            "rotated-elastic",
            json!({ "adminUserPassword": "b-Secret-77" }),
        ),
        (
            "the administrator's password changed to another form",
            "rotated-again-elastic",
            json!({ "adminUserPassword": "Zz9~another-Secret" }),
        ),
        (
            "the authentication type switched to one carrying no password",
            "secret-elastic",
            json!({ "authType": "SECRET_ARN" }),
        ),
        (
            "the password changed alongside another member",
            "resized-elastic",
            json!({ "adminUserPassword": "c-Secret-55", "shardCount": 2 }),
        ),
    ];
    for (case, name, patch) in rows {
        let created = emulator
            .create_cluster(case, name, ADMIN_USER, ADMIN_PASSWORD)
            .await;
        let cluster_arn = member(case, &created, "clusterArn");
        let endpoint = member(case, &created, "clusterEndpoint");
        let mut session = admitted(&emulator, case, &endpoint, ADMIN_USER, ADMIN_PASSWORD).await;
        // The session is serving before the update, so what the rows differ in is the update
        // and nothing else.
        let wrote = session
            .command(
                case,
                DATABASE,
                doc! { "insert": "orders", "documents": [ doc! { "tenant": "acme" } ] },
            )
            .await;
        assert_eq!(
            ok(&wrote),
            1.0,
            "case {case}: expected the admitted session's write to be served, got {wrote:?}"
        );

        let updated = update_cluster(&emulator, case, &cluster_arn, patch).await;
        assert_eq!(
            member(case, &updated, "clusterArn"),
            cluster_arn,
            "case {case}: expected the update to answer the cluster it was addressed to, got \
             {updated}"
        );

        // KEEPING that connection open: every command outside the handshake now meets the
        // endpoint's authorization refusal, because the credential that admitted the session is
        // not the one the cluster holds.
        for (command_case, database, command) in commands_outside_the_handshake("orders") {
            let case = format!("{case}, then {command_case}");
            let reply = session.command(&case, database, command).await;
            assert_unauthorized(&case, &reply);
        }

        // The handshake itself needs no credential, so the connection is still usable: a client
        // learns it has to authenticate again rather than finding the socket gone.
        let ping = session.command(case, "admin", doc! { "ping": 1_i32 }).await;
        assert_eq!(
            ok(&ping),
            1.0,
            "case {case}: expected the handshake to be answered on the open connection, got \
             {ping:?}"
        );
    }
}

/// RULE: a credential is superseded by a change to WHO it authenticates and by nothing else, so
/// an update that leaves the administrator and password as they are leaves every open session
/// serving.
#[::tokio::test(flavor = "multi_thread")]
async fn an_update_that_leaves_the_credential_alone_leaves_an_open_session_serving() {
    let emulator = Emulator::new();
    let case = "an update that is not the credential";
    let created = emulator
        .create_cluster(case, "kept-elastic", ADMIN_USER, ADMIN_PASSWORD)
        .await;
    let cluster_arn = member(case, &created, "clusterArn");
    let endpoint = member(case, &created, "clusterEndpoint");
    let mut session = admitted(&emulator, case, &endpoint, ADMIN_USER, ADMIN_PASSWORD).await;

    // Each row: an applied update that does not change who may read the cluster's documents.
    let rows: Vec<(&str, Value)> = vec![
        ("a shard count change", json!({ "shardCount": 2 })),
        (
            "a backup retention change",
            json!({ "backupRetentionPeriod": 7 }),
        ),
        (
            "a maintenance window change",
            json!({ "preferredMaintenanceWindow": "Tue:03:30-Tue:04:00" }),
        ),
        (
            "a shard capacity change",
            json!({ "shardCapacity": 4 }),
        ),
        (
            "the administrator's password re-recorded as it already is",
            json!({ "adminUserPassword": ADMIN_PASSWORD }),
        ),
    ];
    for (row, patch) in rows {
        let case = format!("{case}: {row}");
        update_cluster(&emulator, &case, &cluster_arn, patch).await;
        // On the SAME still-open connection, the session is served as before: it writes a
        // document and reads it back.
        let wrote = session
            .command(
                &case,
                DATABASE,
                doc! { "insert": "ledger", "documents": [ doc! { "entry": row } ] },
            )
            .await;
        assert_eq!(
            ok(&wrote),
            1.0,
            "case {case}: expected the open session's write to still be served, got {wrote:?}"
        );
        let read = session
            .command(
                &case,
                DATABASE,
                doc! { "find": "ledger", "filter": { "entry": row } },
            )
            .await;
        assert_eq!(
            ok(&read),
            1.0,
            "case {case}: expected the open session's read to still be served, got {read:?}"
        );
        let found = first_batch(&case, &read);
        assert_eq!(
            found.len(),
            1,
            "case {case}: expected the document just written to be read back, got {found:?}"
        );
    }
}

/// RULE: which credential a session has to present is the one the control plane holds when that
/// session authenticates, so after a change the new password admits a session and the
/// superseded one does not — on a fresh connection and on the connection the change refused
/// alike.
#[::tokio::test(flavor = "multi_thread")]
async fn after_a_change_the_password_in_force_admits_a_session_and_the_superseded_one_does_not() {
    let emulator = Emulator::new();
    let case = "a rotated password";
    let created = emulator
        .create_cluster(case, "reauth-elastic", ADMIN_USER, ADMIN_PASSWORD)
        .await;
    let cluster_arn = member(case, &created, "clusterArn");
    let endpoint = member(case, &created, "clusterEndpoint");
    let rotated = "d-Secret-33";

    let mut session = admitted(&emulator, case, &endpoint, ADMIN_USER, ADMIN_PASSWORD).await;
    let wrote = session
        .command(
            case,
            DATABASE,
            doc! { "insert": "orders", "documents": [ doc! { "tenant": "acme" } ] },
        )
        .await;
    assert_eq!(
        ok(&wrote),
        1.0,
        "case {case}: expected the admitted session's write to be served, got {wrote:?}"
    );
    update_cluster(
        &emulator,
        case,
        &cluster_arn,
        json!({ "adminUserPassword": rotated }),
    )
    .await;
    let refused = session
        .command(case, DATABASE, doc! { "find": "orders", "filter": {} })
        .await;
    assert_unauthorized(case, &refused);

    // That same connection may authenticate AGAIN, with the password now in force, and is
    // served the cluster's documents — which are the cluster's and outlive the session that
    // wrote them.
    let readmitted = session
        .authenticate(case, SCRAM_SHA_1, ADMIN_USER, rotated)
        .await;
    assert_eq!(
        ok(&readmitted),
        1.0,
        "case {case}: expected the rotated password to admit the connection again, got \
         {readmitted:?}"
    );
    let read = session
        .command(case, DATABASE, doc! { "find": "orders", "filter": {} })
        .await;
    assert_eq!(
        ok(&read),
        1.0,
        "case {case}: expected the re-admitted session to be served, got {read:?}"
    );
    let found = first_batch(case, &read);
    assert_eq!(
        found.len(),
        1,
        "case {case}: expected the document written before the change to still be there, got \
         {found:?}"
    );

    // A FRESH connection: the rotated password admits it, and the superseded one is an
    // authentication that did not hold.
    let mut fresh = admitted(&emulator, case, &endpoint, ADMIN_USER, rotated).await;
    let served = fresh
        .command(case, DATABASE, doc! { "find": "orders", "filter": {} })
        .await;
    assert_eq!(
        ok(&served),
        1.0,
        "case {case}: expected a fresh session with the rotated password to be served, got \
         {served:?}"
    );
    let mut superseded = Session::open(&emulator, case, &endpoint).await;
    let reply = superseded
        .authenticate(case, SCRAM_SHA_1, ADMIN_USER, ADMIN_PASSWORD)
        .await;
    assert_eq!(
        ok(&reply),
        0.0,
        "case {case}: expected the superseded password to be refused, got {reply:?}"
    );
    assert_eq!(
        code(&reply),
        18,
        "case {case}: expected the authentication refusal's code, got {reply:?}"
    );
    assert_eq!(
        errmsg(&reply),
        "Authentication failed.",
        "case {case}: expected the authentication refusal's sentence, got {reply:?}"
    );
}

/// RULE: an `authType` that names a secret rather than carrying a password leaves the endpoint
/// with no credential at all, so it admits nobody — the change is reported by the control plane
/// and in force on the endpoint.
#[::tokio::test(flavor = "multi_thread")]
async fn an_endpoint_whose_cluster_holds_no_password_admits_nobody() {
    let emulator = Emulator::new();
    let case = "the authentication type switched to a secret";
    let created = emulator
        .create_cluster(case, "secretless-elastic", ADMIN_USER, ADMIN_PASSWORD)
        .await;
    let cluster_arn = member(case, &created, "clusterArn");
    let endpoint = member(case, &created, "clusterEndpoint");
    update_cluster(
        &emulator,
        case,
        &cluster_arn,
        json!({ "authType": "SECRET_ARN" }),
    )
    .await;
    // Read back through the control plane: the change is the cluster's own state, not this
    // call's answer.
    let read = emulator.get_cluster(case, &cluster_arn).await;
    assert_eq!(
        member(case, &read, "authType"),
        "SECRET_ARN",
        "case {case}: expected the read to report the authentication type the update applied, \
         got {read}"
    );
    // No password the client can present is the cluster's, because the cluster holds none.
    for password in [ADMIN_PASSWORD, "e-Secret-11"] {
        let case = format!("{case}, presenting {password:?}");
        let mut session = Session::open(&emulator, &case, &endpoint).await;
        let reply = session
            .authenticate(&case, SCRAM_SHA_1, ADMIN_USER, password)
            .await;
        assert_eq!(
            ok(&reply),
            0.0,
            "case {case}: expected the exchange to be refused, got {reply:?}"
        );
        assert_eq!(
            code(&reply),
            18,
            "case {case}: expected the authentication refusal's code, got {reply:?}"
        );
    }
}
