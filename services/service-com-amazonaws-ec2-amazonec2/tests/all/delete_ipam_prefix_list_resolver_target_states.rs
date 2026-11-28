// SPDX-License-Identifier: CC0-1.0

//! `DeleteIpamPrefixListResolverTarget` over the STATE the target stands in when the delete
//! arrives, driven over the wire the service speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=…`, answered with XML
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a delete resolves the target the request names and writes that deletion
//! whatever NON-delete state the target stands in, answering and storing the stored record in
//! the transient `delete-in-progress` state, superseding whatever move the clock still owed that
//! target, freeing the prefix list the target was the association of, and touching no other
//! target; once a delete has been asked for, a second one is refused `IncorrectState` naming the
//! delete state the target is in — in both of them.
//!
//! Each table row is a distinct input along what that rule generalises over: the state the
//! target stands in when the delete arrives — the two states a creation passes through
//! (`create-in-progress`, `create-complete`) and the two a modification does
//! (`modify-in-progress`, `sync-complete`), from the `IpamPrefixListResolverTargetState` catalog
//! (`smithy_query(query="shape",shape="IpamPrefixListResolverTargetState")`) — and, for the
//! refusal, which of the two delete states it already stands in.
//!
//! The suite beside this one (`ipam_prefix_list_resolver_target_deletion`) covers the delete of a
//! freshly created target, the teardown a resolver's delete waits for, and what a delete refuses;
//! this one covers the state dimension and the isolation of the targets a delete does not name.

use std::time::Duration;

use ec2::state::{
    ADDRESS_FAMILY_IPV4, INCORRECT_STATE, IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_COMPLETE,
    IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_IN_PROGRESS,
    IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_DELETE_COMPLETE,
    IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_DELETE_IN_PROGRESS,
    IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_MODIFY_IN_PROGRESS,
    IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_SYNC_COMPLETE, PREFIX_LIST_ADDRESS_FAMILY_IPV4,
    TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, indexed};
use super::wire::{Param, param};

/// The Region every call here is signed for, which is therefore each IPAM's home Region.
const REGION: &str = "us-east-1";

const CREATE_TARGET: &str = "CreateIpamPrefixListResolverTarget";
const MODIFY_TARGET: &str = "ModifyIpamPrefixListResolverTarget";
const DELETE_TARGET: &str = "DeleteIpamPrefixListResolverTarget";
const DESCRIBE_TARGETS: &str = "DescribeIpamPrefixListResolverTargets";
const DESCRIBE_PREFIX_LISTS: &str = "DescribeManagedPrefixLists";

/// The version a freshly created managed prefix list stands at, which is the only version a
/// target of it can be pinned to.
const FIRST_VERSION: &str = "1";

/// How long to keep looking for a move the clock owes before giving up: many times the span
/// itself, so a loaded host has room and nothing here is bounded by how fast the host runs.
fn polling_deadline() -> std::time::Instant {
    std::time::Instant::now() + TRANSITION_DELAY * 20 + Duration::from_secs(10)
}

/// How long to wait between two looks at a state the clock is going to move.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    super::ec2_query::emulator()
}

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

/// Create one IPAM and answer the `IpamId` it minted.
async fn create_ipam(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "CreateIpam", &[]).await;
    element(&body, "ipamId")
        .unwrap_or_else(|| panic!("case {case:?}: no <ipamId> on the created IPAM in {body}"))
}

/// Create one IPAM prefix list resolver in `ipam_id` and answer its id.
async fn create_resolver(case: &str, router: &MultiServiceRouter, ipam_id: &str) -> String {
    let body = ok(
        case,
        router,
        "CreateIpamPrefixListResolver",
        &[
            param("IpamId", ipam_id),
            param("AddressFamily", ADDRESS_FAMILY_IPV4),
            param("Description", case),
        ],
    )
    .await;
    element(&body, "ipamPrefixListResolverId")
        .unwrap_or_else(|| panic!("case {case:?}: no <ipamPrefixListResolverId> in {body}"))
}

/// Create one customer-managed prefix list and answer the `PrefixListId` it minted.
async fn create_prefix_list(case: &str, router: &MultiServiceRouter, name: &str) -> String {
    let body = ok(
        case,
        router,
        "CreateManagedPrefixList",
        &[
            param("PrefixListName", name),
            param("AddressFamily", PREFIX_LIST_ADDRESS_FAMILY_IPV4),
            param("MaxEntries", "5"),
        ],
    )
    .await;
    element(&body, "prefixListId")
        .unwrap_or_else(|| panic!("case {case:?}: no <prefixListId> in {body}"))
}

/// Create one target of `prefix_list_id` against `resolver_id`, tracking the latest version, and
/// answer the `IpamPrefixListResolverTargetId` it minted.
async fn create_target(
    case: &str,
    router: &MultiServiceRouter,
    resolver_id: &str,
    prefix_list_id: &str,
) -> String {
    let body = ok(
        case,
        router,
        CREATE_TARGET,
        &[
            param("IpamPrefixListResolverId", resolver_id),
            param("PrefixListId", prefix_list_id),
            param("PrefixListRegion", REGION),
            param("TrackLatestVersion", "true"),
        ],
    )
    .await;
    element(&body, "ipamPrefixListResolverTargetId")
        .unwrap_or_else(|| panic!("case {case:?}: no target id in {body}"))
}

/// The `state` the describe reports for one target.
async fn described_state(case: &str, router: &MultiServiceRouter, target_id: &str) -> String {
    let body = ok(
        case,
        router,
        DESCRIBE_TARGETS,
        &indexed("IpamPrefixListResolverTargetId", &[target_id]),
    )
    .await;
    element(&body, "state").unwrap_or_else(|| {
        panic!("case {case:?}: the describe reported no state for {target_id} in {body}")
    })
}

/// Look at the state the describe reports for `target_id` until it is `wanted`, or until a
/// generous deadline passes — the condition is what is waited for, never a fixed duration.
async fn await_state(case: &str, router: &MultiServiceRouter, target_id: &str, wanted: &str) {
    let deadline = polling_deadline();
    loop {
        let state = described_state(case, router, target_id).await;
        if state == wanted {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the clock to move {target_id} to {wanted:?}, it stayed \
             {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What the prefix list `prefix_list_id` reports about the target it is managed by: the target
/// id it names, and whether it reports its synchronization as enabled.
async fn prefix_list_association(
    case: &str,
    router: &MultiServiceRouter,
    prefix_list_id: &str,
) -> (Option<String>, Option<String>) {
    let body = ok(
        case,
        router,
        DESCRIBE_PREFIX_LISTS,
        &indexed("PrefixListId", &[prefix_list_id]),
    )
    .await;
    (
        element(&body, "ipamPrefixListResolverTargetId"),
        element(&body, "ipamPrefixListResolverSyncEnabled"),
    )
}

/// One row of the state table: how the target is brought to the state the delete arrives in.
struct StateCase {
    case: &'static str,
    /// Whether a `ModifyIpamPrefixListResolverTarget` is applied before the delete — which is
    /// what puts the target on the modification's half of the state catalog.
    modified: bool,
    /// Whether the move the clock owed that call is waited out before the delete.
    settled: bool,
    /// The state the target therefore stands in when the delete arrives.
    state_when_deleted: &'static str,
}

/// The four non-delete states a stored target can stand in, from the
/// `IpamPrefixListResolverTargetState` catalog.
fn state_cases() -> Vec<StateCase> {
    vec![
        StateCase {
            case: "a target whose creation has not settled yet",
            modified: false,
            settled: false,
            state_when_deleted: IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_IN_PROGRESS,
        },
        StateCase {
            case: "a target whose creation the clock has settled",
            modified: false,
            settled: true,
            state_when_deleted: IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_COMPLETE,
        },
        StateCase {
            case: "a target whose modification has not settled yet",
            modified: true,
            settled: false,
            state_when_deleted: IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_MODIFY_IN_PROGRESS,
        },
        StateCase {
            case: "a target whose modification the clock has settled",
            modified: true,
            settled: true,
            state_when_deleted: IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_SYNC_COMPLETE,
        },
    ]
}

/// A delete is served from every non-delete state a target can stand in: it answers the stored
/// record in `delete-in-progress` with the configuration that record carries, the describe
/// reports that same state, the prefix list is freed, and the clock lands the target in
/// `delete-complete` rather than in the state the superseded move was heading for.
#[tokio::test]
async fn a_target_is_deleted_from_every_state_it_can_stand_in() {
    let (router, _engine) = emulator();
    let ipam_id = create_ipam("the IPAM the resolver belongs to", &router).await;
    let resolver_id = create_resolver("the resolver the targets belong to", &router, &ipam_id).await;

    for (index, row) in state_cases().iter().enumerate() {
        let case = row.case;
        let prefix_list_id =
            create_prefix_list(case, &router, &format!("deleted-from-state-{index}")).await;
        let target_id = create_target(case, &router, &resolver_id, &prefix_list_id).await;

        if row.modified {
            let _ = ok(
                case,
                &router,
                MODIFY_TARGET,
                &[
                    param("IpamPrefixListResolverTargetId", &target_id),
                    param("TrackLatestVersion", "false"),
                    param("DesiredVersion", FIRST_VERSION),
                ],
            )
            .await;
        }
        if row.settled {
            await_state(case, &router, &target_id, row.state_when_deleted).await;
        }

        // The state the delete really arrives in, asserted rather than assumed.
        let standing = described_state(case, &router, &target_id).await;
        assert_eq!(
            standing, row.state_when_deleted,
            "case {case:?}: expected the target to stand in {:?} when the delete arrives, got \
             {standing:?}",
            row.state_when_deleted
        );

        let body = ok(
            case,
            &router,
            DELETE_TARGET,
            &[param("IpamPrefixListResolverTargetId", &target_id)],
        )
        .await;
        assert_eq!(
            element(&body, "ipamPrefixListResolverTargetId").as_deref(),
            Some(target_id.as_str()),
            "case {case:?}: the delete must answer the target it deleted, got {body}"
        );
        assert_eq!(
            element(&body, "state").as_deref(),
            Some(IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_DELETE_IN_PROGRESS),
            "case {case:?}: expected the delete to answer \
             {IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_DELETE_IN_PROGRESS}, got {body}"
        );
        // The answer is the STORED record: a modified target carries the configuration the
        // modification left on it, not the one its creation gave it.
        let expected_tracking = if row.modified { "false" } else { "true" };
        assert_eq!(
            element(&body, "trackLatestVersion").as_deref(),
            Some(expected_tracking),
            "case {case:?}: expected the delete to answer trackLatestVersion \
             {expected_tracking:?}, got {body}"
        );
        assert_eq!(
            element(&body, "desiredVersion").as_deref(),
            if row.modified {
                Some(FIRST_VERSION)
            } else {
                None
            },
            "case {case:?}: expected the delete to answer the desired version the target holds, \
             got {body}"
        );
        assert_eq!(
            element(&body, "prefixListId").as_deref(),
            Some(prefix_list_id.as_str()),
            "case {case:?}: the delete must answer the prefix list the target synchronized, got \
             {body}"
        );

        // The round trip: the describe reports the deletion this call wrote.
        let reported = described_state(case, &router, &target_id).await;
        assert_eq!(
            reported, IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_DELETE_IN_PROGRESS,
            "case {case:?}: expected the describe to report the delete under way, got {reported:?}"
        );

        // "This removes the association between the resolver and the managed prefix list": the
        // list names no target any more and reports its synchronization as off.
        let (associated, sync_enabled) =
            prefix_list_association(case, &router, &prefix_list_id).await;
        assert_eq!(
            associated, None,
            "case {case:?}: expected the prefix list to name no target after the delete, got \
             {associated:?}"
        );
        assert_eq!(
            sync_enabled.as_deref(),
            Some("false"),
            "case {case:?}: expected the freed prefix list to report synchronization off, got \
             {sync_enabled:?}"
        );

        // The move the clock still owed this target is superseded: what it lands in is the
        // delete's terminal state, never the one its creation or its modification was heading
        // for.
        await_state(
            case,
            &router,
            &target_id,
            IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_DELETE_COMPLETE,
        )
        .await;

        // And a delete of a target that is already GONE is refused for the state it is in, the
        // same way one of a target still on its way out is.
        let (status, refused) = invoke(
            &router,
            DELETE_TARGET,
            &[param("IpamPrefixListResolverTargetId", &target_id)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 from a delete of a settled deletion, got {status} \
             with body {refused}"
        );
        assert_eq!(
            error_code(&refused),
            INCORRECT_STATE,
            "case {case:?}: expected {INCORRECT_STATE}, got {refused}"
        );
        assert!(
            error_message(&refused)
                .contains(IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_DELETE_COMPLETE),
            "case {case:?}: the refusal must name the state the target is in, got {:?}",
            error_message(&refused)
        );
    }
}

/// A delete names ONE target: the other targets of the same resolver keep the state they stood
/// in and keep the prefix lists they are the association of, whichever of them is deleted.
#[tokio::test]
async fn deleting_one_target_leaves_the_resolver_s_other_targets_alone() {
    let (router, _engine) = emulator();
    let ipam_id = create_ipam("the IPAM", &router).await;
    let resolver_id = create_resolver("the resolver with several targets", &router, &ipam_id).await;

    // Three targets of one resolver, each over a prefix list of its own, every one of them
    // settled so the state a sibling keeps is a state and not a race.
    let mut targets: Vec<(String, String)> = Vec::new();
    for index in 0..3 {
        let case = "one of the resolver's targets";
        let prefix_list_id = create_prefix_list(case, &router, &format!("sibling-{index}")).await;
        let target_id = create_target(case, &router, &resolver_id, &prefix_list_id).await;
        await_state(
            case,
            &router,
            &target_id,
            IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_COMPLETE,
        )
        .await;
        targets.push((target_id, prefix_list_id));
    }

    // Deleted in the middle first, then at the ends, so the target a delete names is not the
    // same position in the store each time.
    let mut live: Vec<usize> = (0..targets.len()).collect();
    for deleted in [1usize, 0, 2] {
        let (target_id, prefix_list_id) = targets[deleted].clone();
        let case = format!("the target at position {deleted}");
        let _ = ok(
            &case,
            &router,
            DELETE_TARGET,
            &[param("IpamPrefixListResolverTargetId", &target_id)],
        )
        .await;
        live.retain(|position| *position != deleted);

        // Every target the delete did not name stands exactly where it stood, and still holds
        // the prefix list it is the association of.
        for position in &live {
            let (other_id, other_list) = &targets[*position];
            let state = described_state(&case, &router, other_id).await;
            assert_eq!(
                state, IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_COMPLETE,
                "case {case:?}: expected the sibling {other_id} to stay \
                 {IPAM_PREFIX_LIST_RESOLVER_TARGET_STATE_CREATE_COMPLETE}, got {state:?}"
            );
            let (associated, sync_enabled) =
                prefix_list_association(&case, &router, other_list).await;
            assert_eq!(
                associated.as_deref(),
                Some(other_id.as_str()),
                "case {case:?}: expected the sibling's prefix list to keep naming it, got \
                 {associated:?}"
            );
            assert_eq!(
                sync_enabled.as_deref(),
                Some("true"),
                "case {case:?}: expected the sibling's prefix list to keep synchronizing, got \
                 {sync_enabled:?}"
            );
        }

        // The deleted one's own list is the only association given back.
        let (associated, _) = prefix_list_association(&case, &router, &prefix_list_id).await;
        assert_eq!(
            associated, None,
            "case {case:?}: expected the deleted target's prefix list to be freed, got \
             {associated:?}"
        );
    }
}
