// SPDX-License-Identifier: CC0-1.0

//! The MemoryDB cluster lifecycle, end to end over the wire.
//!
//! Every case here drives the SAME path a client does: an `awsJson1_1` `POST /` with
//! `X-Amz-Target: AmazonMemoryDB.<Operation>` through the multi-service router, so what
//! is asserted is the emulator's HTTP behaviour and not a handler called directly.
//!
//! The rules under test, each over a SET of inputs rather than one recorded request:
//!
//! * a create persists the resource and a later describe answers from that state —
//!   same ARN, endpoint, node type, shard layout and tags;
//! * a cluster's shard layout follows `NumShards` / `NumReplicasPerShard`: `NumShards`
//!   shards covering the protocol's 16384 hash slots contiguously, each with one
//!   primary plus `NumReplicasPerShard` replicas;
//! * an update patches only the members it supplies;
//! * a resource AWS reports in a transient status settles to its terminal status once
//!   the clock owes it, without any caller doing anything;
//! * a listing pages over the whole set in name order for any `MaxResults` the service's
//!   page-size window admits;
//! * naming a resource that is not in state is the modelled not-found fault, and
//!   re-creating one that is is the modelled already-exists fault;
//! * a cluster served WITHOUT in-transit encryption is governed only by the built-in
//!   `open-access` ACL, so pairing `TLSEnabled=false` with a customer-created ACL is the
//!   modelled `InvalidParameterValueException` and persists nothing;
//! * the endpoint a cluster publishes is an address this emulator SERVES: a client that
//!   dials exactly what the control plane announced speaks RESP there, over the cluster's
//!   own keyspace, as the user the cluster's ACL admits it as.

use std::sync::Arc;
use std::time::Duration;

/// The SNAPSHOT side of the cluster lifecycle: a snapshot is a copy of a cluster, so its
/// suite drives this suite's harness (the router, the served cluster, the RESP session)
/// rather than standing up a second one, and is a child module of it.
///
/// It is declared here rather than in `tests/all.rs` because that file is the crate's
/// hand-written test root, which this project's build refuses a fix to edit; a module a
/// suite declares itself is the layout's own escape hatch ("deeper files are declared by
/// their own parent module"). The `#[path]` is what points it into the directory beside
/// this file, because this suite is itself loaded through one.
#[path = "cluster_lifecycle/snapshots.rs"]
pub(crate) mod snapshots;

/// What a served cluster's RESP wire SAYS — the identity it announces, the identity it
/// reports a session as, and how it words an ACL refusal. A child module of this suite for
/// the same reason [`snapshots`] is: it drives this suite's harness (the router, the served
/// cluster, the RESP session) rather than standing up a second one.
#[path = "cluster_lifecycle/resp_engine_identity_and_acl.rs"]
mod resp_engine_identity_and_acl;

/// What a served cluster's RESP wire does NOT serve: the commands and container subcommands
/// whose capability the SERVICE owns, and the wording each is refused with. A child module of
/// this suite for the same reason [`snapshots`] is: it drives this suite's harness (the
/// router, the served cluster, the RESP session) rather than standing up a second one.
#[path = "cluster_lifecycle/restricted_command_surface.rs"]
mod restricted_command_surface;

/// What a served cluster's RESP wire DOES with the keys a client writes: the options and
/// error classes of the string commands, the fields of a hash, and the data type each key
/// holds. A child module of this suite for the same reason [`snapshots`] is: it drives this
/// suite's harness (the router, the served cluster, the RESP session) rather than standing up
/// a second one.
#[path = "cluster_lifecycle/string_and_hash_commands.rs"]
mod string_and_hash_commands;

use serde_json::{json, Value};
use service_com_amazonaws_memorydb_amazonmemorydb::state::{
    ACCESS_CONTROL_PAGE_SIZE_WINDOW, CLUSTER_PAGE_SIZE_WINDOW,
};
use service_com_amazonaws_memorydb_amazonmemorydb::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test's requests are signed for. Every ARN and endpoint the emulator
/// mints must carry it, rather than a constant baked into the service.
const REGION: &str = "us-west-2";

/// The account id every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// Longer than `crate`-side `SETTLE_AFTER`, so a transient status is certainly due by
/// the time the test looks again. The emulator stores the due instant and never
/// sleeps; only the suites that assert a settled status wait, and they block the test
/// thread rather than awaiting, because the workspace's `tokio` is declared without
/// the `time` feature (`#[tokio::test]` / `#[tokio::main]` only).
const PAST_SETTLE: Duration = Duration::from_millis(700);

/// How long a wait for a transition the clock owes may take before the test gives up.
///
/// Generous on purpose: what is waited for is a CONDITION the emulator records a due
/// instant for, so the wait ends as soon as the next poll sees it, and a loaded or slow
/// host only costs the test another look rather than a failure.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Poll `DescribeClusters` for the cluster `name` until it reports `status`, as a client
/// polls for the transition the clock owes it, and answer the body that reported it.
///
/// The wait is for the CONDITION rather than for a fixed time: the emulator stores the due
/// instant and never sleeps, so whichever poll first observes it ends the wait, on a fast
/// host and a loaded one alike.
pub(crate) async fn poll_cluster_status(
    router: &MultiServiceRouter,
    name: &str,
    status: &str,
    case: &str,
) -> Value {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let described = ok(
            router,
            "DescribeClusters",
            &json!({ "ClusterName": name }),
            case,
        )
        .await;
        if described["Clusters"][0]["Status"] == json!(status) {
            return described;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the cluster must reach {status}, got {described}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The number of hash slots a cluster spreads over its shards (Redis OSS / Valkey
/// cluster protocol: slots `0..=16383`).
const TOTAL_SLOTS: i64 = 16_384;

/// The service's published layout bounds, mirrored from
/// `crate::state::MAX_SHARDS_PER_CLUSTER` (MemoryDB's per-cluster shard quota) and
/// `MAX_REPLICAS_PER_SHARD` (`NumReplicasPerShard`: "The maximum is 5"). Each is
/// exercised AT the bound and one past it.
const MAX_SHARDS: i64 = 500;
const MAX_REPLICAS: i64 = 5;

/// A router with just this service mounted, on one shared engine — what
/// `core/router` builds, narrowed to the service under test.
///
/// `pub(crate)` so the other suites in this test crate drive the SAME harness rather
/// than standing up a second one.
pub(crate) fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// Call one operation, signed for `region`, and return `(status, body)`.
///
/// The `Authorization` header carries a SigV4 credential scope naming `memorydb` in
/// that region: that is how the router picks this service, and how the handler learns
/// the region a resource it mints belongs to.
pub(crate) async fn call_signed(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://memory-db.{region}.amazonaws.com/"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AmazonMemoryDB.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTESTTEST/20260101/{region}/memorydb/\
                 aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }))
    };
    (status, parsed)
}

/// Call one operation signed for [`REGION`], and return `(status, body)`.
pub(crate) async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call_signed(router, REGION, operation, body).await
}

/// Call an operation that must succeed, returning its body.
pub(crate) async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value, case: &str) -> Value {
    let (status, body) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {body}"
    );
    body
}

/// The wire error code of a failure body (`__type`, with any namespace prefix dropped).
pub(crate) fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `Message` of a failure body, under either spelling the wire uses for it.
///
/// `pub(crate)` beside [`error_code`], so a suite asserting on a refusal's wording reads
/// the message the same way every other suite does.
pub(crate) fn error_message(body: &Value, case: &str) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a message in {body}"))
        .to_string()
}

/// Create an ACL, the step a client takes before it creates clusters. No wait: an
/// ACL's status gates nothing, and only the suite that asserts the settle pays for it.
async fn acl(router: &MultiServiceRouter, name: &str) {
    ok(router, "CreateACL", &json!({ "ACLName": name }), name).await;
}

/// `Shards[*].Slots` of one cluster, as `(first, last)` pairs in shard order.
fn slot_ranges(cluster: &Value, case: &str) -> Vec<(i64, i64)> {
    cluster
        .get("Shards")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected Shards in {cluster}"))
        .iter()
        .map(|shard| {
            let slots = shard
                .get("Slots")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected Slots in {shard}"));
            let (first, last) = slots
                .split_once('-')
                .unwrap_or_else(|| panic!("case {case:?}: malformed Slots {slots:?}"));
            (
                first.parse().expect("a slot number"),
                last.parse().expect("a slot number"),
            )
        })
        .collect()
}

/// A resource belongs to the region the request that created it was signed for, and it
/// keeps that region for the rest of its life: a later call signed elsewhere reports
/// the same ARN, endpoints and zones rather than rewriting them.
#[tokio::test]
async fn a_resource_keeps_the_region_it_was_created_in() {
    const OTHER_REGION: &str = "eu-west-1";
    let router = router();

    // The region comes from the request, not from a constant in the service: the same
    // create signed in two regions mints two differently-scoped ARNs.
    for region in [REGION, OTHER_REGION] {
        let case = format!("created in {region}");
        let (status, body) = call_signed(
            &router,
            region,
            "CreateACL",
            &json!({ "ACLName": format!("acl-{region}") }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: got {status} with {body}");
        assert_eq!(
            body["ACL"]["ARN"],
            json!(format!("arn:aws:memorydb:{region}:{ACCOUNT}:acl/acl-{region}")),
            "case {case:?}: the ARN must carry the request's region, got {body}"
        );
    }

    let case = "cross-region resize";
    let created = call_signed(
        &router,
        REGION,
        "CreateCluster",
        &json!({
            "ClusterName": "homed",
            "NodeType": "db.t4g.small",
            "ACLName": format!("acl-{REGION}"),
            "NumShards": 2,
        }),
    )
    .await
    .1;
    let created_arn = created["Cluster"]["ARN"].clone();
    let created_endpoint = created["Cluster"]["ClusterEndpoint"].clone();

    // The resize is signed for ANOTHER region. It must not move the cluster.
    let (status, resized) = call_signed(
        &router,
        OTHER_REGION,
        "UpdateCluster",
        &json!({ "ClusterName": "homed", "ShardConfiguration": { "ShardCount": 3 } }),
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: got {status} with {resized}");
    let resized = &resized["Cluster"];
    assert_eq!(
        resized["ARN"], created_arn,
        "case {case:?}: the ARN must not follow the caller's region, got {resized}"
    );
    assert_eq!(
        resized["ClusterEndpoint"], created_endpoint,
        "case {case:?}: the configuration endpoint must not move, got {resized}"
    );
    let shards = resized["Shards"].as_array().expect("Shards is a list");
    assert_eq!(
        shards.len(),
        3,
        "case {case:?}: the resize must still apply, got {resized}"
    );
    for shard in shards {
        for node in shard["Nodes"].as_array().expect("Nodes is a list") {
            // A re-laid node is published at the address the cluster's data plane answers
            // at — the endpoint a client of this cluster already holds — rather than at a
            // name nothing is listening on. The resize must not move it.
            assert_eq!(
                node["Endpoint"], created_endpoint,
                "case {case:?}: a re-laid node must be published at the address the cluster \
                 is served at, got {node}"
            );
            assert!(
                node["AvailabilityZone"]
                    .as_str()
                    .is_some_and(|zone| zone.starts_with(REGION)),
                "case {case:?}: a re-laid node's zone must stay in the cluster's region, \
                 got {node}"
            );
        }
    }
}

/// A resource AWS reports in a transient status settles to its terminal status once
/// the clock owes it — the ACL half of the rule the lifecycle suite checks on clusters.
#[tokio::test]
async fn a_new_acl_settles_from_creating_to_active() {
    let router = router();
    let case = "acl settle";
    // The ACL's member has to be a user that exists: a membership names users.
    ok(
        &router,
        "CreateUser",
        &json!({
            "UserName": "app-user",
            "AccessString": "on ~* &* +@all",
            "AuthenticationMode": { "Type": "password", "Passwords": ["Aa1!Aa1!Aa1!Aa1!"] },
        }),
        case,
    )
    .await;
    let created = ok(
        &router,
        "CreateACL",
        &json!({ "ACLName": "settling-acl", "UserNames": ["app-user"] }),
        case,
    )
    .await;
    assert_eq!(
        created["ACL"]["Status"], "creating",
        "case {case:?}: a just-created ACL is not active yet, got {created}"
    );
    assert_eq!(
        created["ACL"]["ARN"],
        json!(format!("arn:aws:memorydb:{REGION}:{ACCOUNT}:acl/settling-acl")),
        "case {case:?}: expected a region- and account-correct ARN, got {created}"
    );

    std::thread::sleep(PAST_SETTLE);
    let described = ok(
        &router,
        "DescribeACLs",
        &json!({ "ACLName": "settling-acl" }),
        case,
    )
    .await;
    assert_eq!(
        described["ACLs"][0]["Status"], "active",
        "case {case:?}: expected the ACL to have settled, got {described}"
    );
    assert_eq!(
        described["ACLs"][0]["UserNames"],
        json!(["app-user"]),
        "case {case:?}: the stored user names must round-trip, got {described}"
    );
}

/// THE WHOLE WORKFLOW the issue's "done when" names, on one shared store:
/// CreateACL → CreateCluster → DescribeClusters → DescribeACLs → UpdateCluster →
/// DescribeClusters → DeleteCluster → DescribeClusters.
#[tokio::test]
async fn the_cluster_lifecycle_is_served_from_persisted_state() {
    let router = router();
    let case = "lifecycle";
    acl(&router, "demo-acl").await;
    let created = ok(
        &router,
        "CreateCluster",
        &json!({
            "ClusterName": "demo",
            "NodeType": "db.t4g.small",
            "ACLName": "demo-acl",
            "NumShards": 2,
            "Description": "created",
            "Tags": [{ "Key": "team", "Value": "platform" }],
        }),
        case,
    )
    .await;
    let created = &created["Cluster"];
    assert_eq!(
        created["Status"], "creating",
        "case {case:?}: a just-created cluster is not serving yet, got {created}"
    );
    assert_eq!(
        created["ARN"],
        json!(format!("arn:aws:memorydb:{REGION}:{ACCOUNT}:cluster/demo")),
        "case {case:?}: expected a region- and account-correct ARN, got {created}"
    );
    assert_eq!(
        created["ClusterEndpoint"]["Port"],
        json!(6379),
        "case {case:?}: expected the default port, got {created}"
    );
    let endpoint = created["ClusterEndpoint"]["Address"].clone();
    // The address the cluster is PUBLISHED at is an address this emulator serves its data
    // plane at, not a name under MemoryDB's own DNS zone, which resolves to nothing here:
    // the cluster's own address in the loopback block the core binds its listeners on. That
    // it is dialled and answers RESP there is
    // [`a_published_cluster_endpoint_serves_resp_from_the_clusters_own_keyspace`]'s subject.
    assert!(
        endpoint
            .as_str()
            .is_some_and(|address| address.parse::<std::net::Ipv4Addr>().is_ok_and(
                |address| address.is_loopback()
            )),
        "case {case:?}: expected an address this emulator serves the cluster at, got {endpoint}"
    );

    // The cluster settles to `available` because the clock owed it, with no caller
    // doing anything but looking.
    let described = poll_cluster_status(&router, "demo", "available", case).await;
    let described = &described["Clusters"][0];
    assert_eq!(
        described["Status"], "available",
        "case {case:?}: expected the cluster to have settled, got {described}"
    );
    for member in [
        "Name",
        "NodeType",
        "NumberOfShards",
        "ACLName",
        "ARN",
        "Description",
        "ClusterEndpoint",
    ] {
        assert_eq!(
            described[member], created[member],
            "case {case:?}: {member} must round-trip through state, got {described}"
        );
    }
    assert!(
        described.get("Shards").is_none(),
        "case {case:?}: Shards is reported only when ShowShardDetails is set, got {described}"
    );

    // The ACL reports the cluster that references it.
    let acls = ok(
        &router,
        "DescribeACLs",
        &json!({ "ACLName": "demo-acl" }),
        case,
    )
    .await;
    assert_eq!(
        acls["ACLs"][0]["Clusters"],
        json!(["demo"]),
        "case {case:?}: an ACL lists the clusters using it, got {acls}"
    );

    // The update is visible in the next describe, and only the supplied members move.
    let updated = ok(
        &router,
        "UpdateCluster",
        &json!({
            "ClusterName": "demo",
            "Description": "updated",
            "SnapshotRetentionLimit": 3,
        }),
        case,
    )
    .await;
    assert_eq!(
        updated["Cluster"]["Status"], "updating",
        "case {case:?}: an accepted update leaves the cluster updating, got {updated}"
    );
    let after = poll_cluster_status(&router, "demo", "available", case).await;
    let after = &after["Clusters"][0];
    assert_eq!(
        after["Description"], "updated",
        "case {case:?}: expected the update to be visible, got {after}"
    );
    assert_eq!(
        after["SnapshotRetentionLimit"],
        json!(3),
        "case {case:?}: expected the update to be visible, got {after}"
    );
    assert_eq!(
        after["NodeType"], created["NodeType"],
        "case {case:?}: an absent member must not change, got {after}"
    );
    assert_eq!(
        after["Status"], "available",
        "case {case:?}: expected the update to have settled, got {after}"
    );

    // The delete answers with the cluster as it was, and removes it from state.
    let deleted = ok(
        &router,
        "DeleteCluster",
        &json!({ "ClusterName": "demo" }),
        case,
    )
    .await;
    assert_eq!(
        deleted["Cluster"]["Status"], "deleting",
        "case {case:?}: a deleted cluster reports deleting, got {deleted}"
    );
    assert_eq!(
        deleted["Cluster"]["Description"], "updated",
        "case {case:?}: the delete answers with the stored cluster, got {deleted}"
    );
    let (status, body) = call(
        &router,
        "DescribeClusters",
        &json!({ "ClusterName": "demo" }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ClusterNotFoundFault"),
        "case {case:?}: the cluster must be gone from state, got {status} with {body}"
    );
    // And the ACL no longer lists it.
    let acls = ok(&router, "DescribeACLs", &json!({}), case).await;
    assert_eq!(
        acls["ACLs"][0]["Clusters"],
        json!([]),
        "case {case:?}: a deleted cluster leaves its ACL, got {acls}"
    );
}

/// The shard layout follows `NumShards` / `NumReplicasPerShard` for ANY combination:
/// `NumShards` shards (default 1) covering `0..=16383` contiguously, each with one
/// primary plus `NumReplicasPerShard` replicas (default 1), on the requested port
/// (default 6379). The layout is persisted, so a describe repeats it exactly.
#[tokio::test]
async fn the_shard_layout_follows_the_requested_shape() {
    let router = router();
    acl(&router, "shape-acl").await;

    // One row per requested shape. The defaults come from the model's own docs:
    // "NumShards ... The default value is 1", "NumReplicasPerShard ... The default
    // value is 1"; 6379 is the Redis OSS / Valkey port MemoryDB serves on.
    struct Shape {
        num_shards: Option<i64>,
        replicas: Option<i64>,
        port: Option<i64>,
        want_shards: usize,
        want_nodes: usize,
        want_port: i64,
        want_mode: &'static str,
    }
    const fn shape(
        num_shards: Option<i64>,
        replicas: Option<i64>,
        port: Option<i64>,
        want_shards: usize,
        want_nodes: usize,
        want_port: i64,
        want_mode: &'static str,
    ) -> Shape {
        Shape {
            num_shards,
            replicas,
            port,
            want_shards,
            want_nodes,
            want_port,
            want_mode,
        }
    }
    let cases = &[
        shape(None, None, None, 1, 2, 6379, "multiaz"),
        shape(Some(1), Some(0), None, 1, 1, 6379, "singleaz"),
        shape(Some(2), Some(1), Some(6380), 2, 2, 6380, "multiaz"),
        shape(Some(3), Some(2), None, 3, 3, 6379, "multiaz"),
        shape(Some(5), Some(0), Some(11_211), 5, 1, 11_211, "singleaz"),
        shape(Some(7), Some(3), None, 7, 4, 6379, "multiaz"),
        // Both published bounds: the largest shard count and the largest replica
        // count the service accepts (MAX_SHARDS_PER_CLUSTER / MAX_REPLICAS_PER_SHARD;
        // one past each is refused in the fault table below).
        shape(Some(MAX_SHARDS), Some(1), None, MAX_SHARDS as usize, 2, 6379, "multiaz"),
        shape(Some(2), Some(MAX_REPLICAS), None, 2, MAX_REPLICAS as usize + 1, 6379, "multiaz"),
    ];

    for (index, expected) in cases.iter().enumerate() {
        let Shape {
            num_shards: shards,
            replicas,
            port,
            want_shards,
            want_nodes,
            want_port,
            want_mode,
        } = expected;
        let name = format!("shape-{index}");
        let case = format!("NumShards={shards:?} NumReplicasPerShard={replicas:?} Port={port:?}");
        let mut request = json!({
            "ClusterName": name,
            "NodeType": "db.r6g.large",
            "ACLName": "shape-acl",
        });
        if let Some(shards) = shards {
            request["NumShards"] = json!(shards);
        }
        if let Some(replicas) = replicas {
            request["NumReplicasPerShard"] = json!(replicas);
        }
        if let Some(port) = port {
            request["Port"] = json!(port);
        }

        let created = ok(&router, "CreateCluster", &request, &case).await;
        let created = created["Cluster"].clone();
        assert_eq!(
            created["NumberOfShards"],
            json!(*want_shards as i64),
            "case {case:?}: expected {want_shards} shards, got {created}"
        );
        assert_eq!(
            created["ClusterEndpoint"]["Port"],
            json!(*want_port),
            "case {case:?}: expected port {want_port}, got {created}"
        );
        assert_eq!(
            created["AvailabilityMode"],
            json!(*want_mode),
            "case {case:?}: expected availability mode {want_mode}, got {created}"
        );

        let ranges = slot_ranges(&created, &case);
        assert_eq!(
            ranges.len(),
            *want_shards,
            "case {case:?}: expected {want_shards} shard entries, got {ranges:?}"
        );
        let mut expected_first = 0;
        for (shard_index, (first, last)) in ranges.iter().enumerate() {
            assert_eq!(
                *first, expected_first,
                "case {case:?}: shard {shard_index} must continue where the previous one \
                 ended, got {ranges:?}"
            );
            assert!(
                last >= first,
                "case {case:?}: shard {shard_index} has an empty slot range, got {ranges:?}"
            );
            expected_first = last + 1;
        }
        assert_eq!(
            expected_first, TOTAL_SLOTS,
            "case {case:?}: the shards must cover every hash slot exactly once, got {ranges:?}"
        );

        let shard_list = created["Shards"].as_array().expect("Shards is a list");
        for shard in shard_list {
            let nodes = shard["Nodes"].as_array().expect("Nodes is a list");
            assert_eq!(
                nodes.len(),
                *want_nodes,
                "case {case:?}: expected {want_nodes} nodes per shard, got {shard}"
            );
            assert_eq!(
                shard["NumberOfNodes"],
                json!(*want_nodes as i64),
                "case {case:?}: NumberOfNodes must match the nodes reported, got {shard}"
            );
            for node in nodes {
                assert_eq!(
                    node["Endpoint"]["Port"],
                    json!(*want_port),
                    "case {case:?}: a node serves the cluster's port, got {node}"
                );
                assert!(
                    node["AvailabilityZone"]
                        .as_str()
                        .is_some_and(|zone| zone.starts_with(REGION)),
                    "case {case:?}: a node is in the request's region, got {node}"
                );
            }
        }

        // The layout is read back from state, not recomputed per call.
        let described = ok(
            &router,
            "DescribeClusters",
            &json!({ "ClusterName": name, "ShowShardDetails": true }),
            &case,
        )
        .await;
        assert_eq!(
            described["Clusters"][0]["Shards"], created["Shards"],
            "case {case:?}: the stored shard layout must be reported unchanged"
        );
    }
}

/// A `ShardConfiguration` or `ReplicaConfiguration` update re-lays the cluster out:
/// the new shard count still covers every hash slot, and each shard carries the new
/// number of nodes. The new layout is persisted, so the next describe repeats it.
#[tokio::test]
async fn an_update_relays_out_the_shards_it_resizes() {
    let router = router();
    acl(&router, "reshape-acl").await;

    // One row per resize. A create without `NumReplicasPerShard` has the modelled
    // default of 1 replica, so a row that supplies no `ReplicaCount` keeps two nodes
    // per shard.
    struct Resize {
        initial: i64,
        shard_count: Option<i64>,
        replica_count: Option<i64>,
        want_shards: usize,
        want_nodes: usize,
    }
    const fn resize(
        initial: i64,
        shard_count: Option<i64>,
        replica_count: Option<i64>,
        want_shards: usize,
        want_nodes: usize,
    ) -> Resize {
        Resize {
            initial,
            shard_count,
            replica_count,
            want_shards,
            want_nodes,
        }
    }
    let cases = &[
        resize(1, Some(3), None, 3, 2),
        resize(4, Some(2), Some(0), 2, 1),
        resize(2, None, Some(2), 2, 3),
        resize(3, Some(1), Some(4), 1, 5),
    ];

    for (index, expected) in cases.iter().enumerate() {
        let Resize {
            initial,
            shard_count,
            replica_count,
            want_shards,
            want_nodes,
        } = expected;
        let name = format!("reshape-{index}");
        let case =
            format!("{initial} shards -> ShardCount={shard_count:?} ReplicaCount={replica_count:?}");
        ok(
            &router,
            "CreateCluster",
            &json!({
                "ClusterName": name,
                "NodeType": "db.r6g.large",
                "ACLName": "reshape-acl",
                "NumShards": initial,
            }),
            &case,
        )
        .await;

        let mut request = json!({ "ClusterName": name });
        if let Some(shard_count) = shard_count {
            request["ShardConfiguration"] = json!({ "ShardCount": shard_count });
        }
        if let Some(replica_count) = replica_count {
            request["ReplicaConfiguration"] = json!({ "ReplicaCount": replica_count });
        }
        let updated = ok(&router, "UpdateCluster", &request, &case).await;
        let updated = updated["Cluster"].clone();
        assert_eq!(
            updated["NumberOfShards"],
            json!(*want_shards as i64),
            "case {case:?}: expected {want_shards} shards after the update, got {updated}"
        );
        let ranges = slot_ranges(&updated, &case);
        assert_eq!(
            ranges.len(),
            *want_shards,
            "case {case:?}: expected {want_shards} shard entries, got {ranges:?}"
        );
        assert_eq!(
            ranges.first().map(|(first, _)| *first),
            Some(0),
            "case {case:?}: the re-laid shards must start at slot 0, got {ranges:?}"
        );
        assert_eq!(
            ranges.last().map(|(_, last)| *last),
            Some(TOTAL_SLOTS - 1),
            "case {case:?}: the re-laid shards must still cover every slot, got {ranges:?}"
        );
        for shard in updated["Shards"].as_array().expect("Shards is a list") {
            assert_eq!(
                shard["Nodes"].as_array().map(Vec::len),
                Some(*want_nodes),
                "case {case:?}: expected {want_nodes} nodes per shard, got {shard}"
            );
        }

        let described = ok(
            &router,
            "DescribeClusters",
            &json!({ "ClusterName": name, "ShowShardDetails": true }),
            &case,
        )
        .await;
        assert_eq!(
            described["Clusters"][0]["Shards"], updated["Shards"],
            "case {case:?}: the re-laid layout must be the one stored"
        );
    }
}

/// Every listing pages over its whole set, in name order, for any `MaxResults` its own
/// surface's page-size window admits: each page is at most `MaxResults` long, the token
/// resumes exactly where the page ended, and the pages concatenated are the full set
/// with nothing repeated or dropped.
#[tokio::test]
async fn listings_page_over_the_whole_set_for_any_page_size() {
    let router = router();
    acl(&router, "page-acl").await;

    // More clusters than the SMALLEST page the cluster listing serves, so a page size at
    // the bottom of its page-size window has to walk several pages to cover the set.
    let names: Vec<String> = (0..CLUSTER_PAGE_SIZE_WINDOW.min + 2)
        .map(|index| format!("page-{index:02}"))
        .collect();
    for name in &names {
        ok(
            &router,
            "CreateCluster",
            &json!({
                "ClusterName": name,
                "NodeType": "db.t4g.small",
                "ACLName": "page-acl",
            }),
            name,
        )
        .await;
    }

    for max_results in [
        CLUSTER_PAGE_SIZE_WINDOW.min,
        CLUSTER_PAGE_SIZE_WINDOW.min + 1,
        CLUSTER_PAGE_SIZE_WINDOW.max,
    ] {
        let case = format!("MaxResults={max_results}");
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut request = json!({ "MaxResults": max_results });
            if let Some(token) = &token {
                request["NextToken"] = json!(token);
            }
            let body = ok(&router, "DescribeClusters", &request, &case).await;
            let page = body["Clusters"].as_array().expect("Clusters is a list");
            assert!(
                i32::try_from(page.len()).unwrap_or(i32::MAX) <= max_results,
                "case {case:?}: a page may hold at most {max_results} items, got {}",
                page.len()
            );
            seen.extend(
                page.iter()
                    .map(|cluster| cluster["Name"].as_str().unwrap_or_default().to_string()),
            );
            pages += 1;
            assert!(
                pages <= names.len() + 1,
                "case {case:?}: paging did not terminate after {pages} pages, saw {seen:?}"
            );
            match body.get("NextToken").and_then(Value::as_str) {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }
        assert_eq!(
            seen, names,
            "case {case:?}: paging must yield every cluster once, in name order"
        );
    }

    // The same rule on the other paginated listing in this slice, over a set larger than
    // the smallest page it serves — the ACL listing reads the ACCESS-CONTROL surface, so
    // it is paged at that surface's own smallest page size.
    let acl_page_size = ACCESS_CONTROL_PAGE_SIZE_WINDOW.min;
    let acl_names: Vec<String> = (0..4)
        .map(|index| format!("page-acl-{index:02}"))
        .collect();
    for name in &acl_names {
        ok(&router, "CreateACL", &json!({ "ACLName": name }), name).await;
    }
    let mut seen: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({ "MaxResults": acl_page_size });
        if let Some(token) = &token {
            request["NextToken"] = json!(token);
        }
        let body = ok(&router, "DescribeACLs", &request, "acl paging").await;
        seen.extend(
            body["ACLs"]
                .as_array()
                .expect("ACLs is a list")
                .iter()
                .map(|acl| acl["Name"].as_str().unwrap_or_default().to_string()),
        );
        match body.get("NextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
    }
    let mut expected_acls: Vec<String> = acl_names.clone();
    // The built-in `open-access` ACL every MemoryDB account already has pages with the
    // created ones, as does the one the clusters above were created on.
    expected_acls.push("open-access".to_string());
    expected_acls.push("page-acl".to_string());
    expected_acls.sort();
    assert_eq!(
        seen, expected_acls,
        "case {:?}: paging must yield every ACL once, in name order",
        "acl paging"
    );
}

/// An `ACL`'s `Clusters` is DERIVED from the clusters referencing it, so it follows
/// creates, updates that repoint a cluster, and deletes.
#[tokio::test]
async fn an_acl_lists_the_clusters_that_reference_it() {
    let router = router();
    acl(&router, "left-acl").await;
    acl(&router, "right-acl").await;

    for (name, acl) in [("one", "left-acl"), ("two", "left-acl"), ("three", "right-acl")] {
        ok(
            &router,
            "CreateCluster",
            &json!({ "ClusterName": name, "NodeType": "db.t4g.small", "ACLName": acl }),
            name,
        )
        .await;
    }

    let membership = |body: &Value, acl: &str| -> Vec<String> {
        body["ACLs"]
            .as_array()
            .expect("ACLs is a list")
            .iter()
            .find(|entry| entry["Name"] == json!(acl))
            .map(|entry| {
                entry["Clusters"]
                    .as_array()
                    .expect("Clusters is a list")
                    .iter()
                    .map(|name| name.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    };

    let body = ok(&router, "DescribeACLs", &json!({}), "initial").await;
    assert_eq!(
        membership(&body, "left-acl"),
        vec!["one", "two"],
        "case {:?}: expected both clusters on the ACL they name, got {body}",
        "initial"
    );
    assert_eq!(
        membership(&body, "right-acl"),
        vec!["three"],
        "case {:?}: expected only its own cluster, got {body}",
        "initial"
    );

    // Repointing a cluster at another ACL moves it between the two lists.
    ok(
        &router,
        "UpdateCluster",
        &json!({ "ClusterName": "two", "ACLName": "right-acl" }),
        "repointed",
    )
    .await;
    let body = ok(&router, "DescribeACLs", &json!({}), "repointed").await;
    assert_eq!(
        membership(&body, "left-acl"),
        vec!["one"],
        "case {:?}: the moved cluster must leave its old ACL, got {body}",
        "repointed"
    );
    assert_eq!(
        membership(&body, "right-acl"),
        vec!["three", "two"],
        "case {:?}: the moved cluster must join its new ACL, got {body}",
        "repointed"
    );
}

/// Naming a resource state does not hold is the modelled not-found fault; re-creating
/// one it does hold is the modelled already-exists fault; an update that asks for
/// nothing is `NoOperationFault`. One table, one refusal rule per row.
#[tokio::test]
async fn resolution_and_conflict_faults_come_from_state() {
    let router = router();
    acl(&router, "fault-acl").await;
    ok(
        &router,
        "CreateCluster",
        &json!({
            "ClusterName": "taken",
            "NodeType": "db.t4g.small",
            "ACLName": "fault-acl",
        }),
        "setup",
    )
    .await;

    let cases: &[(&str, Value, u16, &str)] = &[
        (
            "CreateCluster",
            json!({ "ClusterName": "taken", "NodeType": "db.t4g.small", "ACLName": "fault-acl" }),
            400,
            "ClusterAlreadyExistsFault",
        ),
        (
            "CreateCluster",
            json!({ "ClusterName": "fresh", "NodeType": "db.t4g.small", "ACLName": "no-such-acl" }),
            400,
            "ACLNotFoundFault",
        ),
        ("CreateACL", json!({ "ACLName": "fault-acl" }), 400, "ACLAlreadyExistsFault"),
        (
            "DescribeClusters",
            json!({ "ClusterName": "nope" }),
            400,
            "ClusterNotFoundFault",
        ),
        ("DescribeACLs", json!({ "ACLName": "nope" }), 400, "ACLNotFoundFault"),
        (
            "UpdateCluster",
            json!({ "ClusterName": "nope", "Description": "x" }),
            400,
            "ClusterNotFoundFault",
        ),
        (
            "UpdateCluster",
            json!({ "ClusterName": "taken", "ACLName": "no-such-acl" }),
            400,
            "ACLNotFoundFault",
        ),
        ("UpdateCluster", json!({ "ClusterName": "taken" }), 400, "NoOperationFault"),
        (
            "DeleteCluster",
            json!({ "ClusterName": "nope" }),
            400,
            "ClusterNotFoundFault",
        ),
        // Asked for behaviour this slice cannot perform: told so, rather than a 200
        // that silently took no snapshot / touched no multi-Region cluster.
        (
            "DeleteCluster",
            json!({ "ClusterName": "taken", "FinalSnapshotName": "farewell" }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "DeleteCluster",
            json!({ "ClusterName": "taken", "MultiRegionClusterName": "global" }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "DescribeClusters",
            json!({ "MaxResults": 0 }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "CreateCluster",
            json!({
                "ClusterName": "zero-shards",
                "NodeType": "db.t4g.small",
                "ACLName": "fault-acl",
                "NumShards": 0,
            }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "CreateCluster",
            json!({
                "ClusterName": "negative-replicas",
                "NodeType": "db.t4g.small",
                "ACLName": "fault-acl",
                "NumReplicasPerShard": -1,
            }),
            400,
            "InvalidParameterValueException",
        ),
        // One past each published bound: the layout a cluster may have is capped from
        // ABOVE as well as below, so no request can size the stored shard/node lists.
        (
            "CreateCluster",
            json!({
                "ClusterName": "too-many-shards",
                "NodeType": "db.t4g.small",
                "ACLName": "fault-acl",
                "NumShards": MAX_SHARDS + 1,
            }),
            400,
            "ShardsPerClusterQuotaExceededFault",
        ),
        (
            "CreateCluster",
            json!({
                "ClusterName": "huge-shards",
                "NodeType": "db.t4g.small",
                "ACLName": "fault-acl",
                "NumShards": 2_000_000_000_i64,
                "NumReplicasPerShard": 5,
            }),
            400,
            "ShardsPerClusterQuotaExceededFault",
        ),
        (
            "CreateCluster",
            json!({
                "ClusterName": "too-many-replicas",
                "NodeType": "db.t4g.small",
                "ACLName": "fault-acl",
                "NumReplicasPerShard": MAX_REPLICAS + 1,
            }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "UpdateCluster",
            json!({
                "ClusterName": "taken",
                "ShardConfiguration": { "ShardCount": MAX_SHARDS + 1 },
            }),
            400,
            "ShardsPerClusterQuotaExceededFault",
        ),
        (
            "UpdateCluster",
            json!({
                "ClusterName": "taken",
                "ReplicaConfiguration": { "ReplicaCount": MAX_REPLICAS + 1 },
            }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "UpdateCluster",
            json!({ "ClusterName": "taken", "ShardConfiguration": { "ShardCount": 0 } }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "DescribeClusters",
            json!({ "NextToken": "zzz-no-such-position" }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "DescribeACLs",
            json!({ "NextToken": "zzz-no-such-position" }),
            400,
            "InvalidParameterValueException",
        ),
        (
            "DescribeACLs",
            json!({ "MaxResults": 0 }),
            400,
            "InvalidParameterValueException",
        ),
    ];

    for (operation, request, want_status, want_code) in cases {
        let case = format!("{operation} {request}");
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (*want_status, *want_code),
            "case {case:?}: expected {want_status} {want_code}, got {status} with {body}"
        );
    }

    // The refused calls changed nothing: the one cluster and one ACL are still there.
    let clusters = ok(&router, "DescribeClusters", &json!({}), "unchanged").await;
    assert_eq!(
        clusters["Clusters"]
            .as_array()
            .expect("Clusters is a list")
            .len(),
        1,
        "case {:?}: a refused request must not change state, got {clusters}",
        "unchanged"
    );
}

/// A password that satisfies the service's own password rules, for the ACL users below.
const PASSWORD: &str = "Aa1!Aa1!Aa1!Aa1!";

/// The access string a user with full access carries.
const FULL_ACCESS: &str = "on ~* &* +@all";

/// Create a user with [`PASSWORD`] and an ACL holding it, both of which every cluster that
/// authenticates a client needs.
async fn acl_with_user(router: &MultiServiceRouter, acl: &str, user: &str, case: &str) {
    ok(
        router,
        "CreateUser",
        &json!({
            "UserName": user,
            "AccessString": FULL_ACCESS,
            "AuthenticationMode": { "Type": "password", "Passwords": [PASSWORD] },
        }),
        case,
    )
    .await;
    ok(
        router,
        "CreateACL",
        &json!({ "ACLName": acl, "UserNames": [user] }),
        case,
    )
    .await;
}

/// RULE: a MemoryDB cluster served WITHOUT in-transit encryption carries no credential over
/// that wire, so it is governed only by the service's own built-in `open-access` ACL. A
/// create that pairs `TLSEnabled=false` with any customer-created ACL is refused with the
/// modelled `InvalidParameterValueException` (HTTP 400) naming that ACL, whatever its
/// membership is, and persists nothing; a cluster WITH encryption takes any ACL that
/// exists, and so does a create that leaves `TLSEnabled` out, because MemoryDB encrypts in
/// transit unless a request turns it off.
///
/// The rows span what the rule generalises over: the `TLSEnabled` member (false, true,
/// absent), which ACL the create names (a customer ACL with a member, a customer ACL with
/// none, the built-in one), and how that name is spelled, since a MemoryDB resource name is
/// a case-insensitive identifier.
#[tokio::test]
async fn a_non_tls_cluster_is_served_only_by_the_built_in_open_access_acl() {
    let router = router();
    let case = "tls and acl";
    acl_with_user(&router, "members-acl", "tls-rule-user", case).await;
    // An ACL with NO users at all: the rule is about the ACL being customer-created, not
    // about what it holds, so this one is refused on a non-TLS cluster too.
    ok(
        &router,
        "CreateACL",
        &json!({ "ACLName": "empty-acl" }),
        case,
    )
    .await;

    // (case, the TLSEnabled member, the ACLName as the request spells it, the refusal the
    // service must answer — `None` for a combination it serves)
    let rows: [(&str, Option<bool>, &str, Option<&str>); 7] = [
        (
            "no TLS with a customer ACL that holds a user",
            Some(false),
            "members-acl",
            Some("members-acl"),
        ),
        (
            "no TLS with a customer ACL that holds none",
            Some(false),
            "empty-acl",
            Some("empty-acl"),
        ),
        (
            "no TLS with a customer ACL named in another letter case",
            Some(false),
            "Members-ACL",
            Some("Members-ACL"),
        ),
        ("no TLS with the built-in ACL", Some(false), "open-access", None),
        (
            "no TLS with the built-in ACL in another letter case",
            Some(false),
            "Open-Access",
            None,
        ),
        ("TLS with a customer ACL", Some(true), "members-acl", None),
        ("TLSEnabled left out with a customer ACL", None, "members-acl", None),
    ];

    for (index, (case, tls, acl_name, refused)) in rows.iter().enumerate() {
        let name = format!("tls-row-{index}");
        let mut request = json!({
            "ClusterName": name,
            "NodeType": "db.t4g.small",
            "ACLName": acl_name,
        });
        if let Some(tls) = tls {
            request["TLSEnabled"] = json!(tls);
        }
        let (status, body) = call(&router, "CreateCluster", &request).await;
        match refused {
            None => assert_eq!(
                status, 200,
                "case {case:?}: this combination must be served, got {status} with {body}"
            ),
            Some(named) => {
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (400, "InvalidParameterValueException"),
                    "case {case:?}: expected the modelled refusal, got {status} with {body}"
                );
                assert_eq!(
                    error_message(&body, case),
                    format!(
                        "Custom ACL [{named}] is not supported for non TLS clusters. \
                         Supported ACLs are [open-access]."
                    ),
                    "case {case:?}: the refusal must name the ACL the request asked for, \
                     got {body}"
                );
                // Nothing was persisted, so the cluster the request named is not there.
                // The status this service answers a fault about an absent resource with is
                // [`crate::fault_http_status`]'s subject, not this suite's.
                let (status, body) =
                    call(&router, "DescribeClusters", &json!({ "ClusterName": name })).await;
                assert_eq!(
                    error_code(&body),
                    "ClusterNotFoundFault",
                    "case {case:?}: a refused create must persist nothing, got {status} \
                     with {body}"
                );
                assert_eq!(
                    error_message(&body, case),
                    format!("Cluster {name} not found."),
                    "case {case:?}: expected the service's own sentence, got {body}"
                );
            }
        }
    }

    // The ORDERING: the TLS-less built-in combination is itself served, so a create that
    // pairs it with a parameter group that does not exist is refused for the parameter
    // group instead.
    let case = "no TLS, the built-in ACL and a parameter group that does not exist";
    let (status, body) = call(
        &router,
        "CreateCluster",
        &json!({
            "ClusterName": "tls-ordering",
            "NodeType": "db.t4g.small",
            "ACLName": "open-access",
            "TLSEnabled": false,
            "ParameterGroupName": "no-such-group",
        }),
    )
    .await;
    assert_eq!(
        error_code(&body),
        "ParameterGroupNotFoundFault",
        "case {case:?}: expected the parameter group refusal, got {status} with {body}"
    );
    assert_eq!(
        error_message(&body, case),
        "ParameterGroup not found: no-such-group",
        "case {case:?}: expected the service's own sentence, got {body}"
    );

    // And the UPDATE reads the same rule, with the flag off the STORED cluster: a non-TLS
    // cluster cannot be repointed at a customer ACL, while a cluster with encryption can.
    let case = "repointing a non-TLS cluster at a customer ACL";
    let (status, body) = call(
        &router,
        "UpdateCluster",
        &json!({ "ClusterName": "tls-row-3", "ACLName": "members-acl" }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "InvalidParameterValueException"),
        "case {case:?}: expected the modelled refusal, got {status} with {body}"
    );
    assert_eq!(
        error_message(&body, case),
        "Custom ACL [members-acl] is not supported for non TLS clusters. Supported ACLs \
         are [open-access].",
        "case {case:?}: expected the TLS/ACL sentence, got {body}"
    );
    let described = ok(
        &router,
        "DescribeClusters",
        &json!({ "ClusterName": "tls-row-3" }),
        case,
    )
    .await;
    assert_eq!(
        described["Clusters"][0]["ACLName"],
        json!("open-access"),
        "case {case:?}: a refused repoint must leave the cluster's ACL alone, got {described}"
    );

    let case = "repointing a cluster with encryption at a customer ACL";
    let updated = ok(
        &router,
        "UpdateCluster",
        &json!({ "ClusterName": "tls-row-5", "ACLName": "empty-acl" }),
        case,
    )
    .await;
    assert_eq!(
        updated["Cluster"]["ACLName"],
        json!("empty-acl"),
        "case {case:?}: a cluster with encryption takes any ACL that exists, got {updated}"
    );
}

// ---------------------------------------------------------------------------
// The cluster's DATA PLANE: that the endpoint the control plane publishes is an address
// this emulator SERVES, and what a client dialling exactly that address is served.
//
// A MemoryDB cluster runs in the subnets of its subnet group and is reachable only from
// INSIDE that VPC, so the client here is the one such an endpoint has: code this emulator
// itself runs, which opens its connection through the register of the data planes this
// emulator serves (`service_common::dialable_data_planes`) — exactly as the handler of a
// function attached to that VPC does. The EXACT published authority has to be open there,
// asserted before every dial, so an endpoint nothing answers at fails here.

/// A router with just this service mounted, plus the engine handle the register of served
/// data planes is read through.
fn served_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// A byte stream a RESP session runs on: the in-process connection to a cluster's data
/// plane, or the TLS stream over one.
type Session = Box<dyn Stream>;

/// What a session needs of its connection.
trait Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Stream for T {}

/// One RESP reply, as a client reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Resp {
    Status(String),
    Error(String),
    Integer(i64),
    Bulk(String),
    Nil,
    Array(Vec<Resp>),
}

impl Resp {
    /// The error code a refusal carries (its first word), or `None` for a success.
    fn error_code(&self) -> Option<&str> {
        match self {
            Self::Error(message) => message.split_whitespace().next(),
            _ => None,
        }
    }

    /// The text of a bulk reply, or the empty string for any other reply.
    fn text(&self) -> &str {
        match self {
            Self::Bulk(text) => text,
            _ => "",
        }
    }
}

/// Create a cluster, wait until the clock has made it `available`, and answer the endpoint
/// the control plane publishes for it: `(address, port)`.
///
/// The wait POLLS the status the client polls rather than sleeping a fixed time, so it is
/// over as soon as the transition the clock owed is due.
async fn available_cluster(
    router: &MultiServiceRouter,
    name: &str,
    extra: &[(&str, Value)],
    case: &str,
) -> (String, u16) {
    let mut request = json!({ "ClusterName": name, "NodeType": "db.t4g.small" });
    for (member, value) in extra {
        request[*member] = value.clone();
    }
    ok(router, "CreateCluster", &request, case).await;
    let described = poll_cluster_status(router, name, "available", case).await;
    let endpoint = &described["Clusters"][0]["ClusterEndpoint"];
    let address = endpoint["Address"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an address in {described}"))
        .to_string();
    let port = endpoint["Port"]
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected a port in {described}"));
    (address, port)
}

/// Open a RESP session on the address the control plane published, from inside the VPC the
/// cluster was placed in — which is the only vantage point a MemoryDB cluster endpoint is
/// reachable from, and the one the emulator's own in-VPC compute reaches it from.
///
/// `tls` runs the client side of the handshake the core terminates for a cluster with
/// in-transit encryption.
async fn open_in_vpc(
    engine: &engine::InMemoryEngine,
    case: &str,
    address: &str,
    port: u16,
    tls: bool,
) -> Session {
    let planes = service_common::dialable_data_planes::DialablePlanes::of(engine)
        .expect("the engine vends the register of served data planes");
    let authority = service_common::data_plane_addressing::host_port_authority(address, port);
    let served = planes.served_by(&authority);
    assert_eq!(
        served.as_deref(),
        Some("memorydb"),
        "case {case:?}: the published endpoint {authority} must be open as an address this \
         service serves a cluster at, got {served:?}"
    );
    let dialed = planes.dialable(address, port).unwrap_or_else(|| {
        panic!(
            "case {case:?}: the published endpoint {address}:{port} must be an address this \
             emulator serves a cluster at"
        )
    });
    let conn = dialed
        .plane
        .dial(None)
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: {authority} must answer, got {error}"));
    match tls {
        false => Box::new(conn),
        true => {
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
                .with_safe_default_protocol_versions()
                .expect("the provider supports the default protocol versions")
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptTheEmulatorsCertificate(
                    provider,
                )))
                .with_no_client_auth();
            let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
            let server_name = rustls::pki_types::ServerName::try_from("localhost")
                .expect("localhost is a server name");
            let stream = connector
                .connect(server_name, Box::new(conn) as Session)
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "case {case:?}: the cluster's socket must complete a TLS handshake, \
                         got {error}"
                    )
                });
            Box::new(stream)
        }
    }
}

/// The verifier a client of the emulator's own data plane uses: the certificate is the one
/// the core generated for its listeners, self-signed and naming loopback, and this client is
/// the emulator's own test connecting to a plane the same process serves — so there is no
/// authority to check it against.
#[derive(Debug)]
struct AcceptTheEmulatorsCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptTheEmulatorsCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Send one command as a RESP array of bulk strings — the form every client library sends —
/// and read the one reply it is answered with.
async fn command(case: &str, session: &mut Session, arguments: &[&str]) -> Resp {
    use tokio::io::AsyncWriteExt;
    let mut request = format!("*{}\r\n", arguments.len());
    for argument in arguments {
        request.push_str(&format!("${}\r\n{argument}\r\n", argument.len()));
    }
    session
        .write_all(request.as_bytes())
        .await
        .unwrap_or_else(|error| panic!("case {case}: {arguments:?} must be sent, got {error}"));
    session
        .flush()
        .await
        .unwrap_or_else(|error| panic!("case {case}: {arguments:?} must be flushed, got {error}"));
    let _ = &mut *session as &mut dyn Stream;
    read_reply(case, session, arguments).await
}

/// Read one reply off the session, as a client's parser does.
async fn read_reply(case: &str, session: &mut Session, sent: &[&str]) -> Resp {
    use tokio::io::AsyncReadExt;
    let marker = read_line(case, session, sent).await;
    let (kind, rest) = marker.split_at(1);
    match kind {
        "+" => Resp::Status(rest.to_string()),
        "-" => Resp::Error(rest.to_string()),
        ":" => Resp::Integer(rest.parse().unwrap_or_else(|_| {
            panic!("case {case}: {sent:?} answered an integer reply, got {marker:?}")
        })),
        "$" => match rest.parse::<i64>() {
            Ok(-1) => Resp::Nil,
            Ok(length) => {
                let mut value = vec![0u8; usize::try_from(length).unwrap_or_default() + 2];
                session.read_exact(&mut value).await.unwrap_or_else(|error| {
                    panic!("case {case}: {sent:?} must answer {length} bytes, got {error}")
                });
                value.truncate(usize::try_from(length).unwrap_or_default());
                Resp::Bulk(String::from_utf8_lossy(&value).to_string())
            }
            Err(_) => panic!("case {case}: {sent:?} answered a bulk reply, got {marker:?}"),
        },
        "*" => match rest.parse::<i64>() {
            Ok(-1) => Resp::Nil,
            Ok(count) => {
                let mut elements = Vec::new();
                for _ in 0..count.max(0) {
                    elements.push(Box::pin(read_reply(case, session, sent)).await);
                }
                Resp::Array(elements)
            }
            Err(_) => panic!("case {case}: {sent:?} answered an array reply, got {marker:?}"),
        },
        _ => panic!("case {case}: {sent:?} must be answered a RESP reply, got {marker:?}"),
    }
}

/// One `\r\n`-terminated line off the session.
async fn read_line(case: &str, session: &mut Session, sent: &[&str]) -> String {
    use tokio::io::AsyncReadExt;
    let mut line = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        let read = session
            .read(&mut byte)
            .await
            .unwrap_or_else(|error| panic!("case {case}: {sent:?} must be answered, got {error}"));
        assert_eq!(
            read, 1,
            "case {case}: {sent:?} must be answered, the session ended after {line:?}"
        );
        if byte[0] == b'\n' {
            break;
        }
        if byte[0] != b'\r' {
            line.push(byte[0]);
        }
    }
    String::from_utf8_lossy(&line).to_string()
}

/// Wait until the clock has settled the user `user` back to `active`, which is what an
/// `UpdateUser` leaves owed — polling the status a client polls rather than sleeping a
/// fixed time.
async fn wait_user_active(router: &MultiServiceRouter, user: &str, case: &str) {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let described = ok(router, "DescribeUsers", &json!({ "UserName": user }), case).await;
        if described["Users"][0]["Status"] == json!("active") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the user must settle back to active, got {described}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// One row of the served-cluster table: the cluster to stand up, and the engine identity
/// its own wire must report.
struct Served {
    case: &'static str,
    /// What the create adds beside the identity, the ACL and the engine.
    extra: &'static [(&'static str, &'static str)],
    /// The engine `Cluster$Engine` reports, which is what the wire must name.
    engine: &'static str,
    /// The version `Cluster$EngineVersion` reports, which is what the wire must report.
    version: &'static str,
    /// Whether the cluster is served TLS-from-the-first-byte (`TLSEnabled`).
    tls: bool,
}

const SERVED: &[Served] = &[
    Served {
        case: "a Valkey cluster with in-transit encryption",
        extra: &[],
        engine: "valkey",
        version: "7.3",
        tls: true,
    },
    Served {
        case: "a Redis OSS cluster with in-transit encryption",
        extra: &[],
        engine: "redis",
        version: "7.1",
        tls: true,
    },
    Served {
        case: "a Valkey cluster served in the clear",
        extra: &[],
        engine: "valkey",
        version: "7.2",
        tls: false,
    },
    Served {
        case: "a cluster on a port of its own, served in the clear",
        extra: &[("Port", "11211")],
        engine: "redis",
        version: "6.2",
        tls: false,
    },
];

/// RULE: the endpoint a cluster publishes is an address this emulator ANSWERS on: a client
/// that dials exactly what `DescribeClusters` announced — nothing resolving or re-spelling
/// it on the way — speaks RESP there, over that cluster's own keyspace, and the engine
/// identity the session is told is the one the control plane reports for the cluster.
///
/// The rows span what the rule generalises over: the engine and version the cluster runs,
/// whether the wire is encrypted (`TLSEnabled`), and the port the cluster's own `Port`
/// names.
#[tokio::test]
async fn a_published_cluster_endpoint_serves_resp_from_the_clusters_own_keyspace() {
    let (router, engine) = served_router();
    for (index, row) in SERVED.iter().enumerate() {
        let Served {
            case,
            extra,
            engine: want_engine,
            version: want_version,
            tls,
        } = row;
        let name = format!("served-{index}");
        let mut members: Vec<(&str, Value)> = vec![
            ("ACLName", json!("open-access")),
            ("Engine", json!(want_engine)),
            ("EngineVersion", json!(want_version)),
            ("TLSEnabled", json!(tls)),
        ];
        members.extend(
            extra
                .iter()
                .map(|(member, value)| (*member, json!(value.parse::<i64>().unwrap_or_default()))),
        );
        let (address, port) = available_cluster(&router, &name, &members, case).await;
        // The port the cluster's own `Port` names is the port a client is told the engine
        // listens on.
        let expected_port: u64 = extra
            .iter()
            .find(|(member, _)| *member == "Port")
            .and_then(|(_, value)| value.parse().ok())
            .unwrap_or(6379);
        assert_eq!(
            u64::from(port), expected_port,
            "case {case:?}: the published port must be the port the engine listens on"
        );

        let mut session = open_in_vpc(&engine, case, &address, port, *tls).await;
        assert_eq!(
            command(case, &mut session, &["PING"]).await,
            Resp::Status("PONG".to_string()),
            "case {case:?}: the cluster must answer a PING on the address it published"
        );
        // The keyspace is this cluster's own: what the session wrote is what it reads.
        assert_eq!(
            command(case, &mut session, &["SET", "greeting", "hello"]).await,
            Resp::Status("OK".to_string()),
            "case {case:?}: a SET on the published endpoint must be accepted"
        );
        assert_eq!(
            command(case, &mut session, &["GET", "greeting"]).await,
            Resp::Bulk("hello".to_string()),
            "case {case:?}: a GET must answer what the SET wrote"
        );
        assert_eq!(
            command(case, &mut session, &["GET", "never-written"]).await,
            Resp::Nil,
            "case {case:?}: a key the cluster does not hold answers the null reply"
        );

        // The engine identity the session is told is the one the control plane reports.
        let hello = command(case, &mut session, &["HELLO", "2"]).await;
        let Resp::Array(fields) = &hello else {
            panic!("case {case:?}: HELLO must answer a map, got {hello:?}");
        };
        let field = |wanted: &str| {
            fields
                .chunks(2)
                .find(|pair| pair.first().map(Resp::text) == Some(wanted))
                .and_then(|pair| pair.get(1).cloned())
        };
        assert_eq!(
            field("server").as_ref().map(Resp::text),
            Some("redis"),
            "case {case:?}: HELLO must name the server MemoryDB serves on every cluster, \
             whichever engine the control plane reports — the engine FAMILY is announced by \
             INFO's own family-version line ([`resp_engine_identity_and_acl`]), got {hello:?}"
        );
        assert_eq!(
            field("version").as_ref().map(Resp::text),
            Some(*want_version),
            "case {case:?}: HELLO must name the engine version the control plane reports, \
             got {hello:?}"
        );
        let info = command(case, &mut session, &["INFO", "server"]).await;
        let info = info.text().to_string();
        assert!(
            info.contains(&format!("server_name:{want_engine}")),
            "case {case:?}: INFO must name the engine, got {info:?}"
        );
        assert!(
            info.contains(&format!("redis_version:{want_version}")),
            "case {case:?}: INFO must report the engine version, got {info:?}"
        );

        // A command the engine does not carry is answered as unknown rather than guessed
        // at or silently accepted.
        let unknown = command(case, &mut session, &["NOSUCHCOMMAND", "a"]).await;
        assert_eq!(
            unknown.error_code(),
            Some("ERR"),
            "case {case:?}: a command this engine does not serve must be refused, got \
             {unknown:?}"
        );
        assert!(
            matches!(&unknown, Resp::Error(message) if message.contains("unknown command")),
            "case {case:?}: expected the engine's own unknown-command refusal, got {unknown:?}"
        );
    }

    // Each cluster's keyspace is its OWN: the key one of them holds is not the key another
    // answers.
    let case = "one cluster's keyspace is not another's";
    let (address, port) = {
        let described = ok(
            &router,
            "DescribeClusters",
            &json!({ "ClusterName": "served-2" }),
            case,
        )
        .await;
        let endpoint = described["Clusters"][0]["ClusterEndpoint"].clone();
        (
            endpoint["Address"].as_str().unwrap_or_default().to_string(),
            u16::try_from(endpoint["Port"].as_u64().unwrap_or_default()).unwrap_or_default(),
        )
    };
    let mut session = open_in_vpc(&engine, case, &address, port, false).await;
    assert_eq!(
        command(case, &mut session, &["GET", "greeting"]).await,
        Resp::Bulk("hello".to_string()),
        "case {case:?}: this cluster holds what its own session wrote"
    );
    assert_eq!(
        command(case, &mut session, &["EXISTS", "written-nowhere"]).await,
        Resp::Integer(0),
        "case {case:?}: a key no session wrote here is not held"
    );
}

/// RULE: the ACL the control plane attached to a cluster is what its data plane enforces: a
/// session on a cluster whose ACL holds no usable `default` user is served nothing until it
/// authenticates as a user that ACL holds, a wrong credential authenticates nobody, and the
/// access string of the user it authenticated as decides which commands it may run — read
/// off the store on every command, so an `UpdateUser` that narrows it is in force on the
/// sessions opened after it.
#[tokio::test]
async fn a_clusters_acl_decides_what_its_data_plane_serves() {
    let (router, engine) = served_router();
    let case = "acl enforcement";
    acl_with_user(&router, "enforced-acl", "enforced-user", case).await;
    let (address, port) = available_cluster(
        &router,
        "enforced",
        &[
            ("ACLName", json!("enforced-acl")),
            ("Engine", json!("valkey")),
            ("TLSEnabled", json!(true)),
        ],
        case,
    )
    .await;

    let mut session = open_in_vpc(&engine, case, &address, port, true).await;
    // The cluster's ACL holds no user a session may act as without a credential, so
    // nothing is served until it authenticates.
    for attempt in [vec!["PING"], vec!["SET", "k", "v"], vec!["GET", "k"]] {
        let answered = command(case, &mut session, &attempt).await;
        assert_eq!(
            answered.error_code(),
            Some("NOAUTH"),
            "case {case:?}: {attempt:?} before an AUTH must be refused, got {answered:?}"
        );
    }
    // A wrong password, and a user the ACL does not hold, authenticate nobody.
    for (who, secret) in [
        ("enforced-user", "Zz9!Zz9!Zz9!Zz9!"),
        ("not-a-member", PASSWORD),
    ] {
        let answered = command(case, &mut session, &["AUTH", who, secret]).await;
        assert_eq!(
            answered.error_code(),
            Some("WRONGPASS"),
            "case {case:?}: AUTH {who} with the wrong credential must be refused, got \
             {answered:?}"
        );
    }
    assert_eq!(
        command(case, &mut session, &["AUTH", "enforced-user", PASSWORD]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: the ACL's own user with its own password must be authenticated"
    );
    assert_eq!(
        command(case, &mut session, &["SET", "acl:key", "first"]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: a user with full access may write"
    );
    assert_eq!(
        command(case, &mut session, &["GET", "acl:key"]).await,
        Resp::Bulk("first".to_string()),
        "case {case:?}: and read what it wrote"
    );

    // The access string NARROWED: the same user may no longer run the command it took
    // away, and may still run the others.
    ok(
        &router,
        "UpdateUser",
        &json!({ "UserName": "enforced-user", "AccessString": "on ~* &* +@all -set" }),
        case,
    )
    .await;
    let mut session = open_in_vpc(&engine, case, &address, port, true).await;
    assert_eq!(
        command(case, &mut session, &["AUTH", "enforced-user", PASSWORD]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: narrowing an access string must not stop the user authenticating"
    );
    let refused = command(case, &mut session, &["SET", "acl:key", "second"]).await;
    assert_eq!(
        refused,
        Resp::Error(
            "NOPERM User enforced-user has no permissions to run the 'set' command".to_string()
        ),
        "case {case:?}: the command the access string took away must be refused, got \
         {refused:?}"
    );
    assert_eq!(
        command(case, &mut session, &["GET", "acl:key"]).await,
        Resp::Bulk("first".to_string()),
        "case {case:?}: the commands it still holds must keep working, and the refused \
         write must have changed nothing"
    );

    // And RESTORED: the same session's successor may write again.
    wait_user_active(&router, "enforced-user", case).await;
    ok(
        &router,
        "UpdateUser",
        &json!({ "UserName": "enforced-user", "AccessString": FULL_ACCESS }),
        case,
    )
    .await;
    let mut session = open_in_vpc(&engine, case, &address, port, true).await;
    assert_eq!(
        command(case, &mut session, &["AUTH", "enforced-user", PASSWORD]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: the user must still authenticate once its access string is restored"
    );
    assert_eq!(
        command(case, &mut session, &["SET", "acl:key", "second"]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: restoring the access string must let the write through again"
    );
}

/// RULE: a cluster's data plane lives exactly as long as the cluster. A cluster the account
/// no longer holds serves nothing at the address it published, so that address is not one
/// this emulator reports as served any more.
#[tokio::test]
async fn a_deleted_cluster_serves_nothing_at_the_address_it_published() {
    let (router, engine) = served_router();
    let case = "a deleted cluster";
    let (address, port) = available_cluster(
        &router,
        "ephemeral",
        &[("ACLName", json!("open-access")), ("TLSEnabled", json!(false))],
        case,
    )
    .await;
    let mut session = open_in_vpc(&engine, case, &address, port, false).await;
    assert_eq!(
        command(case, &mut session, &["PING"]).await,
        Resp::Status("PONG".to_string()),
        "case {case:?}: the cluster must answer while it exists"
    );

    ok(
        &router,
        "DeleteCluster",
        &json!({ "ClusterName": "ephemeral" }),
        case,
    )
    .await;
    let planes = service_common::dialable_data_planes::DialablePlanes::of(engine.as_ref())
        .expect("the engine vends the register of served data planes");
    let authority = service_common::data_plane_addressing::host_port_authority(&address, port);
    assert_eq!(
        planes.served_by(&authority),
        None,
        "case {case:?}: the address a deleted cluster published must be served by nothing"
    );
    assert!(
        planes.dialable(&address, port).is_none(),
        "case {case:?}: no connection may be opened to a deleted cluster's address"
    );

    // The socket itself is released with the cluster, so the sockets this emulator holds
    // open stay bounded by the clusters the account has: a cluster deleted while its
    // create was still standing the socket up — the delete imposes no status precondition,
    // so it removes one that is still `creating` — leaves no plane behind either.
    let planes_held = |case: &str| {
        let held = engine
            .state::<service_com_amazonaws_memorydb_amazonmemorydb::state::ComAmazonawsMemorydbAmazonmemorydbState>();
        let open = held.lock().data_planes.len();
        assert_eq!(
            open, 0,
            "case {case:?}: a cluster that is gone must hold no socket, got {open} open"
        );
    };
    planes_held(case);

    let case = "a cluster deleted while it was still creating";
    ok(
        &router,
        "CreateCluster",
        &json!({
            "ClusterName": "short-lived",
            "NodeType": "db.t4g.small",
            "ACLName": "open-access",
        }),
        case,
    )
    .await;
    ok(
        &router,
        "DeleteCluster",
        &json!({ "ClusterName": "short-lived" }),
        case,
    )
    .await;
    planes_held(case);
}
