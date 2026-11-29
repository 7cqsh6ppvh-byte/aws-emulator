// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DeleteIpamResourceDiscovery`, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=…`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! * Deleting an IPAM resource discovery moves EXACTLY the discovery the request names into the
//!   transient `delete-in-progress` state and answers it as the store holds it; the clock then
//!   owes it `delete-complete`, which a later `DescribeIpamResourceDiscoveries` reports whether
//!   or not anybody calls again. Every other discovery of the account is untouched.
//! * "The default resource discovery is the resource discovery automatically created when you
//!   create an IPAM" (`IpamResourceDiscovery$IsDefault`): it lives and goes with that IPAM, so a
//!   request naming one is refused with `IncorrectState` and nothing about it changes.
//! * A discovery whose deletion has already been asked for no longer exists for this action:
//!   a further delete is refused with `InvalidIpamResourceDiscoveryId.NotFound`, whether the
//!   deletion is still under way or has settled.
//! * An id outside the form this service ISSUES for an `IpamResourceDiscoveryId` is refused as
//!   malformed before any lookup; an id of that form naming no discovery of the account is
//!   refused as not found. Neither writes anything.
//! * Deleting a discovery is not a DISASSOCIATION: an association made against it stays, and
//!   reports "`not-found` - Connection or permissions required to read the results of the
//!   resource discovery are broken … if the owner of the resource discovery … deleted the
//!   resource discovery" (`IpamResourceDiscoveryAssociation$ResourceDiscoveryStatus`).
//! * `DryRun` answers the permission question with `DryRunOperation` and writes nothing,
//!   whatever discovery the request names.
//!
//! Each table row is a distinct input along what those rules generalise over: which optional
//! members the deleted discovery was created with, how many operating Regions it holds, how many
//! other discoveries the account holds beside it, which part of the id is outside the issued
//! form, and which lifecycle state the refused discovery is in.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use ec2::state::{
    DRY_RUN_OPERATION, DRY_RUN_OPERATION_STATUS, INCORRECT_STATE,
    INVALID_IPAM_RESOURCE_DISCOVERY_ID_MALFORMED, INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
    IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE,
    IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS, RESOURCE_TYPE_IPAM_RESOURCE_DISCOVERY,
    TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for, which is therefore each discovery's own Region.
const REGION: &str = "us-east-1";

/// The action under test.
const ACTION: &str = "DeleteIpamResourceDiscovery";

/// "`not-found` - Connection or permissions required to read the results of the resource
/// discovery are broken" — the member of the modelled `IpamAssociatedResourceDiscoveryStatus`
/// enum (`smithy_query(query="shape",shape="IpamAssociatedResourceDiscoveryStatus")`) an
/// association of a deleted discovery reports.
const RESOURCE_DISCOVERY_STATUS_NOT_FOUND: &str = "not-found";

/// A well-formed `IpamResourceDiscoveryId` the account holds no discovery for.
///
/// Spelled from the top of the hexadecimal range rather than the bottom: this store mints ids
/// from a monotonic counter, so an id this high cannot collide with one a created discovery was
/// given however many ids a run has minted.
const UNKNOWN_DISCOVERY_ID: &str = "ipam-res-disco-0ffffffffffffffff";

/// How long a poll for the move the clock owes a deleted discovery keeps looking before giving
/// up: far longer than the span the service records for it, so a loaded host cannot turn "not
/// due yet" into a failure. The loop leaves as soon as the condition holds, so a fast host waits
/// no longer than the span itself.
fn poll_deadline() -> Duration {
    TRANSITION_DELAY * 10
}

/// How long each look of that poll waits before looking again — a client's own retry pause, well
/// under the span it is waiting for.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The emulator the tests drive, as [`super::ec2_query::emulator`] builds it: the router and the
/// engine its store lives in.
fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    super::ec2_query::emulator()
}

/// One call of `action` signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One call of `action` requiring success, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One discovery as a response reports it: the members these rules are about.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedDiscovery {
    id: Option<String>,
    description: Option<String>,
    is_default: Option<String>,
    state: Option<String>,
    /// The `regionName`s of `operatingRegionSet`, sorted: the Regions are a SET, so the order
    /// they are reported in is not part of the rule.
    operating_regions: Vec<String>,
    /// The `tagSet` entries, sorted by key.
    tags: Vec<(String, String)>,
}

/// One discovery element, read off the wire.
fn read_discovery(node: roxmltree::Node<'_, '_>) -> ReportedDiscovery {
    let mut operating_regions: Vec<String> = set_items(node, "operatingRegionSet")
        .into_iter()
        .filter_map(|region| child_text(region, "regionName"))
        .collect();
    operating_regions.sort();
    let mut tags: Vec<(String, String)> = set_items(node, "tagSet")
        .into_iter()
        .map(|tag| {
            (
                child_text(tag, "key").unwrap_or_default(),
                child_text(tag, "value").unwrap_or_default(),
            )
        })
        .collect();
    tags.sort();
    ReportedDiscovery {
        id: child_text(node, "ipamResourceDiscoveryId"),
        description: child_text(node, "description"),
        is_default: child_text(node, "isDefault"),
        state: child_text(node, "state"),
        operating_regions,
        tags,
    }
}

/// The one discovery a `CreateIpamResourceDiscovery` or `DeleteIpamResourceDiscovery` response
/// carries.
fn answered_discovery(case: &str, body: &str) -> ReportedDiscovery {
    let parsed = document(case, body);
    let node = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "ipamResourceDiscoveryId").is_some())
        .unwrap_or_else(|| {
            panic!("case {case:?}: no discovery (no <ipamResourceDiscoveryId>) in {body}")
        });
    read_discovery(node)
}

/// Create one resource discovery through the operation that owns it, and answer its id.
async fn create_discovery(
    case: &str,
    router: &MultiServiceRouter,
    description: Option<&str>,
    regions: &[&str],
    tags: &[(&str, &str)],
) -> String {
    let mut params: Vec<Param> = Vec::new();
    if let Some(description) = description {
        params.push(param("Description", description));
    }
    for (index, region) in regions.iter().enumerate() {
        params.push(param(
            &format!("OperatingRegion.{}.RegionName", index + 1),
            region,
        ));
    }
    if !tags.is_empty() {
        params.push(param(
            "TagSpecification.1.ResourceType",
            RESOURCE_TYPE_IPAM_RESOURCE_DISCOVERY,
        ));
        for (index, (key, value)) in tags.iter().enumerate() {
            params.push(param(
                &format!("TagSpecification.1.Tag.{}.Key", index + 1),
                key,
            ));
            params.push(param(
                &format!("TagSpecification.1.Tag.{}.Value", index + 1),
                value,
            ));
        }
    }
    let body = ok(case, router, "CreateIpamResourceDiscovery", &params).await;
    answered_discovery(case, &body)
        .id
        .unwrap_or_else(|| panic!("case {case:?}: the created discovery reports an id, got {body}"))
}

/// Create one IPAM through the operation that owns it, and answer the id of the default resource
/// discovery it came up with beside the IPAM's own id.
async fn create_ipam(case: &str, router: &MultiServiceRouter) -> (String, String) {
    let body = ok(case, router, "CreateIpam", &[]).await;
    let parsed = document(case, &body);
    let ipam = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "ipamId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no IPAM (no <ipamId>) in {body}"));
    let read = |name: &str| -> String {
        child_text(ipam, name)
            .unwrap_or_else(|| panic!("case {case:?}: no <{name}> on the IPAM in {body}"))
    };
    (read("ipamId"), read("defaultResourceDiscoveryId"))
}

/// The `DeleteIpamResourceDiscovery` call, as its HTTP status and body.
async fn delete_discovery(
    router: &MultiServiceRouter,
    discovery_id: &str,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut params = vec![param("IpamResourceDiscoveryId", discovery_id)];
    params.extend(extra.iter().map(|(name, value)| param(name, value)));
    invoke(router, ACTION, &params).await
}

/// The one discovery `DescribeIpamResourceDiscoveries` narrowed to `discovery_id` reports.
async fn described(case: &str, router: &MultiServiceRouter, discovery_id: &str) -> ReportedDiscovery {
    let body = ok(
        case,
        router,
        "DescribeIpamResourceDiscoveries",
        &[param("IpamResourceDiscoveryId.1", discovery_id)],
    )
    .await;
    let parsed = document(case, &body);
    let items = set_items(parsed.root_element(), "ipamResourceDiscoverySet");
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: expected exactly one discovery for {discovery_id}, got {body}"
    );
    read_discovery(items[0])
}

/// The ids of every resource discovery the store holds, which is what proves a refusal wrote
/// nothing.
fn stored_ids(engine: &engine::InMemoryEngine) -> BTreeSet<String> {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let store = state.lock();
    store.ipam_resource_discoveries.keys().cloned().collect()
}

/// The state the store holds for `discovery_id`, read directly so a refusal's "nothing moved"
/// can be checked without a further wire call.
fn stored_state(engine: &engine::InMemoryEngine, discovery_id: &str) -> Option<String> {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let store = state.lock();
    store
        .ipam_resource_discoveries
        .get(discovery_id)
        .and_then(|discovery| discovery.state.clone())
}

/// Poll `DescribeIpamResourceDiscoveries` for `discovery_id` until it reports `wanted` or a
/// deadline far past the span the service records passes, and answer that last state.
///
/// The wait is on the CONDITION, not on a span: the loop leaves the moment the state is the one
/// asked for, and [`poll_deadline`] is only the point at which it gives up and lets the assertion
/// report what it last saw.
async fn poll_until_state(
    case: &str,
    router: &MultiServiceRouter,
    discovery_id: &str,
    wanted: &str,
) -> String {
    let deadline = Instant::now() + poll_deadline();
    loop {
        let state = described(case, router, discovery_id)
            .await
            .state
            .unwrap_or_default();
        if state == wanted || Instant::now() >= deadline {
            return state;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

// ---------------------------------------------------------------------------
// What a delete moves, and what the clock then completes
// ---------------------------------------------------------------------------

/// One row of the delete table: the case, the optional members the deleted discovery was created
/// with, and how many other discoveries the account holds beside it.
struct DeleteCase {
    case: &'static str,
    description: Option<&'static str>,
    regions: Vec<&'static str>,
    tags: Vec<(&'static str, &'static str)>,
    others: usize,
}

/// The rule: `DeleteIpamResourceDiscovery` leaves EXACTLY the discovery the request names in the
/// transient `delete-in-progress` state, answers it as the store holds it, and the clock then
/// owes it `delete-complete` — so a later describe reports that terminal state and every other
/// discovery of the account is untouched.
#[tokio::test]
async fn deleting_a_discovery_moves_it_and_the_clock_completes_it() {
    let cases = [
        DeleteCase {
            case: "a discovery created with no optional member",
            description: None,
            regions: Vec::new(),
            tags: Vec::new(),
            others: 0,
        },
        DeleteCase {
            case: "a described and tagged discovery",
            description: Some("the discovery this delete takes away"),
            regions: Vec::new(),
            tags: vec![("Owner", "TeamA"), ("Tier", "test")],
            others: 0,
        },
        DeleteCase {
            case: "a discovery operating in three Regions",
            description: Some("one that discovers widely"),
            regions: vec!["us-west-2", "eu-west-1"],
            tags: Vec::new(),
            others: 0,
        },
        DeleteCase {
            case: "one of three discoveries of the account",
            description: None,
            regions: vec!["us-west-2"],
            tags: vec![("Name", "the doomed one")],
            others: 2,
        },
    ];

    for row in cases {
        let DeleteCase {
            case,
            description,
            regions,
            tags,
            others,
        } = row;
        let (router, engine) = emulator();
        let mut kept: BTreeSet<String> = BTreeSet::new();
        for index in 0..others {
            kept.insert(
                create_discovery(
                    case,
                    &router,
                    Some(&format!("another discovery {index}")),
                    &[],
                    &[],
                )
                .await,
            );
        }
        let discovery_id = create_discovery(case, &router, description, &regions, &tags).await;

        let (status, body) = delete_discovery(&router, &discovery_id, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 deleting {discovery_id}, got {status} with body \
             {body}"
        );
        let answered = answered_discovery(case, &body);
        assert_eq!(
            answered.id.as_deref(),
            Some(discovery_id.as_str()),
            "case {case:?}: the delete answers the discovery it was asked about, got {body}"
        );
        assert_eq!(
            answered.state.as_deref(),
            Some(IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS),
            "case {case:?}: a deleted discovery is answered in the transient state, got {body}"
        );
        assert_eq!(
            answered.is_default.as_deref(),
            Some("false"),
            "case {case:?}: a caller-created discovery is not a default one, got {body}"
        );
        assert_eq!(
            answered.description.as_deref(),
            description,
            "case {case:?}: the deleted discovery reports the description it was created with, \
             got {body}"
        );
        let mut expected_regions: Vec<String> = regions
            .iter()
            .map(|region| (*region).to_string())
            .chain([REGION.to_string()])
            .collect();
        expected_regions.sort();
        assert_eq!(
            answered.operating_regions, expected_regions,
            "case {case:?}: the deleted discovery reports the Regions it operates in, got {body}"
        );
        let mut expected_tags: Vec<(String, String)> = tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        expected_tags.sort();
        assert_eq!(
            answered.tags, expected_tags,
            "case {case:?}: the deleted discovery reports the tags it was created with, got {body}"
        );

        // The store holds what the caller was answered, so a reader sees the delete under way.
        assert_eq!(
            described(case, &router, &discovery_id).await.state.as_deref(),
            Some(IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS),
            "case {case:?}: the describe reports the discovery as the delete left it"
        );

        // The clock owes the terminal state, whether or not anybody calls again.
        let settled = poll_until_state(
            case,
            &router,
            &discovery_id,
            IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE,
        )
        .await;
        assert_eq!(
            settled, IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE,
            "case {case:?}: the clock owes {discovery_id} the terminal delete state, it read as \
             {settled:?}"
        );

        // Nothing else moved: every other discovery of the account is still there and is not on
        // its way out.
        for other in &kept {
            let state = stored_state(&engine, other);
            assert!(
                state
                    .as_deref()
                    .is_some_and(|state| state != IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS
                        && state != IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE),
                "case {case:?}: the delete took exactly one discovery, yet {other} reads as \
                 {state:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The discovery an IPAM comes up with
// ---------------------------------------------------------------------------

/// The rule: "the default resource discovery is the resource discovery automatically created
/// when you create an IPAM" (`IpamResourceDiscovery$IsDefault`) — it lives and goes with that
/// IPAM, so a request naming one is refused with `IncorrectState` and nothing about it changes.
///
/// The rows differ along the lifecycle state the default discovery is in when it is named:
/// straight after the create, and once the clock has completed the IPAM's creation.
#[tokio::test]
async fn the_default_discovery_of_an_ipam_cannot_be_deleted() {
    for case in [
        "the default discovery straight after the create",
        "the default discovery once its creation has settled",
    ] {
        let (router, engine) = emulator();
        let (ipam_id, default_discovery) = create_ipam(case, &router).await;
        let created = create_discovery(case, &router, Some("a discovery a caller asked for"), &[], &[])
            .await;
        if case.contains("settled") {
            let settled =
                poll_until_state(case, &router, &default_discovery, "create-complete").await;
            assert_eq!(
                settled, "create-complete",
                "case {case:?}: the IPAM's own discovery completes its creation, it read as \
                 {settled:?}"
            );
        }

        let before = stored_state(&engine, &default_discovery);
        let (status, body) = delete_discovery(&router, &default_discovery, &[]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 deleting {default_discovery}, got {status} with \
             body {body}"
        );
        assert_eq!(
            error_code(&body),
            INCORRECT_STATE,
            "case {case:?}: expected {INCORRECT_STATE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "The specified action is not valid. The resource discovery {default_discovery} \
                 is a default resource discovery."
            ),
            "case {case:?}: the refusal names the discovery the request asked about, got {body}"
        );

        // Nothing was written: the refusal did not START a deletion.
        let after = stored_state(&engine, &default_discovery);
        assert!(
            after
                .as_deref()
                .is_some_and(|state| state != IPAM_RESOURCE_DISCOVERY_STATE_DELETE_IN_PROGRESS),
            "case {case:?}: a refused delete writes nothing, yet {default_discovery} moved from \
             {before:?} to {after:?}"
        );
        assert_eq!(
            stored_ids(&engine),
            BTreeSet::from([default_discovery.clone(), created.clone()]),
            "case {case:?}: the refusal left the store's discoveries alone"
        );
        // The IPAM still reports the discovery it came up with.
        let body = ok(case, &router, "DescribeIpams", &[param("IpamId.1", &ipam_id)]).await;
        assert!(
            body.contains(&default_discovery),
            "case {case:?}: the IPAM still names {default_discovery}, got {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// A delete already asked for
// ---------------------------------------------------------------------------

/// The rule: a discovery whose deletion has already been asked for no longer exists for this
/// action, so a further delete is refused with `InvalidIpamResourceDiscoveryId.NotFound` rather
/// than as a state conflict — whether the deletion is still under way or has settled.
#[tokio::test]
async fn a_discovery_whose_deletion_was_already_asked_for_is_not_found() {
    let (router, _engine) = emulator();
    let discovery_id =
        create_discovery("the discovery deleted twice", &router, None, &[], &[]).await;
    let (status, body) = delete_discovery(&router, &discovery_id, &[]).await;
    assert_eq!(
        status, 200,
        "the first delete is accepted, got {status} with body {body}"
    );

    // Straight after the first delete, while the clock still owes the terminal state.
    let (status, body) = delete_discovery(&router, &discovery_id, &[]).await;
    assert_eq!(
        status, 400,
        "a discovery already being deleted is refused, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
        "expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND} while the delete is under way, \
         got {body}"
    );
    assert!(
        error_message(&body).contains(&discovery_id),
        "the refusal names the id the request asked about, got {body}"
    );

    // And once the clock has settled the deletion, every time.
    let settled = poll_until_state(
        "the settled delete",
        &router,
        &discovery_id,
        IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE,
    )
    .await;
    assert_eq!(
        settled, IPAM_RESOURCE_DISCOVERY_STATE_DELETE_COMPLETE,
        "the deleted discovery reaches its terminal state, it read as {settled:?}"
    );
    let (status, body) = delete_discovery(&router, &discovery_id, &[]).await;
    assert_eq!(
        status, 400,
        "a discovery whose deletion has settled is refused, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
        "expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND} once the delete has settled, \
         got {body}"
    );
}

// ---------------------------------------------------------------------------
// The ids a delete refuses
// ---------------------------------------------------------------------------

/// The rule: an id outside the form this service ISSUES is refused as malformed before any
/// lookup, an id of that form naming no discovery of the account is refused as not found, and
/// neither writes anything.
#[tokio::test]
async fn an_id_this_service_could_not_have_issued_is_refused_before_any_lookup() {
    let (router, engine) = emulator();
    let discovery_id =
        create_discovery("the discovery no refusal touches", &router, None, &[], &[]).await;

    // Each row is a different part of the issued form being wrong: nothing at all, no prefix,
    // the prefix alone, an empty suffix, a suffix that is not hexadecimal, the ASSOCIATION
    // resource's prefix, which extends this one, and the issued prefix in another case.
    for (case, id) in [
        ("an empty id", ""),
        ("no prefix at all", "not-a-discovery-id"),
        ("the prefix alone", "ipam-res-disco"),
        ("an empty suffix", "ipam-res-disco-"),
        (
            "a suffix that is not hexadecimal",
            "ipam-res-disco-0123456789abcdefz",
        ),
        (
            "the association resource's prefix",
            "ipam-res-disco-assoc-0123456789abcdef0",
        ),
        (
            "the prefix in another case",
            "IPAM-RES-DISCO-0123456789abcdef0",
        ),
    ] {
        let (status, body) = delete_discovery(&router, id, &[]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for {id:?}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_IPAM_RESOURCE_DISCOVERY_ID_MALFORMED,
            "case {case:?}: expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_MALFORMED} for {id:?}, \
             got {body}"
        );
    }

    let (status, body) = delete_discovery(&router, UNKNOWN_DISCOVERY_ID, &[]).await;
    assert_eq!(
        status, 400,
        "a well-formed id the account holds no discovery for is refused, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
        "expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND} for {UNKNOWN_DISCOVERY_ID}, got \
         {body}"
    );
    assert!(
        error_message(&body).contains(UNKNOWN_DISCOVERY_ID),
        "the refusal names the id the request asked about, got {body}"
    );

    // Nothing was written by any of it.
    assert_eq!(
        stored_ids(&engine),
        BTreeSet::from([discovery_id.clone()]),
        "every refusal left the store alone"
    );
    let state = described("after every refusal", &router, &discovery_id)
        .await
        .state;
    assert!(
        state
            .as_deref()
            .is_some_and(|state| state.starts_with("create-")),
        "the one discovery the account holds is still on its creation path, it reads as {state:?}"
    );
}

// ---------------------------------------------------------------------------
// What an association of the deleted discovery reports
// ---------------------------------------------------------------------------

/// The rule: deleting a resource discovery is not a DISASSOCIATION — the association stays, and
/// reports the broken-results status the model names for a discovery its owner deleted
/// (`IpamResourceDiscoveryAssociation$ResourceDiscoveryStatus`).
#[tokio::test]
async fn an_association_of_a_deleted_discovery_reports_the_broken_results_status() {
    let case = "an associated discovery is deleted";
    let (router, _engine) = emulator();
    let (ipam_id, _default_discovery) = create_ipam(case, &router).await;
    let discovery_id = create_discovery(case, &router, Some("an associated discovery"), &[], &[]).await;
    let body = ok(
        case,
        &router,
        "AssociateIpamResourceDiscovery",
        &[
            param("IpamId", &ipam_id),
            param("IpamResourceDiscoveryId", &discovery_id),
        ],
    )
    .await;
    let parsed = document(case, &body);
    let association = parsed
        .descendants()
        .find(|node| {
            node.is_element() && child(*node, "ipamResourceDiscoveryAssociationId").is_some()
        })
        .unwrap_or_else(|| panic!("case {case:?}: no association in {body}"));
    let association_id = child_text(association, "ipamResourceDiscoveryAssociationId")
        .unwrap_or_else(|| panic!("case {case:?}: the association reports an id, got {body}"));

    let (status, body) = delete_discovery(&router, &discovery_id, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an associated discovery is deletable, got {status} with body {body}"
    );

    let body = ok(
        case,
        &router,
        "DescribeIpamResourceDiscoveryAssociations",
        &[param(
            "IpamResourceDiscoveryAssociationId.1",
            &association_id,
        )],
    )
    .await;
    let parsed = document(case, &body);
    let items = set_items(parsed.root_element(), "ipamResourceDiscoveryAssociationSet");
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: the association survives the discovery's deletion, got {body}"
    );
    assert_eq!(
        child_text(items[0], "ipamResourceDiscoveryId").as_deref(),
        Some(discovery_id.as_str()),
        "case {case:?}: the association still names the discovery it was made for, got {body}"
    );
    assert_eq!(
        child_text(items[0], "resourceDiscoveryStatus").as_deref(),
        Some(RESOURCE_DISCOVERY_STATUS_NOT_FOUND),
        "case {case:?}: the association of a deleted discovery reports broken results, got {body}"
    );
}

// ---------------------------------------------------------------------------
// DryRun
// ---------------------------------------------------------------------------

/// The rule: `DryRun` asks about the CALLER's permission, so it is answered with
/// `DryRunOperation` once the request's own form has been checked and before anything is
/// resolved or written — whatever discovery the request names — while an id outside the issued
/// form is still malformed.
#[tokio::test]
async fn a_dry_run_answers_the_permission_question_and_writes_nothing() {
    let (router, engine) = emulator();
    let (_ipam_id, default_discovery) = create_ipam("the IPAM a dry run names", &router).await;
    let created = create_discovery("the dry run's target", &router, None, &[], &[]).await;

    for (case, id) in [
        ("a created discovery", created.clone()),
        ("an IPAM's default discovery", default_discovery.clone()),
        ("an id naming no discovery", UNKNOWN_DISCOVERY_ID.to_string()),
    ] {
        let (status, body) = delete_discovery(&router, &id, &[("DryRun", "true")]).await;
        assert_eq!(
            status, DRY_RUN_OPERATION_STATUS,
            "case {case:?}: expected HTTP {DRY_RUN_OPERATION_STATUS} for {id}, got {status} with \
             {body}"
        );
        assert_eq!(
            error_code(&body),
            DRY_RUN_OPERATION,
            "case {case:?}: expected {DRY_RUN_OPERATION} for {id}, got {body}"
        );
    }

    // The form of the id is checked BEFORE the permission question, so a malformed id is still
    // malformed under DryRun.
    let (status, body) = delete_discovery(&router, "ipam-res-disco-nope", &[("DryRun", "true")]).await;
    assert_eq!(
        status, 400,
        "a malformed id is refused for its form even under DryRun, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        INVALID_IPAM_RESOURCE_DISCOVERY_ID_MALFORMED,
        "expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_MALFORMED}, got {body}"
    );

    // Nothing moved: a dry run resolves nothing and writes nothing.
    assert_eq!(
        stored_ids(&engine),
        BTreeSet::from([default_discovery.clone(), created.clone()]),
        "every dry run left the store alone"
    );
    for id in [default_discovery, created] {
        let state = stored_state(&engine, &id);
        assert!(
            state
                .as_deref()
                .is_some_and(|state| state.starts_with("create-")),
            "a dry run started no deletion, yet {id} reads as {state:?}"
        );
    }
}
