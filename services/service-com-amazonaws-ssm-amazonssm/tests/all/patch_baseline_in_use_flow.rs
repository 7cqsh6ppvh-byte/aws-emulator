// SPDX-License-Identifier: CC0-1.0

//! The leg of a patch-baseline flow where the delete is REFUSED because a patch group is
//! still registered with the baseline, read through the wire a client reads it on:
//! `AmazonSSM.DeletePatchBaseline` over `awsJson1_1`, dispatched by the multi-service router
//! through the shared harness in `all/parameter_store.rs`.
//!
//! RULE under test: a delete refused with the operation's modelled in-use error is a REFUSAL
//! and not a partial delete — it carries that error's fixed sentence with the referencing
//! record's own name taken from this endpoint's state, it leaves every reader of the resource
//! and of the reference reporting exactly what it reported before, it answers the same way
//! however often it is repeated, and it is scoped to the endpoint the request was signed for;
//! once the reference is taken away the delete goes through and the resource is absent from
//! every reader. For a patch baseline the refusal is `ResourceInUseException` (HTTP 400,
//! "Error returned if an attempt is made to delete a patch baseline that is registered for a
//! patch group") naming the patch group, and the terminal read is `DoesNotExistException`.
//!
//! Where `all/patch_baseline_in_use_refusal.rs` spans the forms of the group the refusal
//! names, the rows here span what the invariants generalise over: which members the create
//! supplied, the operating system the baseline applies to, which spelling the delete names
//! the baseline by, how many times the refused delete is repeated, and which Region holds the
//! registration.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call_in_region, error_code, error_message, router, REGION};
use crate::patch_baseline_deletion::{
    assert_absent, baseline_arn, create_ok, delete_ok, get, patch_rule, APPROVED_PATCH,
    OTHER_REGION,
};

/// The wire error code a delete of a baseline a group still holds answers with
/// (`smithy_query(query="operation", operation="DeletePatchBaseline")`:
/// `ResourceInUseException`, client, HTTP 400).
const IN_USE_CODE: &str = "ResourceInUseException";

/// The fixed text of that refusal, before the patch group the registration is held under.
/// Spelled out here rather than read from the crate, so the wording itself is what the
/// assertions check.
const IN_USE_PREFIX: &str = "PatchBaseline to be deleted is used for Patch Group: ";

/// `RegisterPatchBaselineForPatchGroup` at `region`'s endpoint, asserting it succeeded.
async fn register(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    baseline_id: &str,
    group: &str,
) {
    let (status, response) = call_in_region(
        router,
        region,
        "RegisterPatchBaselineForPatchGroup",
        &json!({ "BaselineId": baseline_id, "PatchGroup": group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the register of {group:?} must succeed, got {status} with {response}"
    );
}

/// `DeregisterPatchBaselineForPatchGroup` at `region`'s endpoint, asserting it succeeded.
async fn deregister(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    baseline_id: &str,
    group: &str,
) {
    let (status, response) = call_in_region(
        router,
        region,
        "DeregisterPatchBaselineForPatchGroup",
        &json!({ "BaselineId": baseline_id, "PatchGroup": group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the deregister of {group:?} must succeed, got {status} with {response}"
    );
}

/// `DeletePatchBaseline` at `region`'s endpoint, naming the baseline by `named`.
async fn delete(router: &MultiServiceRouter, region: &str, named: &str) -> (u16, Value) {
    call_in_region(
        router,
        region,
        "DeletePatchBaseline",
        &json!({ "BaselineId": named }),
    )
    .await
}

/// Assert that a delete of `named` at `region` is refused because `group` holds the baseline:
/// the modelled status, the wire code and the whole sentence the refusal carries.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    named: &str,
    group: &str,
) {
    let (status, response) = delete(router, region, named).await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, IN_USE_CODE),
        "case {case:?}: expected the delete of {named:?} to be refused with {IN_USE_CODE}, got \
         {status} with {response}"
    );
    assert_eq!(
        error_message(&response),
        format!("{IN_USE_PREFIX}{group}"),
        "case {case:?}: expected the refusal to name the group holding the baseline, got \
         {response}"
    );
}

/// The `BaselineId` `GetPatchBaselineForPatchGroup` reports for `group` and
/// `operating_system` at `region`. The pairing a register writes is per operating system, so
/// the read names the one the baseline applies to.
async fn baseline_in_force(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    group: &str,
    operating_system: &str,
) -> String {
    let (status, response) = call_in_region(
        router,
        region,
        "GetPatchBaselineForPatchGroup",
        &json!({ "PatchGroup": group, "OperatingSystem": operating_system }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPatchBaselineForPatchGroup {group:?} must succeed, got {status} with \
         {response}"
    );
    response["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the read reports a BaselineId, got {response}"))
        .to_string()
}

/// The baselines `DescribePatchGroups` reports `group` registered with at `region`, as the
/// `BaselineId` of each mapping the listing holds for it.
async fn listed_registrations(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    group: &str,
) -> Vec<String> {
    let (status, response) = call_in_region(router, region, "DescribePatchGroups", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribePatchGroups must succeed, got {status} with {response}"
    );
    response["Mappings"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: a listing reports Mappings, got {response}"))
        .iter()
        .filter(|mapping| mapping["PatchGroup"].as_str() == Some(group))
        .map(|mapping| {
            mapping["BaselineIdentity"]["BaselineId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// One row: the create body, the group registered with the baseline, whether the delete names
/// the baseline by its full ARN, and how many times the refused delete is repeated.
struct Row {
    case: &'static str,
    group: &'static str,
    body: Value,
    /// The operating system the created baseline applies to — the slot the registration
    /// occupies, and what a read of the group has to name to reach it. A create that names
    /// none takes this service's own default of `WINDOWS`.
    operating_system: &'static str,
    by_arn: bool,
    attempts: usize,
}

/// A refused delete changes nothing: every reader of the baseline and of the registration
/// reports what it reported before, however often the delete is repeated — and once the group
/// lets go the delete goes through and the baseline is absent from the readers that model its
/// absence.
#[tokio::test]
async fn a_refused_delete_leaves_the_baseline_and_its_registration_exactly_as_they_were() {
    let router = router();

    let rows = [
        Row {
            // The shape of the recorded flow's create: approval rules rather than a list of
            // approved patches.
            case: "a linux baseline created with approval rules",
            group: "probe-ssm-patch-group-7c41da90",
            body: json!({
                "Name": "InUseFlow.ApprovalRules",
                "OperatingSystem": "AMAZON_LINUX_2",
                "ApprovalRules": { "PatchRules": [patch_rule("Security")] },
            }),
            operating_system: "AMAZON_LINUX_2",
            by_arn: false,
            attempts: 1,
        },
        Row {
            case: "a windows baseline deleted by its full ARN, refused three times over",
            group: "windows fleet",
            body: json!({
                "Name": "InUseFlow.ByArn",
                "OperatingSystem": "WINDOWS",
                "ApprovedPatches": [APPROVED_PATCH],
                "Description": "the baseline a group holds",
            }),
            operating_system: "WINDOWS",
            by_arn: true,
            attempts: 3,
        },
        Row {
            case: "a baseline whose create named no operating system",
            group: "fleet/eu.west-1:patching_2026",
            body: json!({
                "Name": "InUseFlow.DefaultedOs",
                "ApprovedPatches": [APPROVED_PATCH],
            }),
            operating_system: "WINDOWS",
            by_arn: false,
            attempts: 2,
        },
    ];

    for row in rows {
        let case = row.case;
        let baseline_id = create_ok(&router, case, REGION, &row.body).await;
        register(&router, case, REGION, &baseline_id, row.group).await;

        let named = if row.by_arn {
            baseline_arn(REGION, &baseline_id)
        } else {
            baseline_id.clone()
        };

        // What every reader says BEFORE the refused delete.
        let (status, before) = get(&router, REGION, &baseline_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the registered baseline must be readable, got {status} with {before}"
        );
        let in_force =
            baseline_in_force(&router, case, REGION, row.group, row.operating_system).await;
        assert_eq!(
            in_force, baseline_id,
            "case {case:?}: the group must be patched against the baseline it registered, got \
             {in_force:?}"
        );

        for attempt in 1..=row.attempts {
            assert_refused(&router, case, REGION, &named, row.group).await;

            // The baseline the refusal defended is reported exactly as before.
            let (status, after) = get(&router, REGION, &baseline_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: attempt {attempt}: the baseline must stay readable, got {status} \
                 with {after}"
            );
            assert_eq!(
                after, before,
                "case {case:?}: attempt {attempt}: the refused delete must change nothing about \
                 the baseline, got {after}"
            );

            // So is the registration that blocked it: the group is still patched against the
            // baseline, and the listing of registrations still reports the pairing.
            let in_force =
                baseline_in_force(&router, case, REGION, row.group, row.operating_system).await;
            assert_eq!(
                in_force, baseline_id,
                "case {case:?}: attempt {attempt}: the registration must survive the refusal, \
                 got {in_force:?}"
            );
            let listed = listed_registrations(&router, case, REGION, row.group).await;
            assert_eq!(
                listed,
                vec![baseline_id.clone()],
                "case {case:?}: attempt {attempt}: expected the listing to still hold the \
                 registration, got {listed:?}"
            );
        }

        // Once the registration is taken away nothing holds the baseline: the delete goes
        // through, reporting the baseline's own id whichever spelling named it, and the
        // readers that model an absent baseline report it absent.
        deregister(&router, case, REGION, &baseline_id, row.group).await;
        let reported = delete_ok(&router, case, REGION, &named).await;
        assert_eq!(
            reported, baseline_id,
            "case {case:?}: a delete reports the id of the baseline it removed, got {reported:?}"
        );
        assert_absent(&router, case, REGION, &baseline_id).await;
        let listed = listed_registrations(&router, case, REGION, row.group).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected no registration of {:?} to remain, got {listed:?}",
            row.group
        );
    }
}

/// A baseline is in use through the registrations of the endpoint the delete was signed for
/// and no other's: a group of another Region holding a baseline there blocks the delete there
/// and leaves the delete at this endpoint untouched, even when both endpoints hold a baseline
/// of the same name registered with the same group name.
#[tokio::test]
async fn only_the_endpoints_own_registrations_hold_a_baseline() {
    let router = router();
    let case = "one group name registered at another Region's endpoint";
    let group = "cross-region-fleet";

    let body = json!({
        "Name": "InUseFlow.RegionScoped",
        "OperatingSystem": "WINDOWS",
        "ApprovedPatches": [APPROVED_PATCH],
    });
    let here = create_ok(&router, case, REGION, &body).await;
    let there = create_ok(&router, case, OTHER_REGION, &body).await;
    register(&router, case, OTHER_REGION, &there, group).await;

    // Nothing at this endpoint holds its baseline, so the delete is not refused here.
    let reported = delete_ok(&router, case, REGION, &here).await;
    assert_eq!(
        reported, here,
        "case {case:?}: the delete at this endpoint reports the id it removed, got {reported:?}"
    );
    assert_absent(&router, case, REGION, &here).await;

    // The registration of the other endpoint is untouched by that delete, and still holds the
    // baseline it names there.
    let in_force = baseline_in_force(&router, case, OTHER_REGION, group, "WINDOWS").await;
    assert_eq!(
        in_force, there,
        "case {case:?}: the other endpoint's registration must survive, got {in_force:?}"
    );
    assert_refused(&router, case, OTHER_REGION, &there, group).await;

    deregister(&router, case, OTHER_REGION, &there, group).await;
    let reported = delete_ok(&router, case, OTHER_REGION, &there).await;
    assert_eq!(
        reported, there,
        "case {case:?}: the delete at the other endpoint reports the id it removed, got \
         {reported:?}"
    );
    assert_absent(&router, case, OTHER_REGION, &there).await;
}
