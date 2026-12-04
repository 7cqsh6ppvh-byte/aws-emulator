Issue-Source: trace-sweep-divergence
Issue-Trace: create-schedule-kinesis-partition-key-length-bounds
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: create-schedule-kinesis-partition-key-length-bounds create-schedule-retry-attempts-below-zero-rejected scheduler-create-schedule-dead-letter-arn-length-bounds scheduler-create-schedule-eventbridge-source-leading-character scheduler-create-schedule-retry-maximum-event-age-range scheduler-delete-schedule-group-name-length-bounds scheduler-delete-schedule-group-name-pattern-rejected scheduler-delete-schedule-name-length-boundary scheduler-delete-schedule-name-pattern-rejected scheduler-schedule-eventbridge-detail-type-length-bounds scheduler-schedule-eventbridge-source-length-bounds scheduler-update-schedule-action-after-completion-enum scheduler-update-schedule-dead-letter-arn-service-token-rejected scheduler-update-schedule-flexible-window-mode-enum scheduler-update-schedule-sqs-message-group-id-length-bounds scheduler-update-schedule-target-arn-length-boundary scheduler-update-schedule-target-input-minimum-length scheduler-update-schedule-timezone-length-bounds update-schedule-expression-length-bounds update-schedule-target-role-arn-resource-type-grammar scheduler-create-schedule-group-client-token-pattern scheduler-get-schedule-group-name-length-bounds scheduler-schedule-group-client-token-length-bounds scheduler-list-schedules-state-filter-enum
Issue-Shape-Id: com.amazonaws.scheduler#AWSChronosService
Issue-Key: scheduler|GetSchedule|2xx->2xx|$.CreationDate
Issue-Key: scheduler|GetSchedule|2xx->2xx|$.LastModificationDate
Issue-Key: scheduler|GetScheduleGroup|2xx->2xx|$.CreationDate
Issue-Key: scheduler|GetScheduleGroup|2xx->2xx|$.LastModificationDate
Issue-Key: scheduler|ListSchedules|2xx->2xx|$.Schedules[*].CreationDate
Issue-Key: scheduler|ListSchedules|2xx->2xx|$.Schedules[*].LastModificationDate
Issue-Commit: c39564a61300ac32937290e90956d4802b73853f

# scheduler: CreationDate and LastModificationDate are serialized with sub-millisecond precision, so the timestamp members fail their wire shape

> _Note: this issue was identified against the code base at commit `c39564a61300ac32937290e90956d4802b73853f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetSchedule

## Description
One fault, reproduced on three different read operations. The fixtures do NOT assert the instant these members carry (the expected value is the shape marker '<shaped-not-asserted>', precisely so a replay's clock may differ) — the divergence is in the SHAPE of the serialized value, not in its clock reading, so this is not a per-run value difference.

Cause 1 of 1: the schedule/schedule-group timestamp members are emitted as an epoch-seconds number carrying microsecond digits, which is not the form AWS serializes.
AWS: EventBridge Scheduler is a restJson1 service and CreationDate / LastModificationDate are plain @timestamp members with no @timestampFormat override (Smithy: GetScheduleOutput$CreationDate/$LastModificationDate, GetScheduleGroupOutput$CreationDate -> scheduler#CreationDate, $LastModificationDate -> scheduler#LastModificationDate, and the same members inside ScheduleSummary/ScheduleGroupSummary returned by ListSchedules). The restJson1 default for a timestamp in a JSON body is epoch-seconds, and AWS emits it with at most millisecond resolution (a whole number of seconds plus up to three fractional digits). Hypothesis: the fixture's shape assertion for these members encodes exactly that epoch-seconds-with-millisecond-precision form, which is why a microsecond-precision value is reported as a value_mismatch against '<shaped-not-asserted>' while the instant itself is never compared.
Emulator: emits a raw floating-point epoch value with six fractional digits (microseconds) for every one of these members, on GetSchedule, GetScheduleGroup and each ListSchedules Schedules[] entry.
Why: a client that round-trips or re-serializes the timestamp, or that compares a date it read back against one AWS produced, sees a precision AWS never emits; SDKs and consumers that parse the fractional part to fixed millisecond width truncate or reject it, and any byte-level or schema-level comparison of the response against the real service fails.
Fix: the response serializer for the scheduler crate's read operations — the shared epoch-seconds timestamp formatter used for CreationDate/LastModificationDate in GetSchedule, GetScheduleGroup and the ListSchedules summaries must round/format to AWS's millisecond resolution instead of dumping the full sub-second float.
Traces: create-schedule-kinesis-partition-key-length-bounds#task#7 (GetSchedule; the same cluster covers 31 steps across 15 schedule fixtures), scheduler-create-schedule-group-client-token-pattern#task#4 (GetScheduleGroup; 3 steps) and scheduler-list-schedules-state-filter-enum#task#8 (ListSchedules, Schedules[0]; 2 steps).

## Evidence
GetSchedule — fixture create-schedule-kinesis-partition-key-length-bounds, step task#7 (status 200 expected and returned):
  $.CreationDate: value_mismatch (expected '<shaped-not-asserted>', got 1795895641.351264)
  $.LastModificationDate: value_mismatch (expected '<shaped-not-asserted>', got 1795895641.351264)
  cluster of 31 affected steps, e.g. scheduler-delete-schedule-name-pattern-rejected#task#7, scheduler-update-schedule-target-arn-length-boundary#task#6.

GetScheduleGroup — fixture scheduler-create-schedule-group-client-token-pattern, step task#4 (status 200):
  $.CreationDate / $.LastModificationDate: value_mismatch (expected '<shaped-not-asserted>', got 1795895432.1689413)
  also scheduler-get-schedule-group-name-length-bounds#task#2, scheduler-schedule-group-client-token-length-bounds#task#2.

ListSchedules — fixture scheduler-list-schedules-state-filter-enum, step task#8 (status 200):
  $.Schedules[0].CreationDate / $.Schedules[0].LastModificationDate: value_mismatch (expected '<shaped-not-asserted>', got 1795895710.4420803)

In every case the status and all other members match; the recorded expectation is a shape, not an instant, so the clock reading is irrelevant — the emitted value carries six fractional digits where AWS emits at most three.

## Steps to Reproduce
1. Boot the emulator and point a scheduler client at it.
2. CreateScheduleGroup a group, then CreateSchedule a schedule in it.
3. Call GetSchedule(Name=<schedule>, GroupName=<group>) and read the raw JSON body: CreationDate and LastModificationDate come back as epoch-seconds floats with microsecond digits (e.g. six fractional digits) instead of AWS's epoch-seconds value with at most millisecond resolution.
4. Call GetScheduleGroup(Name=<group>) and ListSchedules(GroupName=<group>) and read Schedules[].CreationDate / .LastModificationDate — same form on both.
