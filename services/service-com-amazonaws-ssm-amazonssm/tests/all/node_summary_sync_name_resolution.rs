// SPDX-License-Identifier: CC0-1.0

//! Which sync a node read resolves a `SyncName` to, across the whole set of names the member
//! can carry and across Regions — and that the two node reads answer one request alike.
//!
//! The RULE under test: a node read resolves the sync its request NAMES before it reads the
//! account's configuration, so a `SyncName` other than the one supported sync ("the name of
//! the supported resource data sync is AWS-QuickSetup-ManagedNode",
//! `smithy_query(query="doc", shape="ListNodesSummaryRequest", member="SyncName")`) is refused
//! `ResourceDataSyncNotFoundException` carrying that name and the sync type the read looked it
//! up under, whatever else the request asks for and whether or not the account can run node
//! management at all; `UnsupportedOperationException` is reserved for the account-level
//! condition it is modelled for, a request that names no sync of its own or names the
//! supported one at an endpoint where the integrated experience is not enabled.
//!
//! `all/node_read_sync_refusals.rs` holds the same rule over a handful of names at one
//! endpoint. This suite spans what the rule generalises over that those rows do not: the
//! LENGTH of the name across the modelled `ResourceDataSyncName` range (`@length min 1 max
//! 64`) and one character past it, names that embed the supported name, the Region the
//! request is signed for (a sync is a regional record, so the account's experience is per
//! Region), and that a refusal is a pure read — it registers nothing a later call can see.
//!
//! Every row is answered by BOTH node reads, `ListNodes` and `ListNodesSummary`, which share
//! one sync resolution: the two can never disagree about which refusal a request earns.
//!
//! Calls go through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>` —
//! and the experience is turned on through this service's own `CreateResourceDataSync`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call_in_region, error_code, error_message, router, REGION};

/// The one sync name a node read can read, from `ListNodesSummaryRequest$SyncName`: "the name
/// of the supported resource data sync is AWS-QuickSetup-ManagedNode".
const MANAGED_NODE_SYNC: &str = "AWS-QuickSetup-ManagedNode";

/// The sync type a node read looks its sync up under, which the refusal reports beside the
/// name: a node read's sync aggregates data from its sources
/// (`CreateResourceDataSync`'s `SyncType` doc).
const FROM_SOURCE: &str = "SyncFromSource";

/// The lower bound of the modelled `ResourceDataSyncName` (`@length min 1 max 64`, from
/// `smithy_query(query="operation", operation="ListNodesSummary")`).
const MIN_SYNC_NAME: usize = 1;

/// The upper bound of the same member.
const MAX_SYNC_NAME: usize = 64;

/// A second Region, so the per-Region half of the rule has an endpoint the experience is NOT
/// enabled at while another one has it.
const OTHER_REGION: &str = "us-east-1";

/// The two node reads the rule holds for, with the members each needs beside `SyncName`:
/// `ListNodesSummary` requires an `Aggregators` list (`@length 1..2`), `ListNodes` requires
/// nothing.
const READS: [(&str, Option<&str>); 2] = [
    ("ListNodes", None),
    ("ListNodesSummary", Some("Region")),
];

/// How this service words a sync a request addresses that the Region holds none of.
fn not_found(sync_name: &str) -> String {
    format!("ResourceDataSync with name {sync_name} synctype {FROM_SOURCE} does not exists")
}

/// The body one of [`READS`] is called with for `sync_name`.
fn body(aggregated_by: Option<&str>, sync_name: Option<&str>) -> Value {
    let mut body = json!({});
    if let Some(attribute) = aggregated_by {
        body["Aggregators"] = json!([{
            "AggregatorType": "Count",
            "TypeName": "Instance",
            "AttributeName": attribute,
        }]);
    }
    if let Some(sync_name) = sync_name {
        body["SyncName"] = json!(sync_name);
    }
    body
}

/// A sync name of exactly `length` characters, so a row can sit on a bound of the modelled
/// range rather than near it.
fn name_of_length(length: usize) -> String {
    "n".repeat(length)
}

/// Turn the integrated experience on at `region`'s endpoint, through this service's own
/// `CreateResourceDataSync`, with the sync aggregating that Region.
async fn enable_experience_in(router: &MultiServiceRouter, region: &str) {
    let (status, response) = call_in_region(
        router,
        region,
        "CreateResourceDataSync",
        &json!({
            "SyncName": MANAGED_NODE_SYNC,
            "SyncType": FROM_SOURCE,
            "SyncSource": {
                "SourceType": "SingleAccountMultiRegions",
                "SourceRegions": [region],
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the managed node sync must be created in {region}, got {status} {response}"
    );
}

/// Assert `operation` refuses `sync_name` at `region` as a sync that does not exist, echoing
/// the name the request asked for.
async fn assert_sync_not_found(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    aggregated_by: Option<&str>,
    sync_name: &str,
    case: &str,
) {
    let (status, response) =
        call_in_region(router, region, operation, &body(aggregated_by, Some(sync_name))).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} {response}"
    );
    assert_eq!(
        error_code(&response),
        "ResourceDataSyncNotFoundException",
        "case {case:?}: expected the sync-not-found refusal, got {response}"
    );
    assert_eq!(
        error_message(&response),
        not_found(sync_name),
        "case {case:?}: expected the refusal to name the sync asked for, got {response}"
    );
    assert_eq!(
        (
            response["SyncName"].as_str(),
            response["SyncType"].as_str()
        ),
        (Some(sync_name), Some(FROM_SOURCE)),
        "case {case:?}: expected the refused sync and its type to be echoed, got {response}"
    );
}

/// RULE: every `SyncName` inside the modelled length that is not the supported sync name is a
/// sync that does not exist, carrying the name the request asked for — on both node reads, at
/// an endpoint with the experience and at one without it.
#[tokio::test]
async fn any_name_but_the_supported_one_is_a_sync_that_does_not_exist() {
    // (case, the sync name the request names) — the rows differ by LENGTH across the
    // modelled range and by how the name relates to the supported one.
    let shortest = name_of_length(MIN_SYNC_NAME);
    let longest = name_of_length(MAX_SYNC_NAME);
    let suffixed = format!("{MANAGED_NODE_SYNC}-2");
    let truncated = &MANAGED_NODE_SYNC[..MANAGED_NODE_SYNC.len() - 1];
    let embedded = format!("prefix-{MANAGED_NODE_SYNC}");
    let names: [(&str, &str); 7] = [
        ("the shortest name the member takes", shortest.as_str()),
        ("the longest name the member takes", longest.as_str()),
        ("the supported name with a suffix", suffixed.as_str()),
        ("the supported name one character short", truncated),
        ("the supported name behind a prefix", embedded.as_str()),
        ("a name with the separators of a cursor", "one/two"),
        ("a name of another sync kind", "inventory-to-s3"),
    ];
    // (case, whether the account has the integrated experience at the called endpoint)
    let accounts: [(&str, bool); 2] = [
        ("an account without the experience", false),
        ("an account with the experience", true),
    ];

    for (account, enabled) in accounts {
        for (operation, aggregated_by) in READS {
            let router = router();
            if enabled {
                enable_experience_in(&router, REGION).await;
            }
            for (named, sync_name) in names {
                let case = format!("{operation} for {named:?} at {account}");
                assert_sync_not_found(
                    &router,
                    REGION,
                    operation,
                    aggregated_by,
                    sync_name,
                    &case,
                )
                .await;
            }
        }
    }
}

/// RULE, one character past the modelled bound: a `SyncName` longer than
/// `ResourceDataSyncName` admits is outside the request's own shape, so it is refused as an
/// invalid request rather than as a sync that is missing.
#[tokio::test]
async fn a_name_past_the_modelled_length_is_an_invalid_request() {
    for (operation, aggregated_by) in READS {
        let router = router();
        enable_experience_in(&router, REGION).await;

        let too_long = name_of_length(MAX_SYNC_NAME + 1);
        let case = format!("{operation} for a name of {} characters", too_long.len());
        let (status, response) = call_in_region(
            &router,
            REGION,
            operation,
            &body(aggregated_by, Some(&too_long)),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected the request to be refused as invalid, got {response}"
        );
    }
}

/// RULE, the account-level half: the unsupported-operation refusal belongs to the endpoint
/// whose account has not enabled the experience — a request naming no sync or naming the
/// supported one — and it is decided per Region, so enabling it at one endpoint leaves the
/// other refusing.
#[tokio::test]
async fn the_unsupported_operation_refusal_is_per_region() {
    // (case, the sync the request names) — both forms a request without its own sync takes.
    let rows: [(&str, Option<&str>); 2] = [
        ("naming no sync at all", None),
        ("naming the supported sync", Some(MANAGED_NODE_SYNC)),
    ];

    for (operation, aggregated_by) in READS {
        let router = router();
        enable_experience_in(&router, OTHER_REGION).await;

        for (named, sync_name) in rows {
            let served = format!("{operation} {named} at the enabled endpoint");
            let (status, response) = call_in_region(
                &router,
                OTHER_REGION,
                operation,
                &body(aggregated_by, sync_name),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {served:?}: expected the read to be served, got {status} {response}"
            );

            let refused = format!("{operation} {named} at the other endpoint");
            let (status, response) =
                call_in_region(&router, REGION, operation, &body(aggregated_by, sync_name)).await;
            assert_eq!(
                status, 400,
                "case {refused:?}: expected HTTP 400, got {status} {response}"
            );
            assert_eq!(
                error_code(&response),
                "UnsupportedOperationException",
                "case {refused:?}: expected the unsupported-operation refusal, got {response}"
            );
            assert!(
                response["SyncName"].is_null() && response["SyncType"].is_null(),
                "case {refused:?}: the account-level refusal carries no sync, got {response}"
            );
        }

        // A sync the Region holds none of is still the sync-not-found refusal at the endpoint
        // that CAN run the operation: the two conditions are decided independently.
        assert_sync_not_found(
            &router,
            OTHER_REGION,
            operation,
            aggregated_by,
            "never-created",
            &format!("{operation} for a missing sync at the enabled endpoint"),
        )
        .await;
    }
}

/// RULE, as a read: refusing a request registers nothing. A sync a read was refused for does
/// not come into existence, and the account's experience is what a create put there — so the
/// same calls answer the same way after any number of refusals.
#[tokio::test]
async fn a_refused_read_registers_nothing() {
    for (operation, aggregated_by) in READS {
        let router = router();

        // Refuse the same name twice before anything is created, and once more after.
        for round in ["before the create", "again before the create"] {
            assert_sync_not_found(
                &router,
                REGION,
                operation,
                aggregated_by,
                "asked-for-twice",
                &format!("{operation} for a missing sync {round}"),
            )
            .await;
        }

        let (status, listed) =
            call_in_region(&router, REGION, "ListResourceDataSync", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {operation}: the sync listing must be served, got {status} {listed}"
        );
        assert_eq!(
            listed["ResourceDataSyncItems"].as_array().map(Vec::len),
            Some(0),
            "case {operation}: a refused read must register no sync, got {listed}"
        );

        enable_experience_in(&router, REGION).await;
        assert_sync_not_found(
            &router,
            REGION,
            operation,
            aggregated_by,
            "asked-for-twice",
            &format!("{operation} for a missing sync after the create"),
        )
        .await;

        let (status, response) =
            call_in_region(&router, REGION, operation, &body(aggregated_by, None)).await;
        assert_eq!(
            status, 200,
            "case {operation}: the read the account can run must still be served, got {status} \
             {response}"
        );
    }
}
