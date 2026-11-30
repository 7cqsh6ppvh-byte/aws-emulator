Issue-Source: trace-sweep-divergence
Issue-Trace: kinesis-enhanced-monitoring-shard-level-metrics-count-bounds
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kinesis-enhanced-monitoring-shard-level-metrics-count-bounds
Issue-Shape-Id: com.amazonaws.kinesis#Kinesis_20131202
Issue-Key: kinesis|EnableEnhancedMonitoring|4xx->4xx|$.message
Issue-Commit: a0d4f0f1d4599d430228adb06248a45e4285f3a4

# Kinesis EnableEnhancedMonitoring length refusal drops the rejected value AWS echoes

> _Note: this issue was identified against the code base at commit `a0d4f0f1d4599d430228adb06248a45e4285f3a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
EnableEnhancedMonitoring

## Description
One root cause: the ValidationException message Kinesis serves when EnableEnhancedMonitoring is called with an EMPTY ShardLevelMetrics list omits the rendered value that AWS includes for this member. The emulator reaches the right decision, the right HTTP status (400) and the right error code (ValidationException), but renders the constraint sentence in its value-free form.

=== Cause 1 of 1: the shardLevelMetrics minimum-length refusal omits the rejected collection ===
AWS: Smithy: EnableEnhancedMonitoring.ShardLevelMetrics @required, target MetricsNameList (list, @length min 1 max 7); the operation binds InvalidArgumentException / LimitExceededException / ResourceInUseException / ResourceNotFoundException / AccessDeniedException (all client errors, HTTP 400), and the awsJson1_1 request validator answers a constraint violation with ValidationException (400). Recorded behavior: HTTP 400, message "1 validation error detected: Value '[]' at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1". The FIXED text of this template is "1 validation error detected: Value " + " at '" + "' failed to satisfy constraint: Member must have length greater than or equal to "; the VARIABLE parts are (a) the rendered form of the rejected collection, quoted — for an empty list that renders as '[]' — (b) the wire member name as the protocol names it, lower-camel 'shardLevelMetrics', and (c) the modelled minimum from @length min, here 1. Only the member name and the minimum are model-derived; the quoted segment is the request's own value, so it is a template slot, not a literal.
Emulator: same status and same code, but the message is rendered WITHOUT the value slot: "1 validation error detected: Value at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1" — the "Value " is followed directly by "at '", so the quoted collection is missing entirely.
Why: whether the rejected value is echoed is a per-member property of AWS's constraint-violation renderer, not a global policy, and clients, CLI users and log scrapers that match or parse AWS's constraint sentence for this member see a sentence one segment short. A caller that extracts the offending value from the diagnostic gets nothing. Note this is the INVERSE of the defect in open issue 20261127T132625Z-kinesis-refusal-responses-echo-values-patterns-and-codes.md: there (its cause 2, ListChannels.streamFilter) the emulator echoes a value AWS omits. That issue does NOT cover this member — it carries neither this operation nor this replay key — so a renderer change that merely stops interpolating values everywhere will fix that issue and leave this one broken, and vice versa. The value-echo decision must be driven per member/shape.
Fix: the shared constraint-violation message renderer behind the awsJson1_1 request validator, list minimum-length branch, as invoked from EnableEnhancedMonitoring's input validation — it must emit the value-bearing form for this member instead of the value-free form.
Traces: kinesis-enhanced-monitoring-shard-level-metrics-count-bounds#task#3.

## Evidence
Cause 1 — fixture kinesis-enhanced-monitoring-shard-level-metrics-count-bounds, step task#3, operation EnableEnhancedMonitoring, service kinesis. Status 400 expected and 400 observed (so the decision and classification agree); divergence is on $.message, verdict mismatch:
  expected: "1 validation error detected: Value '[]' at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1"
  actual:   "1 validation error detected: Value at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1"
Fixed text of the template: "1 validation error detected: Value <value> at '<member>' failed to satisfy constraint: Member must have length greater than or equal to <min>". Variable parts: <value> = the rendered, quoted request value ('[]' in this recording because the request sent an empty list), <member> = the wire member name 'shardLevelMetrics', <min> = the modelled @length min, 1. The emulator omits <value> and the space that follows it. This cluster has one member (affected_count 1) and is marked neither stub-blocked nor owned by an open issue.

## Steps to Reproduce
1. Boot the emulator and POST to the Kinesis data endpoint with header X-Amz-Target: Kinesis_20131202.EnableEnhancedMonitoring and body {"StreamName": "<an existing stream>", "ShardLevelMetrics": []} (equivalently kinesis.enable_enhanced_monitoring(StreamName=..., ShardLevelMetrics=[])).
2. Read the response status, $.__type and $.message. Expect HTTP 400, ValidationException, and the message "1 validation error detected: Value '[]' at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1".
3. Observe instead "1 validation error detected: Value at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1" — the quoted rejected value is missing.
4. Re-replay the wire fixture named in Issue-Trace/Issue-Step (kinesis-enhanced-monitoring-shard-level-metrics-count-bounds#task#3) to confirm the fix, and re-replay the fixtures of open issue 20261127T132625Z-kinesis-refusal-responses-echo-values-patterns-and-codes.md as well, to confirm the per-member value-echo decision did not regress the members where AWS omits the value.
