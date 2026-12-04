Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: d20cee803c8543406ffc422a8fe8c25176fc4a08

# The EntityIds latest-per-entity rule picks a still-RUNNING assessment, hiding the entity's latest published one

_Filed: 2026-12-04T18:06:53Z_
_Operation: ListAssessments | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `d20cee803c8543406ffc422a8fe8c25176fc4a08`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AssessmentTargetFilter$EntityIds` documents that "The response includes only the latest published assessment of each entity." The handler implements this by keeping, per entity, the FIRST record the created-at-descending order reaches — with no regard for whether that record's run has finished.

This crate itself holds that an assessment whose run has not finished has published nothing: `AssessmentRecord::reported_result` returns `None` while the record `is_running(now)`, and `AssessmentRecord::reported_controls` returns an empty list, with the stated reason that "an assessment that has reached neither reports no result rather than one it did not established" / "The `ControlAssessments` a report carries: one per control once the run has finished, and none while it is still running". `StartAssessment` deliberately gives a started assessment a `runs_until` span for exactly this purpose ("the assessment itself 'runs asynchronously', so an assessment a caller started is not finished when the call answers").

So after `StartAssessment` against an entity that already carries a finished assessment, `ListAssessments` with `AssessmentTargetFilter.EntityIds=[<that entity>]`:

* reports the just-started, still-running record — whose `AssessmentSummary` carries NO `AssessmentResult` at all, because `to_summary(now)` routes through `reported_result`; and
* DROPS the entity's latest *published* assessment, the only one that has a result, because the running one shadowed it in the retain pass.

The caller therefore receives neither what the member documents (the latest published assessment) nor anything usable: a one-element page whose single entry has established no result. The same request a moment later (once `ASSESSMENT_RUN` has elapsed) answers that same record with a result, so the window is bounded by the run span — but inside it the published assessment is unreachable through the documented filter.

The singular `EntityId` filter is unaffected (it applies no dedup and reports every assessment of the entity), which is what makes the loss specific to the `EntityIds` rule.

## Evidence

The documented rule — `smithy_query(query="doc", shape="AssessmentTargetFilter", member="EntityIds")`:
```
A list of up to 50 entity IDs whose assessments you want to list. The response includes
only the latest published assessment of each entity. You must also specify
FrameworkId in the request, and you can't combine EntityIds with EntityId or ChangeSetId.
```

The handler's dedup, which never asks whether the record it keeps has finished — services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/ops/list_assessments.rs:363-379:
```
        // "The response includes only the latest published assessment of each
        // entity": a request filtering by `EntityIds` is answered one
        // assessment per entity it named, the latest one — which, the page
        // being ordered newest first, is the FIRST the order reaches for that
        // entity. An entity with no assessment at all contributes none.
        if input
            .assessment_target_filter
            .as_ref()
            .is_some_and(|filter| filter.entity_ids.is_some())
        {
            let mut reported: ::std::collections::HashSet<&str> =
                ::std::collections::HashSet::new();
            matched.retain(|record| match record.entity_id.as_deref() {
                Some(entity_id) => reported.insert(entity_id),
                None => false,
            });
        }
```

The same crate's own rule that a running assessment has published nothing — services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:1970-1990:
```
    /// Whether the run this assessment is has not finished as of `now`.
    pub fn is_running(&self, now: SystemTime) -> bool {
        self.runs_until.is_some_and(|due| now < due)
    }

    /// The `AssessmentResult` a report carries: the overall result once the run
    /// has finished, and nothing while it is still running — the model
    /// publishes `PASS` and `FAIL` alone, so an assessment that has reached
    /// neither reports no result rather than one it did not establish.
    pub fn reported_result(&self, now: SystemTime) -> Option<String> {
        (!self.is_running(now)).then(|| self.result.clone())
    }

    /// The `ControlAssessments` a report carries: one per control once the run
    /// has finished, and none while it is still running.
    pub fn reported_controls(&self, now: SystemTime) -> Vec<ControlAssessment> {
        if self.is_running(now) {
            return Vec::new();
        }
        self.controls.clone()
    }
```
and the summary that carries that same (absent) result into the page — state.rs:1994-2004:
```
    pub fn to_summary(&self, now: SystemTime) -> AssessmentSummary {
        AssessmentSummary {
            ...
            assessment_result: self.reported_result(now),
```

The span that makes a started assessment unfinished — src/ops/start_assessment.rs:427-429:
```
            // The assessment "runs asynchronously": what it found is reported
            // once the run the clock owes it has finished.
            runs_until: Some(now + crate::state::ASSESSMENT_RUN),
```

Test coverage: tests/all/assessment_entity_ids_filter.rs covers the `EntityIds` rule, but every row goes through `finished_assessment_of`, which polls `DescribeAssessment` until `AssessmentResult` is non-empty BEFORE any assertion is made — tests/all/assessment_entity_ids_filter.rs:208-247:
```
/// Start an assessment of `entity_id` and answer its id once its run has finished.
async fn finished_assessment_of(router: &MultiServiceRouter, entity_id: &str) -> String {
    ...
        if !described.text("/AssessmentResult").is_empty() {
            return assessment_id;
        }
```
so no existing test exercises a running assessment against the `EntityIds` dedup, and nothing in the crate states a reason for keeping an unfinished record as the "latest published" one.

## Steps to Reproduce

1. POST /StartChangeSet with Catalog=AWSMarketplace and one change {ChangeType: "CreateProduct", Entity: {Type: "AmiProduct@1.0"}, Details: {"ProductTitle":"p","DeliveryOptions":[{"AmiDeliveryOptionDetails":{"AmiSource":{"AmiId":"ami-1","AccessRoleArn":"arn:aws:iam::000000000000:role/r","UserName":"ec2-user"},"UsageInstructions":"run it"}}]}}; wait for Status=SUCCEEDED and read the created entity id off the change set's EntityIdList.
2. POST /ListAssessments with Catalog=AWSMarketplace, FrameworkId="AMISecurity", AssessmentTargetFilter={"EntityIds":[<entity id>]} — one summary, carrying an AssessmentResult (the change-set-produced, finished assessment). Note its AssessmentId.
3. POST /StartAssessment with Catalog=AWSMarketplace, EntityId=<entity id>, FrameworkId="AMISecurity" and note the returned AssessmentId (this record is still running for ASSESSMENT_RUN).
4. IMMEDIATELY repeat the ListAssessments call of step 2 (before ASSESSMENT_RUN elapses).
5. Observe the page now carries ONLY the assessment started in step 3, with no AssessmentResult member at all, and the finished assessment from step 2 — the entity's latest *published* assessment — is absent from the answer.
