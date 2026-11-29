// SPDX-License-Identifier: CC0-1.0

//! WHICH registration slot `RegisterPatchBaselineForPatchGroup` names when it refuses, for a
//! patch group that holds a baseline for SEVERAL operating systems.
//!
//! RULE under test: a register that would give a patch group a second, different baseline of
//! an operating system it already holds one for is refused HTTP 400 `AlreadyExistsException`
//! ("Error returned if an attempt is made to register a patch group with a patch baseline
//! that is already registered with a different patch baseline",
//! `smithy_query(query="shape", shape="AlreadyExistsException")`) whose message is
//! "Patch Group <patch group> already has a baseline registered for OperatingSystem
//! <operating system>." — the group taken from the request and the operating system taken
//! from the registration the request's own baseline collides with, which is the operating
//! system that baseline applies to and not any other slot the group occupies, with no
//! baseline id in the sentence. The refusal persists nothing, so taking the colliding
//! registration away frees exactly that slot and the once-refused register is then served.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — and every slot is read
//! back through `GetPatchBaselineForPatchGroup`, so what is pinned is what the emulator
//! persisted.
//!
//! The rows differ along what the rule generalises over: the PAIR of operating systems the
//! group holds a baseline for (values of the modelled `OperatingSystem` enum,
//! `smithy_query(query="shape", shape="OperatingSystem")`, none of them the one the issue
//! cited) and the spelling of the patch group.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, error_message, router};

/// A patch this suite's baselines approve by name, so a create needs no per-operating-system
/// approval rule to approve something ("Approved Patches and Approval Rule, at least one
/// must be non empty").
const APPROVED_PATCH: &str = "KB4012212";

/// Create a baseline of `operating_system` named `name`, as the id its create minted.
async fn baseline(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    operating_system: &str,
) -> String {
    let (status, created) = call(
        router,
        "CreatePatchBaseline",
        &json!({
            "Name": name,
            "OperatingSystem": operating_system,
            "ApprovedPatches": [APPROVED_PATCH],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePatchBaseline must be served, got {status} with {created}"
    );
    created["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a create reports a BaselineId, got {created}"))
        .to_string()
}

/// Register the baseline `baseline_id` names for `patch_group`.
async fn register(
    router: &MultiServiceRouter,
    baseline_id: &str,
    patch_group: &str,
) -> (u16, Value) {
    call(
        router,
        "RegisterPatchBaselineForPatchGroup",
        &json!({ "BaselineId": baseline_id, "PatchGroup": patch_group }),
    )
    .await
}

/// Register the baseline `baseline_id` names for `patch_group`, asserting it was served.
async fn register_ok(
    router: &MultiServiceRouter,
    case: &str,
    baseline_id: &str,
    patch_group: &str,
) {
    let (status, served) = register(router, baseline_id, patch_group).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the register of {baseline_id} for {patch_group:?} must be served, got \
         {status} with {served}"
    );
}

/// Take the pairing between `baseline_id` and `patch_group` away, asserting it was served.
async fn deregister_ok(
    router: &MultiServiceRouter,
    case: &str,
    baseline_id: &str,
    patch_group: &str,
) {
    let (status, served) = call(
        router,
        "DeregisterPatchBaselineForPatchGroup",
        &json!({ "BaselineId": baseline_id, "PatchGroup": patch_group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the deregister of {baseline_id} from {patch_group:?} must be served, got \
         {status} with {served}"
    );
}

/// The `BaselineId` `GetPatchBaselineForPatchGroup` reports for the pair.
async fn baseline_of_group(
    router: &MultiServiceRouter,
    case: &str,
    patch_group: &str,
    operating_system: &str,
) -> String {
    let (status, reported) = call(
        router,
        "GetPatchBaselineForPatchGroup",
        &json!({ "PatchGroup": patch_group, "OperatingSystem": operating_system }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPatchBaselineForPatchGroup must be served, got {status} with \
         {reported}"
    );
    reported["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a read reports a BaselineId, got {reported}"))
        .to_string()
}

/// The sentence this service's refusal has to be, over the two values it names.
fn expected_message(patch_group: &str, operating_system: &str) -> String {
    format!(
        "Patch Group {patch_group} already has a baseline registered for OperatingSystem \
         {operating_system}."
    )
}

/// One row: the two operating-system slots the group occupies, and how the group is spelled.
/// Neither operating system's name is a substring of the other's, so a row can assert that
/// the sentence names the colliding slot and NOT the other one.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    /// The operating system of the baseline the refused register names: the colliding slot.
    collides_with: &'static str,
    /// Another operating system the same group holds a baseline for.
    other_slot: &'static str,
    /// The `PatchGroup` the register names, as the refusal has to quote it.
    patch_group: &'static str,
}

/// The rows, one per `(colliding slot, other slot, group spelling)` triple.
fn rows() -> Vec<Case> {
    vec![
        Case {
            case: "a group holding Windows and Ubuntu baselines, colliding on Windows",
            collides_with: "WINDOWS",
            other_slot: "UBUNTU",
            patch_group: "mixed fleet one",
        },
        Case {
            case: "a group holding CentOS and SUSE baselines, colliding on CentOS",
            collides_with: "CENTOS",
            other_slot: "SUSE",
            patch_group: "fleet.two/edge:eu+west-1_group@team=a",
        },
        Case {
            case: "a group holding Debian and Rocky Linux baselines, colliding on Rocky Linux",
            collides_with: "ROCKY_LINUX",
            other_slot: "DEBIAN",
            patch_group: "r",
        },
    ]
}

/// RULE: the refusal names the operating system of the registration the request's own baseline
/// collides with — not another slot the same group occupies — and persists nothing.
#[tokio::test]
async fn the_refusal_names_the_operating_system_slot_the_register_found_occupied() {
    let router = router();
    for row in rows() {
        let case = row.case;
        let held = baseline(
            &router,
            case,
            &format!("Held.{}", row.collides_with),
            row.collides_with,
        )
        .await;
        let other = baseline(
            &router,
            case,
            &format!("Other.{}", row.other_slot),
            row.other_slot,
        )
        .await;
        let rival = baseline(
            &router,
            case,
            &format!("Rival.{}", row.collides_with),
            row.collides_with,
        )
        .await;

        // The group holds a baseline for each of two operating systems: two slots, no conflict.
        register_ok(&router, case, &held, row.patch_group).await;
        register_ok(&router, case, &other, row.patch_group).await;

        // A second baseline of ONE of those operating systems is the refusal under test.
        let (status, refused) = register(&router, &rival, row.patch_group).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "AlreadyExistsException"),
            "case {case:?}: expected 400 AlreadyExistsException, got {status} with {refused}"
        );
        let reported = error_message(&refused);
        let expected = expected_message(row.patch_group, row.collides_with);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the message {expected:?}, got {reported:?}"
        );
        // The sentence names the colliding slot only, and no baseline id at all.
        assert!(
            !reported.contains(row.other_slot),
            "case {case:?}: expected the refusal to name only the {} slot, and it named {}: \
             {reported:?}",
            row.collides_with,
            row.other_slot
        );
        for named in [&held, &other, &rival] {
            assert!(
                !reported.contains(named.as_str()),
                "case {case:?}: expected the refusal to name no baseline id, and it named \
                 {named}: {reported:?}"
            );
        }

        // Nothing was written: both slots hold what they held.
        for (operating_system, expected_baseline) in
            [(row.collides_with, &held), (row.other_slot, &other)]
        {
            let standing = baseline_of_group(&router, case, row.patch_group, operating_system).await;
            assert_eq!(
                &standing, expected_baseline,
                "case {case:?}: expected the {operating_system} slot to still hold \
                 {expected_baseline}, got {standing}"
            );
        }

        // Taking the colliding registration away frees exactly that slot, so the once-refused
        // register is served and the other slot is untouched.
        deregister_ok(&router, case, &held, row.patch_group).await;
        register_ok(&router, case, &rival, row.patch_group).await;
        for (operating_system, expected_baseline) in
            [(row.collides_with, &rival), (row.other_slot, &other)]
        {
            let standing = baseline_of_group(&router, case, row.patch_group, operating_system).await;
            assert_eq!(
                &standing, expected_baseline,
                "case {case:?}: expected the {operating_system} slot to hold \
                 {expected_baseline}, got {standing}"
            );
        }
    }
}
