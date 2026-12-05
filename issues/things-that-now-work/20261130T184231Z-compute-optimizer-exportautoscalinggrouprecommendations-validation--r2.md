Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 706ffc80a88d092a3f43c8e9804236f7f428385d

# Export admission skips the crate's identifier-list bound for accountIds, so a request sizes stored state

_Filed: 2026-11-30T18:42:31Z_
_Operation: ExportAutoScalingGroupRecommendations | Class: validation_

> _Note: this issue was identified against the code base at commit `706ffc80a88d092a3f43c8e9804236f7f428385d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every reader of this service runs the caller-supplied identifier list it takes through the crate's one length bound (`crate::state::too_many_identifiers`), with a comment in each handler stating that this is "the same bound every reader of this service applies to the identifier list it takes, so neither the answer nor the per-identifier work that builds it can be sized by the length of the list a caller sent". The shared export admission `crate::state::export::create_export_job` — the one code path for all nine `Export*Recommendations` operations — takes the ONE identifier list those surfaces document as multi-valued (`accountIds`: "You can specify multiple account IDs per request") and applies no bound at all: it only checks each entry's 12-digit form and whether the service answers for that account. The list is then copied into the job's plan, iterated again, and serialised verbatim into the job's metadata file, which is STORED on the job record (`PendingExport.metadata_file`) and later written to S3. So a single admitted export request carrying the caller's own account id repeated N times is answered 200 and stores an N-entry JSON array per job, with nothing but the request bounding it — exactly the condition the crate's own bound exists to prevent on every other identifier list.

## Evidence

The rule the crate states for itself, in `src/ops/describe_recommendation_export_jobs.rs:187`: "The model bounds this list's length nowhere, so the service does: a request may name at most the crate's ceiling ([`crate::state::MAX_REQUESTED_IDENTIFIERS`]), the same bound every reader of this service applies to the identifier list it takes, so neither the answer nor the per-identifier work that builds it can be sized by the length of the list a caller sent." followed by `src/ops/describe_recommendation_export_jobs.rs:193`: `if let Some(reason) = crate::state::too_many_identifiers("jobIds", job_ids.len()) {`. The same call appears in ten reader handlers (`get_ec2_instance_recommendations.rs:471`, `get_ebs_volume_recommendations.rs:446`, `get_auto_scaling_group_recommendations.rs:237`, `get_ecs_service_recommendations.rs:283`, `get_idle_recommendations.rs:216`, `get_license_recommendations.rs:215`, `get_lambda_function_recommendations.rs:455`, `get_rds_database_recommendations.rs:232`) and the helper itself is `src/state.rs:212`: `pub fn too_many_identifiers(member: &str, named: usize) -> Option<String> {`.

The export side never calls it. `src/state/export.rs:481`: `let account_ids = request.account_ids.unwrap_or_default();` then only `src/state/export.rs:489`: `if let Some(value) = account_ids.iter().find(|value| !super::is_account_id(value))` and `src/state/export.rs:510`: `account_ids.iter().any(|value| !guard.answers_for_account(value))` — no length test anywhere in `create_export_job` (`src/state/export.rs:469`-`717`).

The list reaches stored state: `src/state/export.rs:617`: `account_ids,` (into `ExportPlan`) and `src/state/export.rs:758`: `"accountIds": if plan.account_ids.is_empty() { vec![::engine::emulator_account_id().to_string()] } else { plan.account_ids.clone() },`, which `src/state/export.rs:1035`: `metadata_file: export_metadata(plan, rows.len(), now),` stores on the job.

Smithy, `ExportAutoScalingGroupRecommendationsRequest$accountIds` (same text on all nine export surfaces): "You can specify multiple account IDs per request." — so the member is genuinely multi-valued and the model declares no length for it, which is the premise the crate's own bound was written for.

Test coverage: `tests/all/modelled_constraint_refusal_class.rs:249` enumerates "Every reader of this service that takes a caller-supplied identifier list ... `InstanceArns`, `AutoScalingGroupArns`, `VolumeArns`, `FunctionArns`, `ServiceArns`, `ResourceArns` ... and `JobIds` — none of which the model declares a length for" and asserts the bound for each; no row covers any export surface's `accountIds`.

## Steps to Reproduce

1. Opt the account in: `UpdateEnrollmentStatus {"status":"Active","includeMemberAccounts":false}`.
2. Create the destination bucket in the emulator's S3 store.
3. Call `ExportAutoScalingGroupRecommendations` with `s3DestinationConfig` naming that bucket and `accountIds` holding the emulator's own account id repeated 100000 times.
4. Observe 200 and a created job — compare with `GetAutoScalingGroupRecommendations` called with 1001 `autoScalingGroupArns`, which is refused 400 with "at most 1000 resources can be named per request" (`crate::state::too_many_identifiers`).
5. Let the job complete and read the metadata object: the 100000-entry `accountIds` array was stored on the job record and written to the destination.
