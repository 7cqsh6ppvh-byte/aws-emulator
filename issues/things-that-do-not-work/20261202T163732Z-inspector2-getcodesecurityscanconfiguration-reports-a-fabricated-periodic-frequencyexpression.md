Issue-Source: trace-sweep-divergence
Issue-Trace: inspector2-code-security-scan-configuration-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: inspector2-code-security-scan-configuration-lifecycle
Issue-Shape-Id: com.amazonaws.inspector2#Inspector2
Issue-Key: inspector2|GetCodeSecurityScanConfiguration|2xx->2xx|$.configuration.periodicScanConfiguration.frequencyExpression
Issue-Commit: 796dadce57132ccde825a794008b97c58e987829

# inspector2 GetCodeSecurityScanConfiguration reports a fabricated periodic frequencyExpression

> _Note: this issue was identified against the code base at commit `796dadce57132ccde825a794008b97c58e987829`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCodeSecurityScanConfiguration

## Description
Cause 1 of 1: GetCodeSecurityScanConfiguration returns a periodic schedule expression the caller never configured, synthesized from the random UUID of the minted scan-configuration ARN, so the value reported for $.configuration.periodicScanConfiguration.frequencyExpression does not match the recorded response at that path.

AWS: recorded behavior only for the value reported on the read. Smithy (services/service-com-amazonaws-inspector2-inspector2/smithy-model/com-amazonaws-inspector2-inspector2.json): GetCodeSecurityScanConfiguration POST /codesecurity/scan-configuration/get, 200, output member `configuration` -> CodeSecurityScanConfiguration; CodeSecurityScanConfiguration$periodicScanConfiguration -> PeriodicScanConfiguration with members `frequency` (PeriodicScanFrequency: WEEKLY | MONTHLY | NEVER) and `frequencyExpression` (FrequencyExpression, string @length 1..256, documented as "The schedule expression for periodic scans, in cron format"). The only thing the model states about a missing expression is on PeriodicScanConfiguration$frequency: "If you don't provide the frequencyExpression Amazon Inspector chooses day for the scan to run. If you provide the frequencyExpression, the schedule must match the specified frequency." The model does NOT state that the read reports a service-chosen expression, nor what text it would have; the recorded fixture response is the authority for the value, and the replay asserts that member (the fixture records it as a shaped, non-asserted value) and the emulator's answer fails that assertion.

Emulator: the replayed read answered 200 with $.configuration.periodicScanConfiguration.frequencyExpression = 'cron(0 0 ? * WED *)' where the fixture's expectation for that member is '<shaped-not-asserted>' — reported by the replay as value_mismatch. The value is manufactured, not round-tripped: crate::state::stored_code_security_scan_configuration() fills in `frequency_expression` when the create request left it absent, by calling chosen_frequency_expression(frequency, configuration_id) where configuration_id is the last segment (the random UUID) of the ARN minted for that configuration; that helper hashes the id to an index into SCAN_DAYS_OF_WEEK (SUN..SAT) for WEEKLY and into 1..28 for MONTHLY, at the fixed time-of-day 0 0. GetCodeSecurityScanConfiguration then clones that stored configuration straight into its output. Because the day is a hash of a freshly minted random UUID, the expression the emulator reports for the same request differs from run to run and matches no value a client or a recording can predict.

Why: a client that reads back a code security scan configuration to show or to re-apply its schedule (for example, a UI that renders the scan schedule, or a tool that round-trips Get -> Update) sees a cron expression naming a day of the week that it never configured and that is unstable across emulator runs. Configuration-as-code or assertion-based tests that compare the configuration they created with the configuration the service reports fail, and a diff-based reconciler sees a permanent, drifting difference. The response's status (200) and overall shape are right; only the value of this member is wrong.

Fix: the read's state/rendering path for the periodic schedule — crate::state::stored_code_security_scan_configuration() / chosen_frequency_expression() in the inspector2 crate's state, which GetCodeSecurityScanConfiguration's handler renders unchanged. Stop deriving the member from the minted ARN's random UUID: report the member as the recorded response does for a configuration created with a frequency and no expression (either leave `frequencyExpression` absent, since no value the caller supplied or the model specifies exists, or populate it from a rule that is a function of the request alone so it is stable across runs). A caller-supplied expression must keep being echoed verbatim.

Not covered by any open issue: the open inspector2 issues are the four control-plane reads answering NotImplemented, the ListFindingAggregations enum ValidationException message, the ResetEncryptionKey stub, and the cloudformation/inspector2 CreateStack resource-type refusal — none of them concerns the value GetCodeSecurityScanConfiguration reports for a stored periodic schedule.

Traces: inspector2-code-security-scan-configuration-lifecycle#task#2 (GetCodeSecurityScanConfiguration, expected 200 / actual 200, $.configuration.periodicScanConfiguration.frequencyExpression value_mismatch).

## Evidence
Replay of fixture inspector2-code-security-scan-configuration-lifecycle, step task#2 (service inspector2, operation GetCodeSecurityScanConfiguration), verdict mismatch:
  expected status 200, actual status 200
  detail: $.configuration.periodicScanConfiguration.frequencyExpression: value_mismatch (expected '<shaped-not-asserted>', got 'cron(0 0 ? * WED *)')
  divergence_key: service=inspector2|GetCodeSecurityScanConfiguration|status=200->200|keys=$.configuration.periodicScanConfiguration.frequencyExpression
  affected: inspector2-code-security-scan-configuration-lifecycle#task#2 (1 step)

Expected: the read reports the periodic schedule as the recorded response does for a configuration created with a `frequency` and no `frequencyExpression` — the member is not a value fabricated per run.
Actual: the read reports frequencyExpression = 'cron(0 0 ? * WED *)'. The 'WED' comes from hashing the random UUID at the end of the ARN the create minted (chosen_frequency_expression -> SCAN_DAYS_OF_WEEK index), and '0 0' from the fixed CHOSEN_SCHEDULE_TIME_OF_DAY, so the day moves with every newly minted configuration ARN. The literal 'WED' and the particular ARN of this run are per-run fill-ins, not requirements; the requirement at issue is that the member's value be the caller's expression or the recorded one, not one derived from a minted id.

## Steps to Reproduce
1. Start the emulator from this checkout (cargo run -p aws-emulator-router) and point an AWS SDK/CLI at it.
2. Replay fixture inspector2-code-security-scan-configuration-lifecycle: CreateCodeSecurityScanConfiguration with a configuration whose periodicScanConfiguration names a `frequency` (WEEKLY) and NO `frequencyExpression`, plus the required ruleSetCategories; keep the returned scanConfigurationArn.
3. Call GetCodeSecurityScanConfiguration with that ARN (step task#2) — POST /codesecurity/scan-configuration/get.
4. Inspect $.configuration.periodicScanConfiguration.frequencyExpression in the 200 response: the emulator returns a cron expression such as 'cron(0 0 ? * WED *)' instead of the member the recorded response carries at that path, and repeating steps 2-3 yields a different day of the week because the value is hashed from the newly minted ARN's UUID.
