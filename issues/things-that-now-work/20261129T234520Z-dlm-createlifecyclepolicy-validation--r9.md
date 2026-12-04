Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: d25f20e7aa7f200b3fffc54653e0add749d26547

# A schedule's DeprecateRule is judged only for its FORM, never for the documented "less than or equal to the schedule's retention" magnitude, so an over-retention deprecation rule is stored and reported

_Filed: 2026-11-29T23:45:20Z_
_Operation: CreateLifecyclePolicy | Class: validation_

> _Note: this issue was identified against the code base at commit `d25f20e7aa7f200b3fffc54653e0add749d26547`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::deprecate_rule_violation` already reads BOTH halves of the documented deprecation rule — the rule's own `Count`/`Interval`/`IntervalUnit` AND the retention mode of the schedule carrying it (through `schedule_retention_mode`, which reads `schedule.retain_rule`) — but it judges only WHICH FORM the rule states. The second sentence of each member's documentation, which bounds the deprecation by the retention it deprecates within ("The count must be less than or equal to the schedule's retention count", "The period must be less than or equal to the schedule's retention period"), is judged by nothing in the crate.

So a custom AMI policy whose schedule retains 2 AMIs and deprecates 1000 of them — or retains for 3 days and deprecates after 30 — is accepted with HTTP 200, persisted verbatim (`materialized_policy_details` stamps nothing onto a nested deprecate rule, so it "keep[s] exactly what the request stated"), and reported back by `GetLifecyclePolicy`. The same holds for `CrossRegionCopyRule$DeprecateRule`, whose `Interval` carries the identical sentence against the cross-Region copy's own retention rule, and which no check inspects at all.

This is the magnitude half of a rule family the crate already implements for every other schedule rule whose documentation relates two members: `Cadence::violation` enforces "RetainInterval ... must be greater than the creation frequency CreateInterval", `retention_floor_violation` enforces "you must specify a retention count of 1 or more" for a schedule carrying a dependent rule, and `archive_creation_frequency_violation` enforces "a creation frequency of at least 28 days" for a schedule carrying an `ArchiveRule`. Only the deprecation rule's magnitude is left unjudged, although its refusal would be built from data the same function already holds. The create path and the update path share the one helper (`schedule_rule_violation`), so both accept it; it is filed on CreateLifecyclePolicy because that is the path that first persists such a configuration (UpdateLifecyclePolicy already carries an open `validation` issue about a different rule).

## Evidence

Smithy — the sentences that state the rule, each on the member that carries the magnitude:

* `smithy_query(query="doc", shape="DeprecateRule", member="Count")`: "If the schedule has a count-based retention rule, this parameter specifies the number of oldest AMIs to deprecate. The count must be less than or equal to the schedule's retention count, and it can't be greater than 1000."
* `smithy_query(query="doc", shape="DeprecateRule", member="Interval")`: "If the schedule has an age-based retention rule, this parameter specifies the period after which to deprecate AMIs created by the schedule. The period must be less than or equal to the schedule's retention period, and it can't be greater than 10 years."
* `smithy_query(query="doc", shape="CrossRegionCopyDeprecateRule", member="Interval")`: "The period after which to deprecate the cross-Region AMI copies. The period must be less than or equal to the cross-Region AMI copy retention period, and it can't be greater than 10 years."

The handler-side rule, which reads both operands and compares neither — services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:2652-2674:
```
fn deprecate_rule_violation(
    label: &str,
    path: &str,
    schedule: &Schedule,
) -> Option<InvalidRequestException> {
    let rule: &DeprecateRule = schedule.deprecate_rule.as_ref()?;
    EitherOrRule {
        label,
        path: format!("{path}.DeprecateRule"),
        forms: "Count based DeprecateRule and interval based DeprecateRule",
        count: rule.count,
        interval: rule.interval,
        interval_unit: rule.interval_unit.as_deref(),
        required: form_for_retention_mode(
            schedule_retention_mode(label, path, schedule),
            ...
    }
    .violation()
}
```
`EitherOrRule::violation` (state.rs:2445-2467) decides only "states exactly one of the two forms, completely, and that form is the one required of it" — no magnitude is read.

The whole chain of schedule checks both write paths run — state.rs:2313-2328:
```
            create_rule_violation(&label, &path, schedule.create_rule.as_ref())
                .or_else(|| retain_rule_violation(&label, &path, schedule))
                .or_else(|| fast_restore_rule_violation(&label, &path, schedule))
                .or_else(|| deprecate_rule_violation(&label, &path, schedule))
                .or_else(|| archive_tier_violation(&label, &path, schedule))
                .or_else(|| archive_creation_frequency_violation(&label, schedule))
```
— nothing after `deprecate_rule_violation` looks at the deprecation magnitude, and `grep -i 'less than or equal'` over `src/` returns no hit.

The sibling magnitude rules the crate DOES enforce from the same kind of sentence — state.rs:2041-2047:
```
        if retain_interval <= create_interval {
            return Some(invalid_request(format!(
                "The parameter RetainInterval ({retain_interval} days) must be greater than \
                 the creation frequency CreateInterval ({create_interval} days) ...
```
and state.rs:2766-2784 (`retention_floor_violation`, "A schedule that specifies {} must specify {requirement}"), reached from the same chain.

The configuration is then stored unchanged — state.rs:532-536: "What is NOT stamped: ... a nested deprecate/archive/fast-restore rule's members. They keep exactly what the request stated" — and written by src/ops/create_lifecycle_policy.rs:451-453 / 503 (`policy_details`), so every later read reports it.

Create-path call site — src/ops/create_lifecycle_policy.rs:360-366:
```
        if let Some(refusal) =
            crate::state::schedule_rule_violation(input.policy_details.as_ref())
        {
```

Test coverage: the magnitude is untested, and every accepted row already satisfies the documented relation, so enforcing it leaves them green. tests/all/schedule_rule_forms.rs:305-311 gives the subject schedule its retention:
```
    fn retain_rule(self) -> Option<Value> {
        match self {
            Mode::Count => Some(json!({"Count": 7})),
            Mode::Age => Some(json!({"Interval": 30, "IntervalUnit": "DAYS"})),
```
and the `DeprecateRule` rows (schedule_rule_forms.rs:709-762, driven by `a_deprecate_rule_deprecates_in_the_schedules_retention_mode`, line 812-819) state only `{"Count": 3}` and `{"Interval": 3, "IntervalUnit": "DAYS"}` — 3 <= 7 and 3 days <= 30 days. No test asserts that a deprecation beyond the schedule's retention is accepted, and no comment anywhere in the crate justifies leaving the comparison out: the file's own doc (state.rs:2287-2291) names only the FORM half of the sentence ("For age-based schedules, you must specify Interval and IntervalUnit. For count-based schedules, you must specify Count").

## Steps to Reproduce

1. POST /policies (SigV4-signed for dlm) with {"ExecutionRoleArn": "arn:aws:iam::<emulator account>:role/AWSDataLifecycleManagerDefaultRole", "Description": "deprecation magnitude", "State": "ENABLED", "PolicyDetails": {"PolicyType": "IMAGE_MANAGEMENT", "ResourceTypes": ["INSTANCE"], "TargetTags": [{"Key": "backup", "Value": "daily"}], "Schedules": [{"Name": "daily", "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"}, "RetainRule": {"Count": 2}, "DeprecateRule": {"Count": 1000}}]}} — a count-based schedule that retains 2 AMIs and deprecates 1000.
2. Observe HTTP 200 and a minted PolicyId, instead of the 400 InvalidRequestException the quoted sentence requires ("The count must be less than or equal to the schedule's retention count").
3. GET /policies/{PolicyId} and observe /Policy/PolicyDetails/Schedules/0/DeprecateRule/Count reported as 1000 beside RetainRule.Count 2 — a configuration AWS would never have accepted is now persisted and echoed.
4. Repeat for the age-based form: the same policy with "RetainRule": {"Interval": 3, "IntervalUnit": "DAYS"} and "DeprecateRule": {"Interval": 30, "IntervalUnit": "DAYS"} — observe HTTP 200 although the deprecation period (30 days) exceeds the schedule's retention period (3 days).
5. Repeat for the cross-Region copy rule: a schedule carrying "CrossRegionCopyRules": [{"TargetRegion": "us-west-2", "Encrypted": false, "RetainRule": {"Interval": 3, "IntervalUnit": "DAYS"}, "DeprecateRule": {"Interval": 30, "IntervalUnit": "DAYS"}}] and "RetainRule": {"Count": 1} — observe HTTP 200 although CrossRegionCopyDeprecateRule$Interval must be "less than or equal to the cross-Region AMI copy retention period".
6. Compare with the magnitude rules that ARE enforced on the same chain: the same policy with RetainRule {"Count": 0} beside a CrossRegionCopyRule is refused 400 by retention_floor_violation, and a default policy with RetainInterval <= CreateInterval is refused 400 by Cadence::violation.
7. Send the same bodies through PATCH /policies/{PolicyId}: the update path calls the identical crate::state::schedule_rule_violation helper (src/ops/update_lifecycle_policy.rs:191-197), confirming the gap is in the shared rule rather than in one handler.
