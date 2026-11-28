// SPDX-License-Identifier: CC0-1.0

//! What `RegisterPatchBaselineForPatchGroup` SAYS when the patch group already has a
//! baseline for the operating system the register names.
//!
//! RULE under test: a register that would give a patch group a SECOND, different baseline of
//! an operating system it already has one for is refused HTTP 400 `AlreadyExistsException`
//! ("Error returned if an attempt is made to register a patch group with a patch baseline
//! that is already registered with a different patch baseline",
//! `smithy_query(query="shape", shape="AlreadyExistsException")`) whose message is
//! "Patch Group <patch group> already has a baseline registered for OperatingSystem
//! <operating system>." — fixed text around two variable parts: the `PatchGroup` the request
//! named, and the operating system of the baseline the group already holds, which is the
//! registration slot the register found occupied. Nothing is written: the group keeps the
//! baseline it held.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — and the mapping that
//! survives the refusal is read back through `GetPatchBaselineForPatchGroup`, so what is
//! pinned is what the emulator persisted.
//!
//! The rows differ along what the rule generalises over: the operating system whose slot is
//! occupied (three values of the modelled `OperatingSystem` enum,
//! `smithy_query(query="shape", shape="OperatingSystem")`, including one the issue did not
//! cite) and the spelling of the patch group (a plain name, a name carrying spaces, and one
//! carrying the separators and symbols `PatchGroup`'s own pattern admits).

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

/// One row: the operating system whose slot the group occupies, and how the group is spelled.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    /// A value of the modelled `OperatingSystem` enum.
    operating_system: &'static str,
    /// The `PatchGroup` the register names, as the refusal has to quote it.
    patch_group: &'static str,
}

/// The rows, one per `(operating system, group spelling)` pair.
fn rows() -> Vec<Case> {
    vec![
        Case {
            case: "the Amazon Linux 2 slot of a plain group",
            operating_system: "AMAZON_LINUX_2",
            patch_group: "production",
        },
        Case {
            case: "the Windows slot of a group whose name carries spaces",
            operating_system: "WINDOWS",
            patch_group: "staging fleet two",
        },
        // An operating system the issue did not cite, with a group carrying the separators
        // and symbols `PatchGroup`'s pattern admits.
        Case {
            case: "the Ubuntu slot of a group spelled with separators and symbols",
            operating_system: "UBUNTU",
            patch_group: "fleet.one/edge:eu+west-1_group@team=a",
        },
    ]
}

/// RULE: the refusal is 400 `AlreadyExistsException` worded as AWS words it, over the group
/// the request named and the operating system whose slot is occupied — and it persists
/// nothing.
#[tokio::test]
async fn a_second_baseline_of_an_occupied_operating_system_is_refused_in_awss_words() {
    let router = router();
    for row in rows() {
        let case = row.case;
        let held = baseline(
            &router,
            case,
            &format!("Held.{}", row.operating_system),
            row.operating_system,
        )
        .await;
        let rival = baseline(
            &router,
            case,
            &format!("Rival.{}", row.operating_system),
            row.operating_system,
        )
        .await;
        let (status, registered) = register(&router, &held, row.patch_group).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first register must be served, got {status} with {registered}"
        );

        // Registering the baseline the group already holds is the state the call asks for.
        let (status, repeated) = register(&router, &held, row.patch_group).await;
        assert_eq!(
            status, 200,
            "case {case:?}: re-registering the baseline the group holds must be served, got \
             {status} with {repeated}"
        );

        // A DIFFERENT baseline of that operating system is the refusal under test.
        let (status, refused) = register(&router, &rival, row.patch_group).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "AlreadyExistsException"),
            "case {case:?}: expected 400 AlreadyExistsException, got {status} with {refused}"
        );
        let expected = format!(
            "Patch Group {} already has a baseline registered for OperatingSystem {}.",
            row.patch_group, row.operating_system
        );
        let reported = error_message(&refused);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the message {expected:?}, got {reported:?}"
        );
        // The sentence carries no baseline id at all: the slot is named by its operating
        // system, not by what occupies it.
        for named in [&held, &rival] {
            assert!(
                !reported.contains(named.as_str()),
                "case {case:?}: expected the refusal to name no baseline id, and it named \
                 {named}: {reported:?}"
            );
        }

        // The refusal persisted nothing: the group still holds the baseline it held.
        let held_now =
            baseline_of_group(&router, case, row.patch_group, row.operating_system).await;
        assert_eq!(
            held_now, held,
            "case {case:?}: expected the refused register to leave {held} in place, got \
             {held_now}"
        );
    }
}
