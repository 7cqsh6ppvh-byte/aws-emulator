Issue-Source: trace-sweep-divergence
Issue-Trace: inspector2-code-security-scan-configuration-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: inspector2-code-security-scan-configuration-lifecycle
Issue-Shape-Id: com.amazonaws.inspector2#Inspector2
Issue-Key: inspector2|GetCodeSecurityScanConfiguration|2xx->2xx|$.configuration.periodicScanConfiguration.frequencyExpression
Issue-Commit: a4da86c9ef98cd0141c8fc372724cdb7d926ce68

# inspector2 GetCodeSecurityScanConfiguration invents a periodic frequencyExpression the configuration was never given

> _Note: this issue was identified against the code base at commit `a4da86c9ef98cd0141c8fc372724cdb7d926ce68`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCodeSecurityScanConfiguration

## Description
Cause 1 of 1: GetCodeSecurityScanConfiguration reports a periodic scan schedule the configuration was never configured with.

AWS: Smithy: GetCodeSecurityScanConfiguration (POST /codesecurity/scan-configuration/get, http 200) returns `configuration` of shape CodeSecurityScanConfiguration, whose optional member `periodicScanConfiguration` is a PeriodicScanConfiguration with the two optional members `frequency` (enum PeriodicScanFrequency: WEEKLY | MONTHLY | NEVER) and `frequencyExpression` (FrequencyExpression, @length 1..256, "The schedule expression for periodic scans, in cron format"). The `frequency` member's documentation says only that "If you don't provide the frequencyExpression Amazon Inspector chooses day for the scan to run" — the model nowhere states that a self-chosen schedule is materialized into the configuration and reported back on a read. Recorded behavior only for what the read carries: in the recorded AWS response for this lifecycle (configuration created naming the periodic `frequency` and no `frequencyExpression`), the read's `$.configuration.periodicScanConfiguration` carries NO asserted value at `frequencyExpression` — the recorded response does not present a cron expression at that path, so a read echoes back the periodic settings as the caller sent them. Status and shape of the read otherwise agree: both sides are HTTP 200, no error code is involved.

Emulator: the replayed read answers HTTP 200 but adds `$.configuration.periodicScanConfiguration.frequencyExpression` with a cron expression the emulator picked itself — replay reports `value_mismatch (expected '<shaped-not-asserted>', got 'cron(0 0 ? * WED *)')`. The value is synthesized when the configuration is STORED, not when it is read: `stored_code_security_scan_configuration` (services/service-com-amazonaws-inspector2-inspector2/src/state.rs, around line 854) fills `periodic.frequency_expression` from `chosen_frequency_expression` (same file, around line 764) whenever the periodic settings name a frequency but no expression, deriving the day of week/month from the configuration's ARN id, so every read of such a configuration reports a cron expression. In the general case only the day varies — the minute/hour are fixed at `0 0` and the remaining fields are wildcards — so the reported value is of the form `cron(0 0 ? * <DAY> *)` for WEEKLY and `cron(0 0 <day-of-month> * ? *)` for MONTHLY. The day is a function of the configuration's randomly minted ARN uuid, so the value also differs run to run for the same request sequence.

Why: a client that reads a code security scan configuration sees a schedule it never set. Code that renders or diffs the configuration reports a weekly cron on a configuration whose schedule the caller deliberately left to the service, and configuration-management code that round-trips a read into UpdateCodeSecurityScanConfiguration (whose `configuration` member is required and is submitted whole) now PINS the service-chosen schedule as a caller-supplied `frequencyExpression`, permanently freezing a schedule that on AWS stays the service's to choose. Drift detectors comparing a stored desired state (frequency only) against the read see a spurious difference on every poll, and because the derived day moves with the configuration's id the difference is not even stable.

Fix: the periodic settings must be stored and rendered as sent — do not fill in a schedule the request did not carry. That belongs in the state helper that normalizes a configuration on store (`stored_code_security_scan_configuration`, and the chosen-schedule derivation `chosen_frequency_expression` it calls) and in the GetCodeSecurityScanConfiguration handler's rendering of the stored record's `configuration`; the create/update paths that persist a CodeSecurityScanConfiguration go through the same helper and must change with it. Nothing else in the read diverges, so only the `frequencyExpression` fill-in is at issue. Note the three open inspector2 issues (NotImplemented control-plane reads, the ListFindingAggregations enum message, the ResetEncryptionKey stub) — none of them covers this read's response body.

Traces: inspector2-code-security-scan-configuration-lifecycle#task#2 (GetCodeSecurityScanConfiguration, expected 200 / actual 200, body key `$.configuration.periodicScanConfiguration.frequencyExpression`).

## Evidence
Replay cluster (verdict=mismatch, divergence_key `service=inspector2|GetCodeSecurityScanConfiguration|status=200->200|keys=$.configuration.periodicScanConfiguration.frequencyExpression`):

  fixture: inspector2-code-security-scan-configuration-lifecycle
  step:    task#2
  expected_status: 200, actual_status: 200
  detail:  $.configuration.periodicScanConfiguration.frequencyExpression: value_mismatch (expected '<shaped-not-asserted>', got 'cron(0 0 ? * WED *)')
  affected: inspector2-code-security-scan-configuration-lifecycle#task#2 (1)
  stub_path: (none), owned_by: (none)

Expected (recorded AWS): HTTP 200; `configuration.periodicScanConfiguration` carries no value at `frequencyExpression` for a configuration created with the periodic `frequency` only.
Actual (emulator): HTTP 200; `configuration.periodicScanConfiguration.frequencyExpression` present, holding a self-derived cron expression. In the recorded run the literal was `cron(0 0 ? * WED *)`; of that string the fixed part is the emulator's template `cron(0 0 ? * <DAY> *)` (minute/hour pinned to `0 0`, day-of-month `?`, month `*`, year `*`) and `WED` is a per-configuration value derived from the configuration's minted ARN id — it is not a requirement and varies per run.
No error code or message is involved: both sides are 200 and the divergence is the extra body member.

Model evidence: smithy_query(query="operation", operation="GetCodeSecurityScanConfiguration") — output members scanConfigurationArn/name/configuration/level/scopeSettings/createdAt/lastUpdatedAt/tags, http {POST, /codesecurity/scan-configuration/get, 200}. smithy_query(query="shape", shape="PeriodicScanConfiguration,CodeSecurityScanConfiguration,PeriodicScanFrequency") — `frequencyExpression` optional, @length 1..256, cron format; `frequency` doc: "If you don't provide the frequencyExpression Amazon Inspector chooses day for the scan to run. If you provide the frequencyExpression, the schedule must match the specified frequency."

Emulator source: services/service-com-amazonaws-inspector2-inspector2/src/state.rs — `chosen_frequency_expression` (~line 764) builds `cron({minute} {hour} ? * {day_of_week} *)` / `cron({minute} {hour} {day_of_month} * ? *)` from `chosen_schedule_day_index(configuration_id, ..)`; `stored_code_security_scan_configuration` (~line 854) applies it on store via `periodic.frequency_expression.take().or_else(..)`.

## Steps to Reproduce
1. Build and start the emulator from this checkout (cargo run -p aws-emulator-router) and point an SDK/CLI at it.
2. Replay the wire fixture `inspector2-code-security-scan-configuration-lifecycle` — or reproduce it by hand:
   a. CreateCodeSecurityScanConfiguration with a name, `level`, and a `configuration` whose `ruleSetCategories` is non-empty and whose `periodicScanConfiguration` names `frequency` (e.g. WEEKLY) and OMITS `frequencyExpression`; keep the returned `scanConfigurationArn`.
   b. Call GetCodeSecurityScanConfiguration with that `scanConfigurationArn` (step `task#2` of the fixture).
3. Inspect the 200 response body at `$.configuration.periodicScanConfiguration`. The emulator returns a `frequencyExpression` (a `cron(0 0 ? * <DAY> *)` string derived from the configuration's ARN id); the recorded AWS response carries no value at that path, so the key must be absent when the caller supplied none.
4. Re-run with a fresh emulator to see the derived day change while the request sequence is identical.
