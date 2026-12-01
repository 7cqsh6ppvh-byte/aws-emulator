Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 051d585a67fa7981d9e875b9afb1b5c38c59c064

# state.rs says the region/resource-type gate is asked FIRST and is "never reported as an unmet precondition", while four handlers — and a pinning test — give their own request-level rule precedence over it

_Filed: 2026-12-01T21:44:53Z_
_Operation: TagResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `051d585a67fa7981d9e875b9afb1b5c38c59c064`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state`'s module doc states, as a service-wide rule, that the two resource-identifier questions (the ARN's region segment and its resource type) are asked FIRST by every operation — "before it resolves the ARN, and before any precondition of its own" — so that "an ARN this endpoint cannot identify a resource by is never reported as ... an unmet precondition of what the caller asked to do. One condition, one answer, for every resource and every operation".

Four handlers do the opposite: they answer their own request-level refusal BEFORE `resolve_resource_arn`, so an ARN of another region (or of a resource type the member does not name) presented together with an offending body is reported as that operation's own refusal and never as `InvalidResourceARN`.

* `TagResource` answers the tag-pair rules (`validate_tags`) before the ARN gate;
* `PutBandwidthRateLimitSchedule` answers `bandwidth_rate_limit_schedule_violation` before it;
* `PutMaintenanceStartTime` answers the `DayOfWeek`/`DayOfMonth` exclusion before it;
* `PutHypervisorPropertyMappings` answers `validate_tag_mappings` before it.

The handlers' own comments state the opposite rule in so many words ("settled before the store is asked anything, and AFTER the rules about the pairs themselves"), and `tests/all/tag_rules_precede_the_resource_lookup.rs` PINS the code half: it drives every refused tag pair against an ARN of another region and against an ARN whose resource type this service does not name, and asserts the tag-pair message for both. So the code side is fixed by a test and the state.rs sentence is the stale half — made worse by the fact that the same test file's own constant doc restates the stale rule ("never a missing resource and never a tag rule") while the test function above it asserts a tag rule.

The consequence is concrete for a maintainer: a reader who trusts `state.rs` would move `resolve_resource_arn` to the top of those four handlers (that is exactly what the doc says every operation does), which changes the answer for an out-of-region ARN carrying an offending body and breaks the pinned rows. The precedence `state.rs` describes should be narrowed to the store-dependent preconditions it actually governs (the two it names), so one of the two contradictory rules stops being written down as the service-wide one.

## Evidence

The service-wide rule as `crate::state` states it — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/state.rs:112-120`:
```
//! are decided from the REQUEST alone, so every operation asks them FIRST: before it
//! resolves the ARN, and before any precondition of its own
//! (`StartVirtualMachinesMetadataSync`'s property mappings, [`MAPPINGS_NOT_CONFIGURED`], or
//! `TestHypervisorConfiguration`'s invalid-request refusal, [`INVALID_PARAMETER`]) — so an
//! ARN this endpoint cannot identify a resource by is never reported as a resource it
//! looked for and missed ([`MissingResource`]), as a permissions failure, or as an unmet
//! precondition of what the caller asked to do. One condition, one answer, for every
//! resource and every operation
```

The handler that does the opposite — `src/ops/tag_resource.rs:168-173` (its own rule first):
```
        crate::state::validate_tags(&input.tags).map_err(|message| {
            TagResourceErrorModeled::ValidationException(ValidationException {
                error_code: None,
                message: Some(message),
            })
        })?;
```
and only then the identifier gate — `src/ops/tag_resource.rs:186-191`:
```
        let kind = crate::state::resolve_resource_arn(
            &input.resource_arn,
            crate::state::MintedResource::EVERY_KIND,
            ctx.parts(),
            TagResourceErrorModeled::ValidationException,
        )?;
```
with the handler's own comment stating the reversed precedence — `src/ops/tag_resource.rs:182-185`:
```
        // it this is a fact of the REQUEST — the ARN's own segments against the member and
        // the region the request was signed for — so it is settled before the store is asked
        // anything, and after the rules about the pairs themselves.
```

The three siblings with the same ordering: `src/ops/put_bandwidth_rate_limit_schedule.rs:212-213` (`bandwidth_rate_limit_schedule_violation`) before `:237-242` (`resolve_resource_arn`); `src/ops/put_maintenance_start_time.rs:205` (`if input.day_of_week.is_some() && input.day_of_month.is_some()`) before `:226-231`; `src/ops/put_hypervisor_property_mappings.rs:226` (`validate_tag_mappings`) before `:245-250`.

The test that PINS the code half — `tests/all/tag_rules_precede_the_resource_lookup.rs:169-174` (the ARN rows include an out-of-region ARN and an unnamed resource type):
```
        (
            "a resource type this service does not name".to_string(),
            arn_of("appliance", "ap-4444444444444444"),
        ),
        ("a gateway of another region".to_string(), another_region_arn()),
```
asserted at the same file `:254-263`:
```
            for (arn_case, arn) in arns_naming_nothing() {
                let refused = tag(&router, &arn, &pairs).await;
                assert_pair_refused(&format!("{case} on {arn_case}"), position, &offending, &refused);
                assert_eq!(
                    answer_of(&refused),
                    expected,
```
where `assert_pair_refused` requires the tag-pair clause, not `InvalidResourceARN` — same file `:181-198`:
```
fn assert_pair_refused(case: &str, position: usize, offending: &str, reply: &Reply) {
    ...
        (400, Some("ValidationException"), None),
```

The same test file restating the stale rule it then contradicts — `tests/all/tag_rules_precede_the_resource_lookup.rs:125-131`:
```
/// The one answer this service gives an ARN that identifies no resource of this endpoint
/// at all — `ValidationException` at 400 with this `ErrorCode` — and the two sentences that
/// say WHY: the ARN belongs to another region, or its resource type is none of the three
/// kinds the member names. One answer for that condition across the service
/// (`region_scope_is_an_arn_validation_fault`), never a missing resource and never a tag
/// rule.
```

## Steps to Reproduce

1. Read `src/state.rs:112-120`: the region and resource-type questions are stated to be asked FIRST by every operation, before any precondition of its own, so that such an ARN is "never reported ... as an unmet precondition of what the caller asked to do".
2. Read `src/ops/tag_resource.rs:168-191`: `validate_tags` runs at :168, `resolve_resource_arn` only at :186 — the operation's own rule is asked first.
3. Confirm the same ordering in the three siblings: `src/ops/put_bandwidth_rate_limit_schedule.rs:212` before `:237`, `src/ops/put_maintenance_start_time.rs:205` before `:226`, `src/ops/put_hypervisor_property_mappings.rs:226` before `:245`.
4. Confirm the code half is pinned: `tests/all/tag_rules_precede_the_resource_lookup.rs:169-174` feeds an ARN of another region and an ARN of an unnamed resource type, and `:254-263` asserts the TAG-PAIR refusal (via `assert_pair_refused`, `:181-198`) for both — not `InvalidResourceARN`.
5. Note the self-contradiction inside that same file: its `INVALID_RESOURCE_ARN` doc at `:125-131` says that answer is given "never ... a tag rule", while the function above asserts a tag rule for `another_region_arn()`.
6. Conclude that moving `resolve_resource_arn` first — the ordering `state.rs:112-120` describes for "every operation" — would change those pinned answers, so the state.rs sentence is the stale half and should name only the store-dependent preconditions it really governs.
