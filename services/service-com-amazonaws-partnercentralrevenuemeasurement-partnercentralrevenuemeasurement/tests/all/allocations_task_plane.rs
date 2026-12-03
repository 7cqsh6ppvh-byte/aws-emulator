// SPDX-License-Identifier: CC0-1.0

//! The revenue-attribution ALLOCATIONS-TASK plane, driven over this service's
//! own `rpcv2Cbor` wire protocol through the same `MultiServiceRouter` the
//! production emulator dispatches with.
//!
//! The rule: `StartRevenueAttributionAllocationsTask` submits a BATCH of
//! allocation changes against one revision of a revenue attribution. A
//! submission it accepts
//!
//! * applies every change to that attribution's own allocations as one new
//!   revision, so the allocation reads report what the batch wrote;
//! * answers the task it recorded — `IN_PROGRESS`, as the model says a
//!   submission always does — and `GetRevenueAttributionAllocationsTask` reports
//!   that same task, reaching `COMPLETE` once the processing span has passed and
//!   only then reporting when it ended and the revision it was assigned;
//! * is `@idempotent`: the same `ClientToken` answers with the task it already
//!   submitted and applies nothing a second time.
//!
//! A submission it does NOT accept leaves the attribution exactly as it was: a
//! revision that is not the current one conflicts, an attribution the catalog
//! does not hold is not found, and an `UPDATE` naming an allocation it does not
//! hold is not found.
//!
//! The rows differ along what the rule generalises over: the action a change
//! carries (`CREATE` and `UPDATE`), how many changes a batch carries, and which
//! form of the identifier addresses the attribution.

use std::time::{Duration, Instant};

use service_com_amazonaws_partnercentralrevenuemeasurement_partnercentralrevenuemeasurement as prm;

use crate::prm_calls::{attribution_arn, Emulator};
use prm::ops::types::{
    CreateRevenueAttributionInput, CreateRevenueAttributionOutput,
    GetRevenueAttributionAllocationInput, GetRevenueAttributionAllocationOutput,
    GetRevenueAttributionAllocationsTaskInput, GetRevenueAttributionAllocationsTaskOutput,
    ListRevenueAttributionAllocationsInput, ListRevenueAttributionAllocationsOutput,
    RevenueShareAllocation, StartRevenueAttributionAllocationsTaskInput,
    StartRevenueAttributionAllocationsTaskOutput, CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
    GET_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
    GET_REVENUE_ATTRIBUTION_ALLOCATION_INPUT_SCHEMA,
    LIST_REVENUE_ATTRIBUTION_ALLOCATIONS_INPUT_SCHEMA,
    START_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
};

/// The catalog every call below works in.
const CATALOG: &str = "Sandbox";

/// How long a poll loop waits for the task to finish before giving up.
///
/// Far longer than the processing span the service holds, so a loaded host does
/// not decide the outcome; the loop stops as soon as the CONDITION holds.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the loop waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One allocation change, with the members a `CREATE` needs.
fn change(entity: &str, percent: &str, from: &str, until: &str) -> RevenueShareAllocation {
    RevenueShareAllocation {
        action: "CREATE".to_string(),
        entity_type: "OPPORTUNITY".to_string(),
        entity_identifier: entity.to_string(),
        customer_aws_account_id: "123456789012".to_string(),
        revenue_share_percent: percent.to_string(),
        effective_from: from.to_string(),
        effective_until: until.to_string(),
        ..Default::default()
    }
}

impl Emulator {
    /// One stored attribution, at revision 1.
    async fn attribution(&self, token: &str) -> CreateRevenueAttributionOutput {
        self.call(
            "CreateRevenueAttribution",
            CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            &CreateRevenueAttributionInput {
                catalog: CATALOG.to_string(),
                client_token: Some(token.to_string()),
                name: format!("allocated by {token}"),
                tenancy_model: "MULTI_TENANT".to_string(),
                ..Default::default()
            },
        )
        .await
        .ok("create the attribution")
    }

    /// One submission of `changes` against `revision` of `identifier`.
    async fn start_task(
        &self,
        identifier: &str,
        revision: &str,
        token: &str,
        description: Option<&str>,
        changes: Vec<RevenueShareAllocation>,
    ) -> crate::prm_calls::Answer {
        self.call(
            "StartRevenueAttributionAllocationsTask",
            START_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
            &StartRevenueAttributionAllocationsTaskInput {
                catalog: CATALOG.to_string(),
                client_token: Some(token.to_string()),
                revenue_attribution_identifier: identifier.to_string(),
                revenue_attribution_revision: revision.to_string(),
                revenue_share_allocations: changes,
                description: description.map(str::to_string),
            },
        )
        .await
    }

    /// The task `identifier`'s attribution most recently had submitted.
    async fn get_task(&self, identifier: &str) -> crate::prm_calls::Answer {
        self.call(
            "GetRevenueAttributionAllocationsTask",
            GET_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
            &GetRevenueAttributionAllocationsTaskInput {
                catalog: CATALOG.to_string(),
                revenue_attribution_identifier: identifier.to_string(),
            },
        )
        .await
    }

    /// Every allocation the attribution holds now, as `(id, percent, status)`.
    async fn allocations(&self, case: &str, identifier: &str) -> Vec<(String, String, String)> {
        let page: ListRevenueAttributionAllocationsOutput = self
            .call(
                "ListRevenueAttributionAllocations",
                LIST_REVENUE_ATTRIBUTION_ALLOCATIONS_INPUT_SCHEMA,
                &ListRevenueAttributionAllocationsInput {
                    catalog: CATALOG.to_string(),
                    revenue_attribution_identifier: identifier.to_string(),
                    ..Default::default()
                },
            )
            .await
            .ok(case);
        page.revenue_attribution_allocation_summaries
            .into_iter()
            .map(|summary| {
                (
                    summary.revenue_attribution_allocation_id,
                    summary.revenue_share_percent,
                    summary.status,
                )
            })
            .collect()
    }
}

/// A batch of `CREATE` changes is applied to the attribution and reported as one
/// task, which the clock carries from `IN_PROGRESS` to `COMPLETE`.
#[tokio::test]
async fn a_submitted_batch_writes_the_allocations_and_is_reported_as_one_task() {
    let emulator = Emulator::new();
    let created = emulator.attribution("token-batch").await;

    // Two changes in one batch, so the record count is the batch's size rather
    // than a constant.
    let submitted: StartRevenueAttributionAllocationsTaskOutput = emulator
        .start_task(
            &created.id,
            "1",
            "token-task-1",
            Some("the first batch"),
            vec![
                change("O-9183772", "10.5", "2026-01-01", "2026-01-31"),
                change("O-9183773", "25", "2026-02-01", "2026-03-31"),
            ],
        )
        .await
        .ok("submit two changes");
    assert!(
        submitted.task_id.starts_with("raatask-") && submitted.task_id.len() == 21,
        "case \"submit two changes\": expected a minted raatask- id, got {:?}",
        submitted.task_id
    );
    assert_eq!(
        (
            submitted.status.as_str(),
            submitted.catalog.as_str(),
            submitted.revenue_attribution_arn.as_str(),
            submitted.total_revenue_attribution_allocation_records,
        ),
        (
            "IN_PROGRESS",
            CATALOG,
            attribution_arn(CATALOG, &created.id).as_str(),
            2,
        ),
        "case \"submit two changes\": expected the submitted task the model declares, got \
         {submitted:?}"
    );

    // The allocations the batch wrote are observable by the allocation reads,
    // which is what makes the submission backed by state.
    let mut held = emulator.allocations("after the batch", &created.id).await;
    held.sort();
    assert_eq!(
        held.iter()
            .map(|(_, percent, status)| (percent.as_str(), status.as_str()))
            .collect::<Vec<_>>(),
        vec![("10.5", "ACTIVE"), ("25", "ACTIVE")],
        "case \"after the batch\": expected the two allocations the batch wrote, got {held:?}"
    );
    for (allocation_id, percent, _) in &held {
        let case = format!("read back {allocation_id}");
        let one: GetRevenueAttributionAllocationOutput = emulator
            .call(
                "GetRevenueAttributionAllocation",
                GET_REVENUE_ATTRIBUTION_ALLOCATION_INPUT_SCHEMA,
                &GetRevenueAttributionAllocationInput {
                    catalog: CATALOG.to_string(),
                    revenue_attribution_identifier: created.id.clone(),
                    revenue_attribution_allocation_id: allocation_id.clone(),
                    ..Default::default()
                },
            )
            .await
            .ok(&case);
        assert_eq!(
            (
                one.revenue_share_percent.as_str(),
                one.entity_type.as_str(),
                one.customer_aws_account_id.as_str(),
                one.revenue_attribution_revision.as_str(),
            ),
            (percent.as_str(), "OPPORTUNITY", "123456789012", "2"),
            "case {case:?}: expected the allocation the batch wrote at the revision it wrote, got \
             {one:?}"
        );
    }

    // The task reads back, and its status is the one the submission answered
    // until the processing span has passed.
    let reported: GetRevenueAttributionAllocationsTaskOutput =
        emulator.get_task(&created.id).await.ok("read the task");
    assert_eq!(
        (
            reported.task_id.as_str(),
            reported.status.as_str(),
            reported.total_revenue_attribution_allocation_records,
            reported.description.as_deref(),
        ),
        (
            submitted.task_id.as_str(),
            "IN_PROGRESS",
            2,
            Some("the first batch"),
        ),
        "case \"read the task\": expected the task the submission recorded, got {reported:?}"
    );
    assert!(
        reported.ended_at.is_none()
            && reported.error_detail_list.is_none()
            && reported.revenue_attribution_latest_revision.is_none(),
        "case \"read the task\": a task still in progress has not ended, nothing failed, and the \
         revision it was assigned is reported only once it is COMPLETE, got {reported:?}"
    );

    // The clock owes the transition: look again until it holds, rather than for
    // a fixed time.
    let deadline = Instant::now() + POLL_DEADLINE;
    let finished = loop {
        let answer: GetRevenueAttributionAllocationsTaskOutput =
            emulator.get_task(&created.id).await.ok("poll the task");
        if answer.status == "COMPLETE" {
            break answer;
        }
        assert!(
            Instant::now() < deadline,
            "case \"poll the task\": the task never reached COMPLETE, last status {:?}",
            answer.status
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert!(
        finished.ended_at.is_some(),
        "case \"poll the task\": a completed task reports when it ended, got {finished:?}"
    );
    assert_eq!(
        finished.revenue_attribution_latest_revision.as_deref(),
        Some("2"),
        "case \"poll the task\": a COMPLETE task reports the revision the batch was assigned, got \
         {finished:?}"
    );
    assert_eq!(
        finished.task_id, submitted.task_id,
        "case \"poll the task\": the completed task is the one that was submitted, got {:?}",
        finished.task_id
    );
    // Reading the task did not move the plane: the allocations are the ones the
    // batch wrote, and no second revision appeared.
    let after = emulator.allocations("after polling", &created.id).await;
    assert_eq!(
        after.len(),
        2,
        "case \"after polling\": reading the task must not change what a later caller sees, got \
         {after:?}"
    );
}

/// An `UPDATE` change writes a new version of an allocation the attribution
/// already holds, at a new revision, and the previous revision still reads as it
/// was.
#[tokio::test]
async fn an_update_change_writes_a_new_version_at_a_new_revision() {
    let emulator = Emulator::new();
    let created = emulator.attribution("token-update-batch").await;
    emulator
        .start_task(
            &created.id,
            "1",
            "token-task-create",
            None,
            vec![change("O-1", "10", "2026-01-01", "2026-01-31")],
        )
        .await
        .ok::<StartRevenueAttributionAllocationsTaskOutput>("the create batch");
    let held = emulator.allocations("the create batch", &created.id).await;
    let allocation_id = held
        .first()
        .map(|(id, _, _)| id.clone())
        .expect("the create batch wrote one allocation");

    // The attribution is at revision 2 now, which is what the next batch must
    // name; the update is addressed by the ARN form of the identifier, so both
    // forms are exercised.
    let submitted: StartRevenueAttributionAllocationsTaskOutput = emulator
        .start_task(
            &attribution_arn(CATALOG, &created.id),
            "2",
            "token-task-update",
            None,
            vec![RevenueShareAllocation {
                action: "UPDATE".to_string(),
                revenue_attribution_allocation_id: Some(allocation_id.clone()),
                revenue_share_percent: "42.25".to_string(),
                status: Some("INACTIVE".to_string()),
                ..change("O-1", "42.25", "2026-01-01", "2026-01-31")
            }],
        )
        .await
        .ok("the update batch");
    assert_eq!(
        submitted.total_revenue_attribution_allocation_records, 1,
        "case \"the update batch\": expected one record, got {submitted:?}"
    );

    // The latest read reports the new version; the previous revision still
    // reports the old one.
    let rows = [
        (None, "42.25", "INACTIVE", "3"),
        (Some("3"), "42.25", "INACTIVE", "3"),
        (Some("2"), "10", "ACTIVE", "2"),
    ];
    for (revision, percent, status, reported) in rows {
        let case = format!("read the allocation at revision {revision:?}");
        let one: GetRevenueAttributionAllocationOutput = emulator
            .call(
                "GetRevenueAttributionAllocation",
                GET_REVENUE_ATTRIBUTION_ALLOCATION_INPUT_SCHEMA,
                &GetRevenueAttributionAllocationInput {
                    catalog: CATALOG.to_string(),
                    revenue_attribution_identifier: created.id.clone(),
                    revenue_attribution_allocation_id: allocation_id.clone(),
                    revenue_attribution_revision: revision.map(str::to_string),
                },
            )
            .await
            .ok(&case);
        assert_eq!(
            (
                one.revenue_share_percent.as_str(),
                one.status.as_str(),
                one.revenue_attribution_revision.as_str(),
                one.revenue_attribution_latest_revision.as_str(),
            ),
            (percent, status, reported, "3"),
            "case {case:?}: expected the version current at that revision, got {one:?}"
        );
    }
}

/// The submission is `@idempotent`: the same `ClientToken` answers with the task
/// it already submitted and applies the batch no second time.
#[tokio::test]
async fn a_replayed_client_token_answers_with_the_task_it_submitted() {
    let emulator = Emulator::new();
    let created = emulator.attribution("token-replay").await;
    let changes = vec![change("O-1", "10", "2026-01-01", "2026-01-31")];
    let first: StartRevenueAttributionAllocationsTaskOutput = emulator
        .start_task(&created.id, "1", "token-task", None, changes.clone())
        .await
        .ok("first submission");
    let replay: StartRevenueAttributionAllocationsTaskOutput = emulator
        .start_task(&created.id, "1", "token-task", None, changes)
        .await
        .ok("replayed submission");
    assert_eq!(
        replay.task_id, first.task_id,
        "case \"replayed submission\": expected the task the first call submitted, got {:?}",
        replay.task_id
    );
    let held = emulator.allocations("after the replay", &created.id).await;
    assert_eq!(
        held.len(),
        1,
        "case \"after the replay\": a replay applies nothing a second time, got {held:?}"
    );

    // The same token for a DIFFERENT batch — one change again, so the batch's
    // SIZE is no help in telling them apart — is a conflict, not a replay.
    let answer = emulator
        .start_task(
            &created.id,
            "1",
            "token-task",
            None,
            vec![change("O-2", "20", "2026-02-01", "2026-02-28")],
        )
        .await;
    assert_eq!(
        answer.status, 409,
        "case \"the token reused for another batch\": expected the modelled 409, got {} with body \
         {}",
        answer.status,
        answer.render()
    );
    assert!(
        answer.mentions("CONFLICT_CLIENT_TOKEN"),
        "case \"the token reused for another batch\": expected the conflict reason, got {}",
        answer.render()
    );
    let held = emulator.allocations("after the conflict", &created.id).await;
    assert_eq!(
        held.len(),
        1,
        "case \"after the conflict\": a refused replay writes nothing, got {held:?}"
    );
}

/// A submission this service does not accept leaves the attribution as it was,
/// and each refusal wears the modelled shape for its own cause.
#[tokio::test]
async fn a_batch_the_service_refuses_changes_nothing() {
    let emulator = Emulator::new();
    let created = emulator.attribution("token-refusals").await;
    let changes = vec![change("O-1", "10", "2026-01-01", "2026-01-31")];

    // A revision that is not the current one: the attribution moved under the
    // caller.
    let answer = emulator
        .start_task(&created.id, "7", "token-stale", None, changes.clone())
        .await;
    assert_eq!(
        answer.status, 409,
        "case \"a stale revision\": expected the modelled 409, got {} with body {}",
        answer.status,
        answer.render()
    );
    assert!(
        answer.mentions("REVISION_MISMATCH"),
        "case \"a stale revision\": expected the conflict reason, got {}",
        answer.render()
    );

    // An `UPDATE` naming an allocation this attribution does not hold.
    let answer = emulator
        .start_task(
            &created.id,
            "1",
            "token-missing-allocation",
            None,
            vec![RevenueShareAllocation {
                action: "UPDATE".to_string(),
                revenue_attribution_allocation_id: Some("alloc-0a1b2c3d4e5f6".to_string()),
                ..change("O-1", "10", "2026-01-01", "2026-01-31")
            }],
        )
        .await;
    assert_eq!(
        answer.status, 404,
        "case \"an unknown allocation\": expected the modelled 404, got {} with body {}",
        answer.status,
        answer.render()
    );

    // A date the model's calendar rule forbids: `EffectiveFrom` must be the
    // first day of a month.
    let answer = emulator
        .start_task(
            &created.id,
            "1",
            "token-mid-month",
            None,
            vec![change("O-1", "10", "2026-01-15", "2026-01-31")],
        )
        .await;
    assert_eq!(
        answer.status, 400,
        "case \"a mid-month start\": expected the modelled 400, got {} with body {}",
        answer.status,
        answer.render()
    );

    // Nothing above touched the attribution: no allocation, and no task to
    // report.
    let held = emulator.allocations("after the refusals", &created.id).await;
    assert!(
        held.is_empty(),
        "case \"after the refusals\": a refused batch writes nothing, got {held:?}"
    );
    let answer = emulator.get_task(&created.id).await;
    assert_eq!(
        answer.status, 404,
        "case \"no task yet\": an attribution no batch ran against has no task to report, got {} \
         with body {}",
        answer.status,
        answer.render()
    );
    answer.decodable_cbor("no task yet");
}

/// Both allocations-task operations refuse an attribution the catalog does not
/// hold with the modelled `ResourceNotFoundException`, worded as AWS words a
/// miss of the attribution they reference.
#[tokio::test]
async fn an_attribution_the_catalog_does_not_hold_is_refused_not_found() {
    let emulator = Emulator::new();
    // One per form the `RevenueAttributionIdentifier` pattern admits, and one in
    // the other catalog: the two catalogs are separate namespaces.
    let stored = emulator.attribution("token-elsewhere").await;
    let identifiers = [
        "ra-0f3ab9c7d5e21".to_string(),
        attribution_arn(CATALOG, "ra-7c1d4e9b2a60f"),
        stored.id.clone(),
    ];
    for (index, identifier) in identifiers.iter().enumerate() {
        // The stored attribution is addressed in the OTHER catalog, so it is
        // missing there too.
        let catalog = if index == 2 { "AWS" } else { CATALOG };
        let expected =
            format!("Revenue attribution {identifier} doesn't exist. Verify the ID and try again.");
        let get = emulator
            .call(
                "GetRevenueAttributionAllocationsTask",
                GET_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
                &GetRevenueAttributionAllocationsTaskInput {
                    catalog: catalog.to_string(),
                    revenue_attribution_identifier: identifier.clone(),
                },
            )
            .await;
        let start = emulator
            .call(
                "StartRevenueAttributionAllocationsTask",
                START_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
                &StartRevenueAttributionAllocationsTaskInput {
                    catalog: catalog.to_string(),
                    client_token: Some(format!("token-missing-{index}")),
                    revenue_attribution_identifier: identifier.clone(),
                    revenue_attribution_revision: "1".to_string(),
                    revenue_share_allocations: vec![change(
                        "O-1",
                        "10",
                        "2026-01-01",
                        "2026-01-31",
                    )],
                    description: None,
                },
            )
            .await;
        for (operation, answer) in [
            ("GetRevenueAttributionAllocationsTask", &get),
            ("StartRevenueAttributionAllocationsTask", &start),
        ] {
            let case = format!("{operation} on {identifier} in {catalog}");
            assert_eq!(
                answer.status, 404,
                "case {case:?}: expected the modelled 404, got {} with body {}",
                answer.status,
                answer.render()
            );
            answer.decodable_cbor(&case);
            for wanted in ["ResourceNotFoundException", "RESOURCE_NOT_FOUND", &expected] {
                assert!(
                    answer.mentions(wanted),
                    "case {case:?}: expected {wanted:?} in the refusal, got {}",
                    answer.render()
                );
            }
        }
    }
}
