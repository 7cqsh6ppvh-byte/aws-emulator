// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the DRY RUN of a core network policy version:
//! `StartCoreNetworkPolicyDryRun` and `ListCoreNetworkDryRunRoutes`, driven over HTTP through
//! the real router (the harness lives in `crate::global_network_lifecycle`).
//!
//! The rule under test: a dry run of a policy version calculates the routes that version
//! would produce WITHOUT applying it, so starting one writes nothing of the core network — no
//! document is put in force and the live routes are unchanged — and only records that the dry
//! run was asked for: the version reports it `PENDING` until the span the clock owes elapses
//! and `AVAILABLE` after, `STALE` once another version is put in force under it, and a call
//! that arrives while one is `PENDING` reports it rather than starting another. A listing of
//! its routes then reports, for one segment or network function group at one edge location,
//! every prefix the two tables hold between them — the one the version produces and the one
//! the core network holds now — each route derived the same way `GetNetworkRoutes` derives the
//! table in force, and each carrying how it changes: ADDED where only the version produces it,
//! REMOVED where only the core network holds it, UPDATED where the two differ in type or in
//! any destination, and NO_CHANGES where they agree. A route whose block overlaps another of
//! the produced table is reported overlapping and PENDING_DEPLOYMENT, since which of them
//! forwards the traffic is settled only by deploying the version. Every filter the request
//! carries narrows the answer. A version with no AVAILABLE dry run, a group or an edge the
//! VERSION does not declare, and a request naming neither or both of the two group members are
//! refused with `ValidationException` naming the member; an unknown core network or version is
//! not found.
//!
//! The rows below span that class: prefixes differing in every change state, in route type
//! (static and propagated), in whether anything reaches them, in whether they overlap another
//! route, and in address family; filters differing in which attribute they select on; and
//! refusals differing in which reference, state or member is at fault.
//!
//! The fixture is the one the parent suite builds (`super::subject`), so the live table these
//! rows are compared against is the same stored policy, attachments and peerings every other
//! row of it is read off.

use serde_json::{json, Value};

use super::{
    poll_until, policy_document, subject, Subject, BLACKHOLE, CENTRAL, INSPECTION, PROD,
    PROPAGATED, SHARED, STATIC, WEST, WEST_INSIDE_CIDR_BLOCKS,
};
use crate::core_network_policy_versions::get_policy;
use crate::global_network_lifecycle::{error_code, Emulator};

/// The values `DryRunState` enumerates (`smithy_query shape=DryRunState`).
const PENDING: &str = "PENDING";
/// See [`PENDING`].
const AVAILABLE: &str = "AVAILABLE";
/// See [`PENDING`].
const STALE: &str = "STALE";

/// The values `DryRunChangeState` enumerates (`smithy_query shape=DryRunChangeState`).
const ADDED: &str = "ADDED";
/// See [`ADDED`].
const REMOVED: &str = "REMOVED";
/// See [`ADDED`].
const UPDATED: &str = "UPDATED";
/// See [`ADDED`].
const NO_CHANGES: &str = "NO_CHANGES";

/// The third value `RouteState` carries, which only this listing reports: "the route might not
/// be installed, because routing policies or service insertion act on an overlapping CIDR
/// block" (`smithy_query query="doc" shape="NetworkRoute" member="State"`).
const PENDING_DEPLOYMENT: &str = "PENDING_DEPLOYMENT";
/// See [`PENDING_DEPLOYMENT`].
const ACTIVE: &str = "ACTIVE";

/// The prefixes the dry-run document below changes against the live one: the two it adds, the
/// one it re-points, the one it gives a destination, and the two it drops.
const ADDED_PREFIX: &str = "10.4.0.0/16";
/// See [`ADDED_PREFIX`]: the block that overlaps [`OVERLAPPED_PREFIX`], which is what leaves
/// both of them PENDING_DEPLOYMENT.
const OVERLAPPING_PREFIX: &str = "192.168.0.0/25";
/// See [`ADDED_PREFIX`].
const OVERLAPPED_PREFIX: &str = "192.168.0.0/24";
/// See [`ADDED_PREFIX`].
const UPDATED_PREFIX: &str = "10.1.0.0/16";
/// See [`ADDED_PREFIX`].
const REMOVED_PREFIXES: [&str; 2] = ["10.0.0.0/8", "10.2.0.0/16"];
/// See [`ADDED_PREFIX`]: the prefix both documents declare the same way.
const UNCHANGED_PREFIX: &str = "10.0.0.0/16";

/// The `segment-actions` of the version whose dry run is read: the live actions with
/// [`UPDATED_PREFIX`] re-pointed at the Connect attachment, [`OVERLAPPED_PREFIX`] given a
/// destination, [`ADDED_PREFIX`] and [`OVERLAPPING_PREFIX`] added, and both
/// [`REMOVED_PREFIXES`] dropped.
fn dry_run_routes(subject: &Subject) -> Value {
    json!([
        {
            "action": "create-route",
            "segment": SHARED,
            "destination-cidr-blocks": [UNCHANGED_PREFIX],
            "destinations": [subject.west_vpc.id],
        },
        {
            "action": "create-route",
            "segment": SHARED,
            "destination-cidr-blocks": [UNCHANGED_PREFIX],
            "destinations": [subject.west_connect.id],
        },
        {
            "action": "create-route",
            "segment": SHARED,
            "destination-cidr-blocks": [UPDATED_PREFIX],
            "destinations": [subject.west_connect.id],
        },
        {
            "action": "create-route",
            "segment": SHARED,
            "destination-cidr-blocks": ["10.3.0.0/16"],
            "destinations": [subject.route_table_attachment.id],
        },
        {
            "action": "create-route",
            "segment": SHARED,
            "destination-cidr-blocks": [WEST_INSIDE_CIDR_BLOCKS[0]],
            "destinations": [subject.west_vpc.id],
        },
        {
            "action": "create-route",
            "segment": SHARED,
            "destination-cidr-blocks": [ADDED_PREFIX, OVERLAPPING_PREFIX, OVERLAPPED_PREFIX],
            "destinations": [subject.west_vpc.id],
        },
        {
            "action": "create-route",
            "segment": PROD,
            "destination-cidr-blocks": ["172.16.0.0/16"],
            "destinations": [subject.prod_vpc.id],
        },
    ])
}

/// `PutCoreNetworkPolicy` of `document` on `core_network` WITHOUT executing its change set,
/// answering the version id it minted: a dry run is read for a version that has not been
/// applied, which is the whole point of it.
async fn put_policy(emulator: &Emulator, core_network: &str, document: String) -> i64 {
    let (status, put) = emulator
        .post(
            &format!("/core-networks/{core_network}/core-network-policy"),
            json!({ "PolicyDocument": document }),
        )
        .await;
    assert_eq!(
        status, 200,
        "PutCoreNetworkPolicy expected 200, got {status} with {put}"
    );
    put["CoreNetworkPolicy"]["PolicyVersionId"]
        .as_i64()
        .unwrap_or_else(|| panic!("no CoreNetworkPolicy.PolicyVersionId in {put}"))
}

/// `StartCoreNetworkPolicyDryRun` of `version` of `core_network`, with the request body
/// `body`.
async fn start_dry_run(
    emulator: &Emulator,
    core_network: &str,
    version: i64,
    body: Value,
) -> (u16, Value) {
    emulator
        .post(
            &format!(
                "/core-networks/{core_network}/core-network-policy-versions/{version}/dry-run"
            ),
            body,
        )
        .await
}

/// `StartCoreNetworkPolicyDryRun`, asserting it was accepted, and answering the body.
async fn start_ok(emulator: &Emulator, case: &str, core_network: &str, version: i64) -> Value {
    let (status, body) = start_dry_run(emulator, core_network, version, json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: StartCoreNetworkPolicyDryRun expected 200, got {status} with {body}"
    );
    body
}

/// The `DryRunState` `GetCoreNetworkPolicy` reports for `version` right now, which is where
/// the state of a dry run is read: "to check the state of a dry run, call
/// `GetCoreNetworkPolicy` and check the `DryRunState` of the policy version" (`smithy_query
/// query="doc" shape="StartCoreNetworkPolicyDryRun"`).
async fn dry_run_state(emulator: &Emulator, core_network: &str, version: i64) -> Option<String> {
    let (status, read) =
        get_policy(emulator, core_network, &format!("?policyVersionId={version}")).await;
    (status == 200)
        .then(|| {
            read["CoreNetworkPolicy"]["DryRunState"]
                .as_str()
                .map(str::to_string)
        })
        .flatten()
}

/// Look until the dry run of `version` reaches `state`.
async fn poll_dry_run(emulator: &Emulator, case: &str, core_network: &str, version: i64, state: &str) {
    poll_until(case, || async {
        dry_run_state(emulator, core_network, version).await.as_deref() == Some(state)
    })
    .await;
}

/// `ListCoreNetworkDryRunRoutes` of `version` of `core_network`, carrying `members` beside the
/// two the request always names.
async fn list_dry_run_routes(
    emulator: &Emulator,
    core_network: &str,
    version: i64,
    members: &Value,
) -> (u16, Value) {
    let mut body = json!({
        "EdgeLocation": WEST,
        "PolicyVersionId": version,
    });
    if let Some(named) = members.as_object() {
        for (name, value) in named {
            body[name] = value.clone();
        }
    }
    emulator
        .post(
            &format!("/core-networks/{core_network}/core-network-dry-run-routes"),
            body,
        )
        .await
}

/// A successful listing of the dry-run routes, asserting the call answered 200.
async fn listed(
    emulator: &Emulator,
    case: &str,
    core_network: &str,
    version: i64,
    members: &Value,
) -> Vec<Value> {
    let (status, body) = list_dry_run_routes(emulator, core_network, version, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListCoreNetworkDryRunRoutes expected 200, got {status} with {body}"
    );
    body["NetworkRoutes"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a NetworkRoutes array in {body}"))
        .clone()
}

/// The route of the prefix `prefix` in `routes`, or `None` where the answer carries none.
fn route_of(routes: &[Value], prefix: &str) -> Option<Value> {
    routes
        .iter()
        .find(|route| route["DestinationCidrBlock"] == json!(prefix))
        .cloned()
}

/// One row of the comparison table: a prefix, and what the dry-run listing must report for it.
struct Compared {
    prefix: &'static str,
    change: &'static str,
    state: &'static str,
    route_type: &'static str,
    overlapping: bool,
    /// How many destinations the route is reached through.
    destinations: usize,
}

/// The fixture: the subject the parent suite builds, the version whose dry run is read, and
/// its routes once that dry run is AVAILABLE.
async fn prepared(emulator: &Emulator) -> (Subject, i64) {
    let subject = subject(emulator).await;
    let version = put_policy(
        emulator,
        &subject.core_network,
        policy_document(&dry_run_routes(&subject)),
    )
    .await;
    let started = start_ok(emulator, "the dry run", &subject.core_network, version).await;
    assert_eq!(
        started["DryRunState"],
        json!(PENDING),
        "a dry run starts PENDING, got {started}"
    );
    assert_eq!(
        started["CoreNetworkId"],
        json!(subject.core_network),
        "the answer names the core network the dry run is of, got {started}"
    );
    assert_eq!(
        started["PolicyVersionId"],
        json!(version),
        "the answer names the version the dry run is of, got {started}"
    );
    poll_dry_run(
        emulator,
        "the dry run settles",
        &subject.core_network,
        version,
        AVAILABLE,
    )
    .await;
    (subject, version)
}

/// Every prefix the two tables hold between them is reported with how the version changes it,
/// derived from the version's own stored document and the core network's.
#[tokio::test]
async fn every_dry_run_route_reports_how_the_policy_version_changes_it() {
    let emulator = Emulator::new();
    let (subject, version) = prepared(&emulator).await;

    let rows = [
        Compared {
            prefix: UNCHANGED_PREFIX,
            change: NO_CHANGES,
            state: ACTIVE,
            route_type: STATIC,
            overlapping: false,
            destinations: 2,
        },
        Compared {
            prefix: REMOVED_PREFIXES[0],
            change: REMOVED,
            state: ACTIVE,
            route_type: STATIC,
            overlapping: false,
            destinations: 1,
        },
        Compared {
            prefix: UPDATED_PREFIX,
            change: UPDATED,
            state: ACTIVE,
            route_type: STATIC,
            overlapping: false,
            destinations: 1,
        },
        Compared {
            prefix: REMOVED_PREFIXES[1],
            change: REMOVED,
            state: BLACKHOLE,
            route_type: STATIC,
            overlapping: false,
            destinations: 0,
        },
        Compared {
            prefix: "10.3.0.0/16",
            change: NO_CHANGES,
            state: ACTIVE,
            route_type: STATIC,
            overlapping: false,
            destinations: 1,
        },
        Compared {
            prefix: ADDED_PREFIX,
            change: ADDED,
            state: ACTIVE,
            route_type: STATIC,
            overlapping: false,
            destinations: 1,
        },
        Compared {
            prefix: WEST_INSIDE_CIDR_BLOCKS[0],
            change: NO_CHANGES,
            state: ACTIVE,
            route_type: STATIC,
            overlapping: false,
            destinations: 1,
        },
        // The two blocks of the produced table that overlap each other: which of them forwards
        // the traffic is settled only by deploying the version, so both are PENDING_DEPLOYMENT.
        Compared {
            prefix: OVERLAPPED_PREFIX,
            change: UPDATED,
            state: PENDING_DEPLOYMENT,
            route_type: STATIC,
            overlapping: true,
            destinations: 1,
        },
        Compared {
            prefix: OVERLAPPING_PREFIX,
            change: ADDED,
            state: PENDING_DEPLOYMENT,
            route_type: STATIC,
            overlapping: true,
            destinations: 1,
        },
        // A prefix a BGP peering carries is independent of the document, so neither table
        // changes it — and it is the IPv6 row of this table.
        Compared {
            prefix: WEST_INSIDE_CIDR_BLOCKS[1],
            change: NO_CHANGES,
            state: ACTIVE,
            route_type: PROPAGATED,
            overlapping: false,
            destinations: 1,
        },
    ];

    let routes = listed(
        &emulator,
        "the comparison",
        &subject.core_network,
        version,
        &json!({ "SegmentName": SHARED }),
    )
    .await;
    let reported: Vec<Value> = routes
        .iter()
        .map(|route| route["DestinationCidrBlock"].clone())
        .collect();
    let expected: Vec<Value> = {
        let mut prefixes: Vec<Value> = rows.iter().map(|row| json!(row.prefix)).collect();
        prefixes.sort_by_key(|prefix| prefix.as_str().unwrap_or_default().to_string());
        prefixes
    };
    assert_eq!(
        reported, expected,
        "expected every prefix the two tables hold, in prefix order, got {reported:?}"
    );

    for row in rows {
        let route = route_of(&routes, row.prefix)
            .unwrap_or_else(|| panic!("case {:?}: expected the prefix reported", row.prefix));
        assert_eq!(
            route["DryRunChangeState"],
            json!(row.change),
            "case {:?}: expected the change state {}, got {route}",
            row.prefix,
            row.change
        );
        assert_eq!(
            route["State"],
            json!(row.state),
            "case {:?}: expected the route state {}, got {route}",
            row.prefix,
            row.state
        );
        assert_eq!(
            route["Type"],
            json!(row.route_type),
            "case {:?}: expected the route type {}, got {route}",
            row.prefix,
            row.route_type
        );
        assert_eq!(
            route["IsOverlappingRoute"],
            json!(row.overlapping),
            "case {:?}: expected IsOverlappingRoute {}, got {route}",
            row.prefix,
            row.overlapping
        );
        assert_eq!(
            route["Destinations"].as_array().map(Vec::len),
            Some(row.destinations),
            "case {:?}: expected {} destination(s), got {route}",
            row.prefix,
            row.destinations
        );
    }

    // The destinations of a changed route are the ones the VERSION names, derived from the
    // attachment the document points at and the resource that attachment attaches.
    let updated = route_of(&routes, UPDATED_PREFIX)
        .unwrap_or_else(|| panic!("expected {UPDATED_PREFIX} reported"));
    assert_eq!(
        updated["Destinations"][0]["CoreNetworkAttachmentId"],
        json!(subject.west_connect.id),
        "the re-pointed route reaches the attachment the version names, got {updated}"
    );
    assert_eq!(
        updated["Destinations"][0]["SegmentName"],
        json!(SHARED),
        "the destination names the segment the policy put the attachment in, got {updated}"
    );

    // Reading the dry run changed nothing: the routes IN FORCE are still the live ones, so the
    // prefixes the version drops are still installed and the ones it adds are not.
    let in_force = super::read(
        &emulator,
        "the table in force",
        &subject.global_network,
        &super::segment_edge(&subject.core_network, SHARED, WEST),
        &json!({}),
    )
    .await;
    let installed = super::prefixes_of("the table in force", &in_force);
    assert!(
        installed.iter().any(|prefix| prefix == REMOVED_PREFIXES[0]),
        "the version is not applied, so {} is still installed, got {installed:?}",
        REMOVED_PREFIXES[0]
    );
    assert!(
        !installed.iter().any(|prefix| prefix == ADDED_PREFIX),
        "the version is not applied, so {ADDED_PREFIX} is not installed, got {installed:?}"
    );
}

/// Every filter the listing carries narrows the answer to the routes whose attribute it names.
#[tokio::test]
async fn every_filter_narrows_the_dry_run_listing() {
    let emulator = Emulator::new();
    let (subject, version) = prepared(&emulator).await;

    let rows: [(&str, Value, Vec<&str>); 7] = [
        (
            "one change state",
            json!({ "SegmentName": SHARED, "DryRunChangeStates": [ADDED] }),
            vec![ADDED_PREFIX, OVERLAPPING_PREFIX],
        ),
        (
            "two change states",
            json!({ "SegmentName": SHARED, "DryRunChangeStates": [ADDED, REMOVED] }),
            vec![
                REMOVED_PREFIXES[0],
                REMOVED_PREFIXES[1],
                ADDED_PREFIX,
                OVERLAPPING_PREFIX,
            ],
        ),
        (
            "only the overlapping routes",
            json!({ "SegmentName": SHARED, "IsOverlappingRoute": true }),
            vec![OVERLAPPED_PREFIX, OVERLAPPING_PREFIX],
        ),
        (
            "one route state",
            json!({ "SegmentName": SHARED, "States": [BLACKHOLE] }),
            vec![REMOVED_PREFIXES[1]],
        ),
        (
            "one route type",
            json!({ "SegmentName": SHARED, "Types": [PROPAGATED] }),
            vec![WEST_INSIDE_CIDR_BLOCKS[1]],
        ),
        (
            "an exact CIDR match",
            json!({ "SegmentName": SHARED, "ExactCidrMatches": [UPDATED_PREFIX] }),
            vec![UPDATED_PREFIX],
        ),
        (
            "a destination filter on the attachment a route reaches",
            json!({
                "SegmentName": SHARED,
                "DestinationFilters": { "RESOURCE_TYPE": ["transit-gateway-route-table"] },
            }),
            vec!["10.3.0.0/16"],
        ),
    ];

    for (case, members, expected) in rows {
        let routes = listed(&emulator, case, &subject.core_network, version, &members).await;
        let mut reported: Vec<String> = routes
            .iter()
            .map(|route| {
                route["DestinationCidrBlock"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        reported.sort();
        let mut wanted: Vec<String> = expected.iter().map(|held| (*held).to_string()).collect();
        wanted.sort();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected {wanted:?}, got {reported:?}"
        );
    }

    // A network function group's table is the other group a listing can address, and it holds
    // the prefixes its own peering carries rather than the segment's static routes.
    let routes = listed(
        &emulator,
        "a network function group",
        &subject.core_network,
        version,
        &json!({ "NetworkFunctionGroupName": INSPECTION }),
    )
    .await;
    let reported: Vec<&str> = routes
        .iter()
        .map(|route| route["Type"].as_str().unwrap_or_default())
        .collect();
    assert!(
        !routes.is_empty() && reported.iter().all(|held| *held == PROPAGATED),
        "a group's table holds the propagated prefixes of its peering alone, got {routes:?}"
    );
}

/// A dry run already `PENDING` is reported rather than restarted, the same token asking for
/// another version is a conflict, and putting a document in force leaves every dry run `STALE`.
#[tokio::test]
async fn a_dry_run_is_started_once_and_goes_stale_when_a_version_is_applied() {
    let emulator = Emulator::new();
    let subject = subject(&emulator).await;
    let version = put_policy(
        &emulator,
        &subject.core_network,
        policy_document(&dry_run_routes(&subject)),
    )
    .await;

    // A call that arrives while a dry run is PENDING reports it and starts nothing over.
    let first = start_ok(&emulator, "the first start", &subject.core_network, version).await;
    assert_eq!(
        first["DryRunState"],
        json!(PENDING),
        "a dry run starts PENDING, got {first}"
    );
    let again = start_ok(&emulator, "the second start", &subject.core_network, version).await;
    assert_eq!(
        again["DryRunState"],
        json!(PENDING),
        "a call while one is PENDING reports it, got {again}"
    );

    poll_dry_run(
        &emulator,
        "the dry run settles",
        &subject.core_network,
        version,
        AVAILABLE,
    )
    .await;

    // A retry under the same client token answers the dry run it started; the same token
    // naming another version is the conflict every tokened operation of this service answers.
    let (status, tokened) = start_dry_run(
        &emulator,
        &subject.core_network,
        version,
        json!({ "ClientToken": "dry-run-token" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the tokened start expected 200, got {status} with {tokened}"
    );
    let other = put_policy(
        &emulator,
        &subject.core_network,
        policy_document(&json!([])),
    )
    .await;
    let (status, refused) = start_dry_run(
        &emulator,
        &subject.core_network,
        other,
        json!({ "ClientToken": "dry-run-token" }),
    )
    .await;
    assert_eq!(
        status, 409,
        "the same token naming another version expected 409, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ConflictException",
        "expected ConflictException, got {refused}"
    );

    // Putting a document in force moves the core network under every dry run of it.
    super::put_policy_in_force(
        &emulator,
        &subject.core_network,
        policy_document(&json!([])),
    )
    .await;
    poll_dry_run(
        &emulator,
        "the dry run goes stale",
        &subject.core_network,
        version,
        STALE,
    )
    .await;
    let (status, refused) = list_dry_run_routes(
        &emulator,
        &subject.core_network,
        version,
        &json!({ "SegmentName": SHARED }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a stale dry run has no routes to report, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "expected ValidationException, got {refused}"
    );

    // A fresh dry run of the same version is started and reaches AVAILABLE again.
    let restarted = start_ok(&emulator, "the restart", &subject.core_network, version).await;
    assert_eq!(
        restarted["DryRunState"],
        json!(PENDING),
        "a stale dry run is restarted, got {restarted}"
    );
}

/// Every refusal of this slice: the reference, the state and the member each operation turns
/// down, and what it answers.
#[tokio::test]
async fn every_dry_run_refusal_names_what_is_at_fault() {
    let emulator = Emulator::new();
    let subject = subject(&emulator).await;
    let version = put_policy(
        &emulator,
        &subject.core_network,
        policy_document(&dry_run_routes(&subject)),
    )
    .await;
    let absent_core_network = "core-network-0123456789abcdef0";
    let absent_version = version + 100;

    // A version whose dry run has not been started has no routes to report.
    let (status, refused) = list_dry_run_routes(
        &emulator,
        &subject.core_network,
        version,
        &json!({ "SegmentName": SHARED }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a version with no dry run has no routes, got {status} with {refused}"
    );
    assert!(
        refused["Fields"].as_array().is_some_and(|fields| fields
            .iter()
            .any(|field| field["Name"] == json!("policyVersionId"))),
        "the refusal names the member that addressed the version, got {refused}"
    );

    // An unknown core network and an unknown version are not found, by either operation.
    for (case, (status, body)) in [
        (
            "start on an unknown core network",
            start_dry_run(&emulator, absent_core_network, version, json!({})).await,
        ),
        (
            "start on an unknown version",
            start_dry_run(&emulator, &subject.core_network, absent_version, json!({})).await,
        ),
        (
            "list on an unknown core network",
            list_dry_run_routes(
                &emulator,
                absent_core_network,
                version,
                &json!({ "SegmentName": SHARED }),
            )
            .await,
        ),
        (
            "list on an unknown version",
            list_dry_run_routes(
                &emulator,
                &subject.core_network,
                absent_version,
                &json!({ "SegmentName": SHARED }),
            )
            .await,
        ),
    ] {
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body}"
        );
    }

    start_ok(&emulator, "the dry run", &subject.core_network, version).await;
    poll_dry_run(
        &emulator,
        "the dry run settles",
        &subject.core_network,
        version,
        AVAILABLE,
    )
    .await;

    // Every member a listing can name wrongly, each refusal naming the member at fault.
    let rows: [(&str, Value, &str); 5] = [
        (
            "neither group member",
            json!({}),
            "segmentName",
        ),
        (
            "both group members",
            json!({ "SegmentName": SHARED, "NetworkFunctionGroupName": INSPECTION }),
            "segmentName",
        ),
        (
            "a segment the version does not declare",
            json!({ "SegmentName": "undeclared" }),
            "segmentName",
        ),
        (
            "a network function group the version does not declare",
            json!({ "NetworkFunctionGroupName": "undeclared" }),
            "networkFunctionGroupName",
        ),
        (
            "a page token this listing did not mint",
            json!({ "SegmentName": SHARED, "NextToken": "not-a-token" }),
            "NextToken",
        ),
    ];
    for (case, members, member) in rows {
        let (status, body) =
            list_dry_run_routes(&emulator, &subject.core_network, version, &members).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert!(
            body["Fields"]
                .as_array()
                .is_some_and(|fields| fields
                    .iter()
                    .any(|field| field["Name"] == json!(member))),
            "case {case:?}: expected the refusal to name {member}, got {body}"
        );
    }

    // An edge location the version configures no edge in addresses no route table.
    let (status, body) = emulator
        .post(
            &format!(
                "/core-networks/{}/core-network-dry-run-routes",
                subject.core_network
            ),
            json!({
                "EdgeLocation": "me-central-1",
                "PolicyVersionId": version,
                "SegmentName": SHARED,
            }),
        )
        .await;
    assert_eq!(
        status, 400,
        "an edge the version does not configure is refused, got {status} with {body}"
    );
    assert!(
        body["Fields"].as_array().is_some_and(|fields| fields
            .iter()
            .any(|field| field["Name"] == json!("edgeLocation"))),
        "the refusal names the member that carried the edge location, got {body}"
    );

    // A segment the version declares but that is not present at the edge holds no route, which
    // is an empty table rather than a refusal.
    let routes = listed(
        &emulator,
        "a segment not present at the edge",
        &subject.core_network,
        version,
        &json!({ "SegmentName": PROD }),
    )
    .await;
    assert_eq!(
        routes.len(),
        1,
        "the western edge holds the PROD routes; the central one holds none: {routes:?}"
    );
    let (status, body) = emulator
        .post(
            &format!(
                "/core-networks/{}/core-network-dry-run-routes",
                subject.core_network
            ),
            json!({
                "EdgeLocation": CENTRAL,
                "PolicyVersionId": version,
                "SegmentName": PROD,
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "a declared segment absent from an edge is an empty table, got {status} with {body}"
    );
    assert_eq!(
        body["NetworkRoutes"],
        json!([]),
        "expected no route at an edge the segment is not present at, got {body}"
    );
}
