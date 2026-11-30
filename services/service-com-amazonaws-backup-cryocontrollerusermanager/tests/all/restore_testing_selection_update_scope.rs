// SPDX-License-Identifier: CC0-1.0

//! `UpdateRestoreTestingSelection` as the write of ONE stored record: which
//! record the pair in its path addresses, and what every projection of that
//! record reports afterwards.
//!
//! The rules under test:
//!
//! * an update addresses exactly the (`RestoreTestingPlanName`,
//!   `RestoreTestingSelectionName`) pair its path names — both are `httpLabel`
//!   members of the input (`smithy_query` operation
//!   `UpdateRestoreTestingSelection`) — so it rewrites that one stored selection
//!   and every other selection the account holds, a same-named selection of
//!   another plan included, keeps exactly what its own write stored;
//! * the rewritten record is ONE record, so the pair's own read
//!   (`GetRestoreTestingSelection`) and the plan's listing
//!   (`ListRestoreTestingSelections`) agree on every member the list projection
//!   declares (`smithy_query` shape `RestoreTestingSelectionForList`:
//!   `CreationTime`, `IamRoleArn`, `ProtectedResourceType`,
//!   `RestoreTestingPlanName`, `RestoreTestingSelectionName`,
//!   `ValidationWindowHours`);
//! * the operation is `@idempotent` (the same `smithy_query`), so repeating one
//!   body leaves the same stored selection: the identifiers and creation instant
//!   it reports and the record a read reports do not move with the repeat.
//!
//! Every case drives real HTTP through the router; the harness is the shared one
//! in `vault_and_backup_job.rs` and the selection helpers are the ones
//! `restore_testing_selection.rs` exposes to this test binary.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::restore_testing_selection::{
    completed_conditions, completed_overrides, completed_scope, create_body, create_selection,
    get_selection, protected_resource_arn, read_selection, role_arn, stored_plan,
};
use crate::vault_and_backup_job::{call, error_code, router, string_at};

/// The modelled default of `ValidationWindowHours`, which is also the floor of
/// its documented range ("Accepted value is an integer between 0 and 168"), so a
/// response the protocol lets omit the member still states that window and a
/// body carrying it states no new one.
const DEFAULT_VALIDATION_WINDOW_HOURS: i64 = 0;

/// The ceiling of that documented range, used as the window one row restates.
const MAX_VALIDATION_WINDOW_HOURS: i64 = 168;

/// The two plans every case stores, so a write addressed to one plan's selection
/// is checked against the same selection name under the other.
const PLANS: [&str; 2] = ["plan_update_left", "plan_update_right"];

/// The two selection names every plan holds: one spelled the same under both
/// plans, one standing beside it.
const SELECTIONS: [&str; 2] = ["selection_shared", "selection_sibling"];

/// `PUT /restore-testing/plans/{RestoreTestingPlanName}/selections/{RestoreTestingSelectionName}`,
/// as the model binds the update.
async fn update_selection(
    router: &MultiServiceRouter,
    plan: &str,
    name: &str,
    body: &Value,
) -> (u16, Value) {
    call(
        router,
        "PUT",
        &format!("/restore-testing/plans/{plan}/selections/{name}"),
        Some(&json!({ "RestoreTestingSelection": body }).to_string()),
    )
    .await
}

/// `GET /restore-testing/plans/{RestoreTestingPlanName}/selections`, the whole
/// result set in one page.
async fn list_selections(router: &MultiServiceRouter, plan: &str) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/restore-testing/plans/{plan}/selections"),
        None,
    )
    .await
}

/// The selection body stored under `plan` as `name`: the role and the window
/// differ per pair, so a write that reached the wrong record would be visible in
/// what the other three report.
fn baseline(plan: &str, name: &str) -> Value {
    let window = 1 + i64::try_from(
        PLANS.iter().position(|p| *p == plan).unwrap_or_default() * SELECTIONS.len()
            + SELECTIONS.iter().position(|s| *s == name).unwrap_or_default(),
    )
    .unwrap_or_default();
    json!({
        "RestoreTestingSelectionName": name,
        "IamRoleArn": role_arn(&format!("RestoreTesting_{plan}_{name}")),
        "ProtectedResourceType": "EBS",
        "ProtectedResourceArns": ["*"],
        "ValidationWindowHours": window,
    })
}

/// Store both plans and both selections under each, and answer the plan ARN each
/// create reported.
async fn stored_fixture(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let mut plan_arns = Vec::new();
    for plan in PLANS {
        plan_arns.push(stored_plan(router, plan).await);
        for name in SELECTIONS {
            let (status, created) =
                create_selection(router, plan, &create_body(baseline(plan, name))).await;
            assert_eq!(
                (status, error_code(&created).as_str()),
                (201, "<none>"),
                "case {case:?}: setup create of {plan}/{name} should succeed, got {status} \
                 {created:?}"
            );
        }
    }
    plan_arns
}

/// The validation window a body reports, whose member the response may omit when
/// it carries the modelled default.
fn reported_window(body: &Value) -> i64 {
    body.get("ValidationWindowHours")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_VALIDATION_WINDOW_HOURS)
}

/// The selection `GetRestoreTestingSelection` reports for a pair, with its
/// status asserted.
async fn stored_selection(
    router: &MultiServiceRouter,
    case: &str,
    plan: &str,
    name: &str,
) -> Value {
    let (status, read) = get_selection(router, plan, name).await;
    assert_eq!(
        (status, error_code(&read).as_str()),
        (200, "<none>"),
        "case {case:?}: expected GetRestoreTestingSelection {plan}/{name} 200, got {status} \
         {read:?}"
    );
    read_selection(&read)
}

/// The record a read must report after an update whose body states `body`: the
/// members the body states, completed exactly as a create completes them, over
/// the record that was stored before.
fn merged(stored: &Value, body: &Value) -> Value {
    let mut expected = stored.clone();
    let members: &mut Map<String, Value> = expected
        .as_object_mut()
        .expect("a read reports the selection as an object");
    if let Some(role) = body.get("IamRoleArn") {
        members.insert("IamRoleArn".to_string(), role.clone());
    }
    if let Some(arns) = body.get("ProtectedResourceArns") {
        members.insert(
            "ProtectedResourceArns".to_string(),
            completed_scope(Some(arns)),
        );
    }
    if let Some(conditions) = body.get("ProtectedResourceConditions") {
        members.insert(
            "ProtectedResourceConditions".to_string(),
            completed_conditions(Some(conditions)),
        );
    }
    if let Some(overrides) = body.get("RestoreMetadataOverrides") {
        members.insert(
            "RestoreMetadataOverrides".to_string(),
            completed_overrides(Some(overrides)),
        );
    }
    if let Some(window) = body
        .get("ValidationWindowHours")
        .and_then(Value::as_i64)
        .filter(|hours| *hours != DEFAULT_VALIDATION_WINDOW_HOURS)
    {
        members.insert("ValidationWindowHours".to_string(), json!(window));
    }
    expected
}

/// The members `RestoreTestingSelectionForList` declares, taken from whichever
/// projection of one stored selection is at hand — so a listed entry and the
/// pair's own read can be compared member for member.
fn list_projection(selection: &Value) -> Value {
    json!({
        "RestoreTestingPlanName": string_at(selection, "RestoreTestingPlanName"),
        "RestoreTestingSelectionName": string_at(selection, "RestoreTestingSelectionName"),
        "IamRoleArn": string_at(selection, "IamRoleArn"),
        "ProtectedResourceType": string_at(selection, "ProtectedResourceType"),
        "ValidationWindowHours": reported_window(selection),
        "CreationTime": selection.get("CreationTime").cloned().unwrap_or(Value::Null),
    })
}

/// What a plan's listing reports, as the list projection of each entry in the
/// order the page lists them.
async fn listed_projections(
    router: &MultiServiceRouter,
    case: &str,
    plan: &str,
) -> Vec<Value> {
    let (status, listed) = list_selections(router, plan).await;
    assert_eq!(
        (status, error_code(&listed).as_str()),
        (200, "<none>"),
        "case {case:?}: expected ListRestoreTestingSelections {plan} 200, got {status} {listed:?}"
    );
    listed
        .get("RestoreTestingSelections")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(list_projection)
        .collect()
}

/// An update rewrites the ONE selection the pair in its path names, and every
/// other selection the account holds is left exactly as it was — including the
/// same selection name under another plan.
///
/// The rows differ along what the rule generalises over: which plan the
/// addressed pair belongs to (the first, the second), whether the name it
/// carries is one both plans hold or the one beside it, and which members the
/// body states (the role, the window at the ceiling of its documented range, a
/// scope of specific ARNs, an overrides map, every updatable member at once).
#[tokio::test]
async fn an_update_rewrites_only_the_pair_its_path_names() {
    let cases: Vec<(&str, &str, &str, Value)> = vec![
        (
            "the shared name under the first plan, the role restated",
            PLANS[0],
            SELECTIONS[0],
            json!({ "IamRoleArn": role_arn("RestoreTestingRotated") }),
        ),
        (
            "the shared name under the second plan, the window at its ceiling",
            PLANS[1],
            SELECTIONS[0],
            json!({ "ValidationWindowHours": MAX_VALIDATION_WINDOW_HOURS }),
        ),
        (
            "the sibling under the first plan, the scope narrowed to specific ARNs",
            PLANS[0],
            SELECTIONS[1],
            json!({
                "ProtectedResourceArns": [
                    protected_resource_arn(11),
                    protected_resource_arn(12),
                ],
            }),
        ),
        (
            "the sibling under the second plan, the overrides stated",
            PLANS[1],
            SELECTIONS[1],
            json!({ "RestoreMetadataOverrides": { "instanceType": "m5.large" } }),
        ),
        (
            "the shared name under the second plan, every updatable member at once",
            PLANS[1],
            SELECTIONS[0],
            json!({
                "IamRoleArn": role_arn("RestoreTestingEverything"),
                "ProtectedResourceArns": ["*"],
                "ProtectedResourceConditions": {
                    "StringEquals": [{ "Key": "team", "Value": "restore" }],
                },
                "RestoreMetadataOverrides": { "subnetId": "subnet-0123456789abcdef0" },
                "ValidationWindowHours": 24,
            }),
        ),
    ];

    for (case, target_plan, target_name, body) in cases {
        let router = router();
        let plan_arns = stored_fixture(&router, case).await;

        // Every pair as it stands before the write, so each one can be held to
        // what it reported then.
        let mut before: Vec<(String, String, Value)> = Vec::new();
        for plan in PLANS {
            for name in SELECTIONS {
                let stored = stored_selection(&router, case, plan, name).await;
                before.push((plan.to_string(), name.to_string(), stored));
            }
        }

        let (status, updated) = update_selection(&router, target_plan, target_name, &body).await;
        assert_eq!(
            (status, error_code(&updated).as_str()),
            (200, "<none>"),
            "case {case:?}: expected UpdateRestoreTestingSelection 200, got {status} {updated:?}"
        );
        let target_plan_arn = plan_arns[PLANS.iter().position(|p| *p == target_plan).unwrap_or(0)]
            .clone();
        let target_before = before
            .iter()
            .find(|(plan, name, _)| plan == target_plan && name == target_name)
            .map(|(_, _, stored)| stored.clone())
            .unwrap_or(Value::Null);
        assert_eq!(
            (
                string_at(&updated, "RestoreTestingPlanName"),
                string_at(&updated, "RestoreTestingPlanArn"),
                string_at(&updated, "RestoreTestingSelectionName"),
                updated.get("CreationTime").cloned(),
            ),
            (
                target_plan.to_string(),
                target_plan_arn,
                target_name.to_string(),
                target_before.get("CreationTime").cloned(),
            ),
            "case {case:?}: the update must report the addressed pair's own identifiers, got \
             {updated:?}"
        );
        assert!(
            updated.get("UpdateTime").is_some_and(Value::is_number),
            "case {case:?}: the update reports when it stored the merged body, got {updated:?}"
        );

        // Exactly one record moved: the addressed pair reports the merged body,
        // every other pair reports what it reported before the write.
        for (plan, name, stored_before) in &before {
            let expected = if plan == target_plan && name == target_name {
                merged(stored_before, &body)
            } else {
                stored_before.clone()
            };
            let stored_after = stored_selection(&router, case, plan, name).await;
            assert_eq!(
                stored_after, expected,
                "case {case:?}: {plan}/{name} must report {expected:?}, got {stored_after:?}"
            );
        }

        // One record, so the plan's listing projects the same selections the
        // pair reads do, in name order.
        for plan in PLANS {
            let mut expected = Vec::new();
            for name in SELECTIONS {
                expected.push(list_projection(
                    &stored_selection(&router, case, plan, name).await,
                ));
            }
            let listed = listed_projections(&router, case, plan).await;
            assert_eq!(
                listed, expected,
                "case {case:?}: the listing of {plan} must project the stored selections, got \
                 {listed:?}"
            );
        }
    }
}

/// The update is `@idempotent`: repeating one body leaves the same stored
/// selection, so the identifiers and the creation instant it reports, and the
/// record every later read reports, are what the first of the repeats left.
///
/// The rows differ along the body repeated: one member, a replaced collection,
/// an emptied collection, and a body stating nothing at all.
#[tokio::test]
async fn repeating_one_update_leaves_the_same_stored_selection() {
    let cases: Vec<(&str, Value)> = vec![
        (
            "the role alone",
            json!({ "IamRoleArn": role_arn("RestoreTestingRepeated") }),
        ),
        (
            "the conditions replaced beside a wildcard scope",
            json!({
                "ProtectedResourceConditions": {
                    "StringNotEquals": [{ "Key": "stage", "Value": "prod" }],
                },
            }),
        ),
        (
            "the overrides emptied",
            json!({ "RestoreMetadataOverrides": {} }),
        ),
        ("a body stating nothing at all", json!({})),
    ];

    for (case, body) in cases {
        let router = router();
        let plan = PLANS[0];
        let name = SELECTIONS[0];
        stored_plan(&router, plan).await;
        let (status, created) =
            create_selection(&router, plan, &create_body(baseline(plan, name))).await;
        assert_eq!(
            (status, error_code(&created).as_str()),
            (201, "<none>"),
            "case {case:?}: setup create should succeed, got {status} {created:?}"
        );

        let mut settled: Option<Value> = None;
        for round in 0..3 {
            let (status, updated) = update_selection(&router, plan, name, &body).await;
            assert_eq!(
                (status, error_code(&updated).as_str()),
                (200, "<none>"),
                "case {case:?} round {round}: expected UpdateRestoreTestingSelection 200, got \
                 {status} {updated:?}"
            );
            assert_eq!(
                (
                    string_at(&updated, "RestoreTestingPlanName"),
                    string_at(&updated, "RestoreTestingPlanArn"),
                    string_at(&updated, "RestoreTestingSelectionName"),
                    updated.get("CreationTime").cloned(),
                ),
                (
                    plan.to_string(),
                    string_at(&created, "RestoreTestingPlanArn"),
                    name.to_string(),
                    created.get("CreationTime").cloned(),
                ),
                "case {case:?} round {round}: a repeat must report the same identifiers, got \
                 {updated:?}"
            );

            let stored = stored_selection(&router, case, plan, name).await;
            match &settled {
                None => settled = Some(stored),
                Some(first) => assert_eq!(
                    &stored, first,
                    "case {case:?} round {round}: a repeat must leave the same stored selection, \
                     expected {first:?}, got {stored:?}"
                ),
            }
        }
    }
}
