Issue-Source: trace-sweep-divergence
Issue-Trace: inspector2-code-security-scan-configuration-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: inspector2-code-security-scan-configuration-lifecycle
Issue-Shape-Id: com.amazonaws.inspector2#Inspector2
Issue-Key: inspector2|GetCodeSecurityScanConfiguration|2xx->2xx|$.configuration.periodicScanConfiguration.frequencyExpression
Issue-Commit: 0bc879de699afce18ca0a0b48d76aa47b4d6bcbc

# inspector2 GetCodeSecurityScanConfiguration reports a synthesized periodic frequencyExpression the create never sent

> _Note: this issue was identified against the code base at commit `0bc879de699afce18ca0a0b48d76aa47b4d6bcbc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCodeSecurityScanConfiguration

## Description
Cause 1 of 1: GetCodeSecurityScanConfiguration invents `configuration.periodicScanConfiguration.frequencyExpression` for a configuration whose create carried a `frequency` but no `frequencyExpression`.

AWS: Smithy: GetCodeSecurityScanConfiguration (POST /codesecurity/scan-configuration/get, success 200) returns `configuration` -> `CodeSecurityScanConfiguration`; `CodeSecurityScanConfiguration.periodicScanConfiguration` -> `PeriodicScanConfiguration`, whose members are `frequency` (`PeriodicScanFrequency`: WEEKLY | MONTHLY | NEVER) and `frequencyExpression` (`FrequencyExpression`, @length 1..256, "The schedule expression for periodic scans, in cron format"). Both members are OPTIONAL — neither carries @required and neither carries a @default — so `frequencyExpression` is a member AWS may legitimately omit from the rendered configuration. `PeriodicScanFrequency` has no modeled bearing on whether the member is emitted. Recorded behavior: in the recorded response for this step the `configuration.periodicScanConfiguration.frequencyExpression` path carries no asserted value at all — the recorded configuration echoes back the periodic settings the create sent, and the create sent a frequency only. The doc note on `PeriodicScanFrequency`-bearing `frequency` ("If you don't provide the frequencyExpression Amazon Inspector chooses day for the scan to run") describes the day the service internally schedules the scan on; it does not state that the chosen day is surfaced back as a `frequencyExpression` on the read, and the recording does not show one. Hypothesis: the real service keeps the chosen day in its scheduler and only reports `frequencyExpression` when a caller supplied one.

Emulator: the read answers 200 with an extra populated member — `$.configuration.periodicScanConfiguration.frequencyExpression` set to a cron expression in the weekly form `cron(<minute> <hour> ? * <DAY_OF_WEEK> *)` (the replay observed `cron(0 0 ? * WED *)`). The value is manufactured, not echoed: the create stored a frequency-only periodic block, and the emulator back-fills an expression whose day-of-week is derived from a hash of the configuration's own id, so every read of that configuration reports a schedule string the caller never set. Status and all other members match; the divergence is confined to this one member being present with a value.

Why: a client that round-trips this configuration is misled in two ways. Reading it back, a client comparing returned state against its desired state sees permanent drift on `frequencyExpression` it can never reconcile, because it never asked for an expression. Worse, the obvious round-trip — Get, mutate, UpdateCodeSecurityScanConfiguration (whose `configuration` member is @required, so the whole structure must be resent) — now re-submits the synthesized expression as if the caller chose it, and the model's own rule that "if you provide the frequencyExpression, the schedule must match the specified frequency" turns an emulator-invented expression into a validation hazard the instant the client also changes `frequency`. Infrastructure-as-code and drift-detection clients built against AWS, where the member is absent, diverge from the emulator on the very first read.

Fix: the inspector2 state layer, not the read handler — the read is a faithful echo of the stored record. The back-fill lives in `stored_code_security_scan_configuration`, which takes the periodic block as sent and replaces an absent `frequency_expression` with `chosen_frequency_expression(frequency, configuration_id)`; `chosen_frequency_expression` is what formats the weekly/monthly cron from a hashed day index. Store and report the periodic settings exactly as the request carried them, leaving `frequencyExpression` absent when no expression was sent, and keep any service-chosen scan day internal to scheduling rather than rendering it into the configuration. The same back-fill is on the path of every operation that stores a `CodeSecurityScanConfiguration`, so the create and the update round-trip are fixed by the same change.

Traces: fixture inspector2-code-security-scan-configuration-lifecycle, step task#2 (GetCodeSecurityScanConfiguration, 200 vs 200, key $.configuration.periodicScanConfiguration.frequencyExpression). No open inspector2 issue covers this: the open issues are the four NotImplemented control-plane reads, the ListFindingAggregations enum ValidationException message, the ResetEncryptionKey stub, and the cloudformation CreateStack resource-type refusal.

## Evidence
Replay divergence (verdict=mismatch, divergence_key service=inspector2|GetCodeSecurityScanConfiguration|status=200->200|keys=$.configuration.periodicScanConfiguration.frequencyExpression):

  fixture_id: inspector2-code-security-scan-configuration-lifecycle
  step_key:   task#2
  operation:  GetCodeSecurityScanConfiguration
  expected_status: 200   actual_status: 200
  detail: $.configuration.periodicScanConfiguration.frequencyExpression: value_mismatch (expected '<shaped-not-asserted>', got 'cron(0 0 ? * WED *)')
  affected: inspector2-code-security-scan-configuration-lifecycle#task#2 (affected_count 1)

Expected (AWS, recorded): the 200 response's configuration.periodicScanConfiguration asserts no frequencyExpression — the member is not part of the recorded configuration for a scan configuration created with a frequency and no expression.

Actual (emulator): the 200 response's configuration.periodicScanConfiguration carries frequencyExpression with a synthesized weekly cron string. In the recorded run the value was 'cron(0 0 ? * WED *)'; that literal is NOT the requirement — the fixed part of the template is the cron wrapper and the wildcard fields `? * <day> *`, while the minute, hour and day-of-week are values the emulator picks (hour/minute from a fixed constant, day-of-week from a hash of the configuration id), so the string varies per configuration. The defect is the member being emitted at all.

Model evidence (smithy_query on services/service-com-amazonaws-inspector2-inspector2/smithy-model/com-amazonaws-inspector2-inspector2.json):
  - GetCodeSecurityScanConfiguration: output { scanConfigurationArn, name, configuration -> CodeSecurityScanConfiguration, level, scopeSettings, createdAt, lastUpdatedAt, tags }, http { POST /codesecurity/scan-configuration/get, code 200 }
  - PeriodicScanConfiguration: members frequency (PeriodicScanFrequency, OPTIONAL) and frequencyExpression (FrequencyExpression, @length 1..256, OPTIONAL) — no @required, no @default on either
  - PeriodicScanFrequency values: WEEKLY | MONTHLY | NEVER
  - UpdateCodeSecurityScanConfiguration: input configuration -> CodeSecurityScanConfiguration is @required, so a client round-tripping the read must resend the whole structure, synthesized member included

Emulator code (citations only): services/service-com-amazonaws-inspector2-inspector2/src/state.rs — `stored_code_security_scan_configuration` (~lines 854-872) back-fills `periodic.frequency_expression` via `chosen_frequency_expression`; `chosen_frequency_expression` (~lines 764-789) formats the weekly `cron(... ? * <day> *)` / monthly `cron(... <dom> * ? *)` forms from `chosen_schedule_day_index` (~line 730). services/service-com-amazonaws-inspector2-inspector2/src/ops/get_code_security_scan_configuration.rs:197 returns `stored.configuration.clone()` unchanged, and services/.../src/ops/create_code_security_scan_configuration.rs:232 is where the back-fill is applied on store.

## Steps to Reproduce
1. Replay fixture `inspector2-code-security-scan-configuration-lifecycle` against the emulator and stop at step `task#2`.
2. Equivalently, by hand against the emulator's inspector2 endpoint:
   a. POST /codesecurity/scan-configuration/create (CreateCodeSecurityScanConfiguration) with a name, a level, and a configuration whose `ruleSetCategories` is set and whose `periodicScanConfiguration` carries ONLY `frequency` (e.g. WEEKLY) and NO `frequencyExpression`. Keep the returned `scanConfigurationArn`.
   b. POST /codesecurity/scan-configuration/get (GetCodeSecurityScanConfiguration) with that `scanConfigurationArn`.
3. Inspect `$.configuration.periodicScanConfiguration` in the 200 response body.
   - AWS / recorded: no `frequencyExpression` member is present; the periodic block reports just the frequency that was sent.
   - Emulator: `frequencyExpression` is present, holding a cron expression the create never sent (weekly form `cron(<min> <hour> ? * <DAY> *)`; the recorded run showed `cron(0 0 ? * WED *)`).
4. Repeat step 2 with `frequency` MONTHLY to see the same back-fill in the monthly form `cron(<min> <hour> <dayOfMonth> * ? *)`, and with `frequency` NEVER to see no member emitted — confirming the member's presence is driven by the emulator's synthesized schedule rather than by the request.
5. Round-trip it: feed the Get response's `configuration` straight into POST /codesecurity/scan-configuration/update (its `configuration` is required) and observe that the synthesized expression is now submitted as a caller-chosen schedule.
