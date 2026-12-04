// SPDX-License-Identifier: CC0-1.0

//! That the whole chain of resources an IPAM prefix list resolver TARGET needs settles, driven
//! over the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=<Operation>`, answered
//! with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: **a resource of this chain is answered by its create in the
//! non-terminal `create-in-progress` state its own state catalog carries, and the CLOCK owes it
//! `create-complete` — so an independent describe reports that terminal state without any
//! further write, and a target that tracks its prefix list reports the version it synchronized
//! by the time its own creation has settled.** The state catalogs document those two values
//! (`smithy_query(query="shape",shape="IpamState")`,
//! `smithy_query(query="shape",shape="PrefixListState")`,
//! `smithy_query(query="shape",shape="IpamPrefixListResolverState")`,
//! `smithy_query(query="shape",shape="IpamPrefixListResolverTargetState")` — each lists
//! `create-in-progress`, `create-complete` and `create-failed`), and
//! `IpamPrefixListResolverTarget$LastSyncedVersion` is "the version of the prefix list that was
//! last successfully synchronized by this target", so a settled tracking target has one. A
//! client that waits for the documented terminal state before using the resource — which is
//! what every SDK waiter does — therefore gets there.
//!
//! The rows differ along what the rule generalises over: the resource KIND it holds for, and so
//! the operation that creates it, the describe that reports it and the state catalog its values
//! come from — the IPAM, the customer-managed prefix list the resolver target resolves, the
//! resolver itself and the target. Every resource is created through the operation that owns it,
//! so nothing here is seeded behind the API's back, and each is then read back through its own
//! describe rather than through the create's answer.

use std::time::Duration;

use ec2::state::{
    ADDRESS_FAMILY_IPV4, FIRST_PREFIX_LIST_VERSION,
    IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_COMPLETE,
    IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_IN_PROGRESS, IPAM_STATE_CREATE_COMPLETE,
    IPAM_STATE_CREATE_IN_PROGRESS, PREFIX_LIST_ADDRESS_FAMILY_IPV4,
    PREFIX_LIST_STATE_CREATE_COMPLETE, PREFIX_LIST_STATE_CREATE_IN_PROGRESS,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, indexed};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for, which is therefore the IPAM's operating Region and
/// the Region the prefix list the target resolves lives in.
const REGION: &str = "us-east-1";

/// How long a wait below may go on for before the test gives up: far above the span the store
/// owes any transition, so a loaded or slow host does not fail a claim about the service.
const GENEROUS_DEADLINE: Duration = Duration::from_secs(60);

/// How often those waits look again at the condition they are waiting for.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One `action` call signed for [`REGION`] that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = super::ec2_query::call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// ONE resource of the chain, as the rule holds for it: how it is read back, and the two states
/// of its own catalog the rule names.
struct Waited {
    /// What the resource is, for the assertions to name.
    kind: &'static str,
    /// The id its create minted.
    id: String,
    /// The operation that reports it.
    describe: &'static str,
    /// The form parameter that describe selects it by, as an indexed list.
    id_parameter: &'static str,
    /// The non-terminal state the create answers it in.
    in_progress: &'static str,
    /// The terminal state the clock owes it.
    complete: &'static str,
}

/// The id a create minted, having first held its answer to the rule's first half: the resource
/// is reported in the non-terminal state it is being created in, not in a terminal one.
fn created(case: &str, body: &str, id_element: &str, in_progress: &str) -> String {
    assert_eq!(
        element(body, "state").as_deref(),
        Some(in_progress),
        "case {case:?}: the create answers the resource while it is still being created, got \
         {body}"
    );
    element(body, id_element).unwrap_or_else(|| {
        panic!("case {case:?}: no <{id_element}> on the created resource in {body}")
    })
}

/// The state `waited`'s own describe reports for it right now.
async fn described_state(case: &str, router: &MultiServiceRouter, waited: &Waited) -> String {
    let body = ok(
        case,
        router,
        waited.describe,
        &indexed(waited.id_parameter, &[waited.id.as_str()]),
    )
    .await;
    element(&body, "state").unwrap_or_else(|| {
        panic!(
            "case {case:?}: {} reported no <state> for the {} {} in {body}",
            waited.describe, waited.kind, waited.id
        )
    })
}

/// Wait until `waited` reports its terminal state, answering the state it then reports.
///
/// The wait is for that CONDITION — looking again until it holds or [`GENEROUS_DEADLINE`]
/// passes — rather than for a span to go by, so what is asserted afterwards does not depend on
/// how fast this host runs. Every state read on the way has to be the one the resource is being
/// created in: a `*-failed` state, or any other, is a divergence the wait reports at once rather
/// than sitting out the whole deadline.
async fn until_it_is_created(case: &str, router: &MultiServiceRouter, waited: &Waited) -> String {
    let deadline = std::time::Instant::now() + GENEROUS_DEADLINE;
    loop {
        let state = described_state(case, router, waited).await;
        if state == waited.complete {
            return state;
        }
        assert_eq!(
            state.as_str(),
            waited.in_progress,
            "case {case:?}: the {} {} must report either {:?} or {:?} while it is created, got \
             {state:?}",
            waited.kind,
            waited.id,
            waited.in_progress,
            waited.complete
        );
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the {} {} never left {:?} for {:?}",
            waited.kind,
            waited.id,
            waited.in_progress,
            waited.complete
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `lastSyncedVersion` the target `target_id` names reports now, as the describe that owns
/// it reports it — `None` where it reports none at all.
async fn last_synced_version(
    case: &str,
    router: &MultiServiceRouter,
    target_id: &str,
) -> Option<String> {
    let body = ok(
        case,
        router,
        "DescribeIpamPrefixListResolverTargets",
        &indexed("IpamPrefixListResolverTargetId", &[target_id]),
    )
    .await;
    let parsed = document(case, &body);
    let node = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "ipamPrefixListResolverTargetId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no target reported in {body}"));
    child_text(node, "lastSyncedVersion")
}

/// Every kind in the chain: the create answers it being created, its own describe then reports
/// it created, and the tracking target reports the prefix list version it synchronized.
#[tokio::test]
async fn every_resource_of_the_prefix_list_resolver_chain_reaches_create_complete() {
    let case = "the chain a tracking resolver target needs";
    let (router, _engine) = super::ec2_query::emulator();
    let mut chain: Vec<Waited> = Vec::new();

    // The IPAM the resolver belongs to.
    let body = ok(
        case,
        &router,
        "CreateIpam",
        &[param("OperatingRegion.1.RegionName", REGION)],
    )
    .await;
    let ipam_id = created(case, &body, "ipamId", IPAM_STATE_CREATE_IN_PROGRESS);
    chain.push(Waited {
        kind: "IPAM",
        id: ipam_id.clone(),
        describe: "DescribeIpams",
        id_parameter: "IpamId",
        in_progress: IPAM_STATE_CREATE_IN_PROGRESS,
        complete: IPAM_STATE_CREATE_COMPLETE,
    });

    // The customer-managed prefix list the target resolves into, carrying one entry, which
    // leaves it standing at its first version.
    let body = ok(
        case,
        &router,
        "CreateManagedPrefixList",
        &[
            param("PrefixListName", "the-list-the-target-resolves"),
            param("AddressFamily", PREFIX_LIST_ADDRESS_FAMILY_IPV4),
            param("MaxEntries", "1"),
            param("Entry.1.Cidr", "10.0.0.0/24"),
        ],
    )
    .await;
    let prefix_list_id = created(
        case,
        &body,
        "prefixListId",
        PREFIX_LIST_STATE_CREATE_IN_PROGRESS,
    );
    chain.push(Waited {
        kind: "managed prefix list",
        id: prefix_list_id.clone(),
        describe: "DescribeManagedPrefixLists",
        id_parameter: "PrefixListId",
        in_progress: PREFIX_LIST_STATE_CREATE_IN_PROGRESS,
        complete: PREFIX_LIST_STATE_CREATE_COMPLETE,
    });

    // The resolver, which belongs to that IPAM.
    let body = ok(
        case,
        &router,
        "CreateIpamPrefixListResolver",
        &[
            param("IpamId", &ipam_id),
            param("AddressFamily", ADDRESS_FAMILY_IPV4),
        ],
    )
    .await;
    let resolver_id = created(
        case,
        &body,
        "ipamPrefixListResolverId",
        IPAM_STATE_CREATE_IN_PROGRESS,
    );
    chain.push(Waited {
        kind: "prefix list resolver",
        id: resolver_id.clone(),
        describe: "DescribeIpamPrefixListResolvers",
        id_parameter: "IpamPrefixListResolverId",
        in_progress: IPAM_STATE_CREATE_IN_PROGRESS,
        complete: IPAM_STATE_CREATE_COMPLETE,
    });

    // The target, which tracks the latest version of that list.
    let body = ok(
        case,
        &router,
        "CreateIpamPrefixListResolverTarget",
        &[
            param("IpamPrefixListResolverId", &resolver_id),
            param("PrefixListId", &prefix_list_id),
            param("PrefixListRegion", REGION),
            param("TrackLatestVersion", "true"),
        ],
    )
    .await;
    let target_id = created(
        case,
        &body,
        "ipamPrefixListResolverTargetId",
        IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_IN_PROGRESS,
    );
    chain.push(Waited {
        kind: "prefix list resolver target",
        id: target_id.clone(),
        describe: "DescribeIpamPrefixListResolverTargets",
        id_parameter: "IpamPrefixListResolverTargetId",
        in_progress: IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_IN_PROGRESS,
        complete: IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_COMPLETE,
    });

    for waited in &chain {
        let settled = until_it_is_created(case, &router, waited).await;
        assert_eq!(
            settled.as_str(),
            waited.complete,
            "case {case:?}: expected the {} {} to be reported {:?}, got {settled:?}",
            waited.kind,
            waited.id,
            waited.complete
        );
    }

    // "The version of the prefix list that was last successfully synchronized by this target"
    // (`IpamPrefixListResolverTarget$LastSyncedVersion`): a target that follows the list has
    // synchronized the version the list stands at, which for a list a create just minted is its
    // first.
    assert_eq!(
        last_synced_version(case, &router, &target_id).await,
        Some(FIRST_PREFIX_LIST_VERSION.to_string()),
        "case {case:?}: expected the settled target {target_id} to report the version it \
         synchronized of {prefix_list_id}"
    );
}
