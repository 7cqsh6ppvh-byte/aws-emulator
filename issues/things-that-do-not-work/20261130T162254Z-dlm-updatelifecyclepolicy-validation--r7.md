Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 5415f95dec08648afbee383114b89e301da31a7e

# A schedule that creates snapshots on an Outpost or in a Local Zone is accepted with CrossRegionCopyRules, which the model documents as unspecifiable

_Filed: 2026-11-30T16:22:54Z_
_Operation: UpdateLifecyclePolicy | Class: validation_

> _Note: this issue was identified against the code base at commit `5415f95dec08648afbee383114b89e301da31a7e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`Schedule$CrossRegionCopyRules` documents a cross-member rule between the schedule's creation location and its copy rules: a schedule whose `CreateRule$Location` creates snapshots on an Outpost (`OUTPOST_LOCAL`) or in a Local Zone (`LOCAL_ZONE`) may not carry cross-Region copy rules at all.

Both write paths run the one helper that judges a schedule's documented cross-member rules — `crate::state::schedule_rule_violation` — and that helper judges only the nested rules' FORMS, the retention floor/requirement, and the archive creation frequency. Nothing anywhere in the crate compares `CreateRule$Location` with `Schedule$CrossRegionCopyRules`, so a policy whose schedule creates snapshots on an Outpost or in a Local Zone AND copies them cross-Region is accepted with HTTP 200, persisted, and reported back by `GetLifecyclePolicy` — a configuration the model says a caller cannot specify.

This is not a rule the crate declines to attempt: it already enforces the sibling pairing sentence of the very same two shapes (the second bullet of `CreateRule`'s note, which relates a schedule's `CreateRule` to the `ArchiveRule` beside it, in `src/state/archive_creation_frequency.rs`), and it already reads `CreateRule$Location` (`create_rule_location_stated`) and the copy rules (`copy_rule_target_stated`) as predicates in the member-admission tables. Only this pairing is left unjudged. `UpdateLifecyclePolicy` is named because it calls the same helper; `CreateLifecyclePolicy` accepts the identical configuration through the same call.

## Evidence

Model (`smithy_query(query="doc", shape="Schedule", member="CrossRegionCopyRules")`), the sentence that states the behaviour:

  "Specifies a rule for copying snapshots or AMIs across Regions. NOTE: You can't specify cross-Region copy rules for policies that create snapshots on an Outpost or in a Local Zone. If the policy creates snapshots in a Region, then snapshots can be copied to up to three Regions or Outposts."

The two locations that sentence rules out are exactly two of the three `LocationValues` members the crate itself lists — `services/service-com-amazonaws-dlm-dlm-20180112/src/ops/types/shared_types.rs:295`:

  `pub const LOCATION_VALUES_VALUES: &[&str] = &["CLOUD", "LOCAL_ZONE", "OUTPOST_LOCAL"];`

The handler side — `src/ops/update_lifecycle_policy.rs:191-197` is the whole of what an update judges inside a schedule:

```
        if let Some(refusal) =
            crate::state::schedule_rule_violation(input.policy_details.as_ref())
```

and `src/ops/create_lifecycle_policy.rs:360-366` makes the same call.

That helper's complete body — `src/state.rs:2326-2341`:

```
            create_rule_violation(&label, &path, schedule.create_rule.as_ref())
                .or_else(|| retain_rule_violation(&label, &path, schedule))
                .or_else(|| fast_restore_rule_violation(&label, &path, schedule))
                .or_else(|| deprecate_rule_violation(&label, &path, schedule))
                .or_else(|| archive_tier_violation(&label, &path, schedule))
                .or_else(|| archive_creation_frequency_violation(&label, schedule))
```

None of the six reads `create_rule.location`; its own doc comment (`src/state.rs:2270-2325`) enumerates every rule it judges and the location/copy-rule sentence is not among them.

The crate already enforces a pairing rule of this exact kind for the same shapes — `src/state/archive_creation_frequency.rs:88-93`:

```
pub fn archive_creation_frequency_violation(
    label: &str,
    schedule: &Schedule,
) -> Option<InvalidRequestException> {
    schedule.archive_rule.as_ref()?;
    let rule = schedule.create_rule.as_ref()?;
```

and it already has the predicates for both members of the unjudged pair — `src/state/configuration_members.rs:167-174`:

```
pub(super) fn create_rule_location_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration.schedules().any(|schedule| {
        schedule
            .create_rule
            .as_ref()
            .is_some_and(|create_rule| create_rule.location.is_some())
```

Test coverage: no test pins acceptance of this combination. `tests/all/policy_read_projection.rs:439-471` is the row set that states locations explicitly, and it deliberately pairs each `CreateRule$Location` with the matching `ResourceLocations` and carries NO `CrossRegionCopyRules`; the rows that do carry copy rules (`tests/all/policy_read_projection.rs:380-404`, `tests/all/schedule_retention_floor.rs:400-420`, `tests/all/schedule_retention_required.rs:399-429`) state no `Location`, so the service materializes the documented default `CLOUD` for them (`src/state.rs:612-622`), which the sentence allows. The one test that combines `Location: OUTPOST_LOCAL` with copy rules (`tests/all/policy_type_configuration_members.rs:650-677`) asserts a refusal already, for a different dimension (an AMI policy stating snapshot-only members).

## Steps to Reproduce

1. Mount `service-com-amazonaws-dlm-dlm-20180112` in the emulator and sign requests for us-east-1.
2. POST /policies with {"ExecutionRoleArn": "arn:aws:iam::000000000000:role/AWSDataLifecycleManagerDefaultRole", "Description": "outpost copies", "State": "ENABLED", "PolicyDetails": {"PolicyType": "EBS_SNAPSHOT_MANAGEMENT", "ResourceTypes": ["VOLUME"], "TargetTags": [{"Key": "backup", "Value": "daily"}], "Schedules": [{"Name": "daily", "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS", "Location": "OUTPOST_LOCAL"}, "RetainRule": {"Count": 4}, "CrossRegionCopyRules": [{"Target": "us-west-2", "Encrypted": false}]}]}}
3. Observe HTTP 200 and a minted PolicyId, although the schedule creates snapshots on an Outpost and specifies cross-Region copy rules.
4. GET /policies/{PolicyId}: the stored configuration reports both `CreateRule.Location = OUTPOST_LOCAL` and the cross-Region copy rule.
5. PATCH /policies/{PolicyId} with the same `PolicyDetails` (optionally changing `Location` to "LOCAL_ZONE"): also HTTP 200.
6. Expected from both writes: `InvalidRequestException` (HTTP 400) naming the schedule, since "You can't specify cross-Region copy rules for policies that create snapshots on an Outpost or in a Local Zone".
