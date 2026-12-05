Issue-Source: trace-sweep-divergence
Issue-Trace: logs-delete-log-anomaly-detector-arn-pattern
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: logs-delete-log-anomaly-detector-arn-pattern
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs|DeleteLogAnomalyDetector|4xx->4xx|$.message
Issue-Key: logs|DeleteLogAnomalyDetector|4xx->4xx|$.__type
Issue-Commit: 702d618c477bb977c4cb91f3f2903fbc9e9ff1dd

# logs DeleteLogAnomalyDetector validates anomalyDetectorArn with the model's generic pattern instead of AWS's anomaly-detector ARN pattern

> _Note: this issue was identified against the code base at commit `702d618c477bb977c4cb91f3f2903fbc9e9ff1dd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteLogAnomalyDetector

## Description
This issue bundles 2 net-new causes, both of them the same root defect in DeleteLogAnomalyDetector's input validation: the emulator validates `anomalyDetectorArn` against the Smithy model's permissive member pattern and then falls through to a state lookup, where AWS validates it against the anomaly-detector ARN pattern and refuses before any lookup. Both causes must be closed; each is listed with its own fixture and step, and the second is named in trace_ids.

Cause 1 of 2 — the refusal message quotes the wrong pattern. Fixture logs-delete-log-anomaly-detector-arn-pattern, step task#3.
AWS: refuses a malformed anomalyDetectorArn with HTTP 400 and the standard single-constraint validation message, quoting the anomaly-detector ARN regex: "1 validation error detected: Value at 'anomalyDetectorArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws:logs:[a-z0-9-]+:\\d{12}:anomaly-detector:[a-zA-Z0-9-]+". Fixed text is everything but the member path and the quoted pattern; the variable part is the member name ('anomalyDetectorArn') taken from the request shape — the pattern itself is fixed for this member. Smithy: DeleteLogAnomalyDetector.anomalyDetectorArn -> AnomalyDetectorArn, @required, @length min 1, @pattern ^[\w#+=/:,.@-]*$; errors InvalidParameterException (400), ResourceNotFoundException (400), OperationAbortedException (400), ServiceUnavailableException (500). The model's member pattern is the generic tag-ish one; that AWS enforces the stricter anomaly-detector ARN pattern on this member and reports THAT pattern in the message is recorded behavior only (fixture step task#3 records status 400 with the message above).
Emulator: answers 400, but with "1 validation error detected: Value at 'anomalyDetectorArn' failed to satisfy constraint: Member must satisfy regular expression pattern: [\\w#+=/:,.@-]*" — it echoes the model's generic member pattern (and drops the ^...$ anchors), so the refusal names a constraint the value did not actually violate.
Why: the validation message is the only thing that tells a caller what shape the value must have. A client (or a human) reading the emulator's refusal is told the value must match [\w#+=/:,.@-]* — which the submitted value already does — so the refusal is unactionable, and any client that asserts on, logs or parses AWS's refusal text sees a different constraint than production emits.
Fix: DeleteLogAnomalyDetector's input validation in the CloudWatch Logs service (service-com-amazonaws-cloudwatchlogs-logs-20140328) — the anomalyDetectorArn check must apply the anomaly-detector ARN pattern and report that pattern in the standard one-error validation message, rather than reflecting the model's member @pattern.

Cause 2 of 2 — a non-conforming ARN is answered with the wrong error type entirely. Fixture logs-delete-log-anomaly-detector-arn-pattern, step task#4.
AWS: an ARN that is ARN-shaped but does not match ^arn:aws:logs:[a-z0-9-]+:\\d{12}:anomaly-detector:[a-zA-Z0-9-]+ (for example because the detector-id segment contains a character outside [a-zA-Z0-9-]) is still a validation failure: HTTP 400, `__type` InvalidParameterException, message "1 validation error detected: Value at 'anomalyDetectorArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws:logs:[a-z0-9-]+:\\d{12}:anomaly-detector:[a-zA-Z0-9-]+". Validation precedes existence: AWS never looks the detector up. Smithy: InvalidParameterException "A parameter is specified incorrectly" (client, 400) and ResourceNotFoundException "The specified resource does not exist" (client, 400) are both modeled on this operation; which one applies is recorded behavior only, and the fixture records InvalidParameterException.
Emulator: answers 400 with `__type` ResourceNotFoundException and message "The specified ARN does not exist or already deleted : <arn>" — it accepts the value as well-formed (because the loose model pattern matches), then reports the state lookup's miss. Fixed text of that emulator message is "The specified ARN does not exist or already deleted : " with the request's ARN appended.
Why: the error CODE drives client control flow. A caller distinguishing "I sent a bad ARN" (InvalidParameterException — do not retry, fix the request) from "the detector is gone" (ResourceNotFoundException — treat delete as idempotent/already done) gets the opposite answer: idempotent-delete wrappers will swallow a genuinely malformed ARN as a successful no-op, and cleanup code will never surface the typo. It also means a non-conforming ARN that happens to collide with stored state could be acted on instead of refused.
Fix: same component as cause 1 — DeleteLogAnomalyDetector's validation must run the ARN-pattern check and raise InvalidParameterException before the handler consults the anomaly-detector state; only a value that passes the pattern may reach the lookup and produce ResourceNotFoundException. Related but not covering: 20261203T055052Z-logs-3-net-new-causes-createloganomalydetector-s-empty.md covers CreateLogAnomalyDetector's empty-name refusal clauses, a different operation and message; no open issue carries this operation's replay key (owned_by was empty for both clusters).

## Evidence
Both causes come from fixture `logs-delete-log-anomaly-detector-arn-pattern` (service logs, operation DeleteLogAnomalyDetector, verdict mismatch, owned_by empty).

Cause 1 — step task#3; expected status 400, actual 400.
  detail: $.message: value_mismatch
    expected: "1 validation error detected: Value at 'anomalyDetectorArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws:logs:[a-z0-9-]+:\\d{12}:anomaly-detector:[a-zA-Z0-9-]+"
    actual:   "1 validation error detected: Value at 'anomalyDetectorArn' failed to satisfy constraint: Member must satisfy regular expression pattern: [\\w#+=/:,.@-]*"
  The diverging part is the quoted regex (and the missing anchors); the surrounding sentence and the member path are the fixed text AWS emits for a single-error validation refusal.

Cause 2 — step task#4; expected status 400, actual 400.
  detail: $.__type: value_mismatch (expected 'InvalidParameterException', got 'ResourceNotFoundException')
          $.message: value_mismatch (expected "1 validation error detected: Value at 'anomalyDetectorArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws:logs:[a-z0-9-]+:\\d{12}:anomaly-detector:[a-zA-Z0-9-]+", got 'The specified ARN does not exist or already deleted : arn:aws:logs:us-west-2:000000000000:anomaly-detector:detector_id')
  The ARN in the actual message is the request's own value (the recording's region/account are environment values, not requirements); what is required is the error code InvalidParameterException and the validation message template above.

Smithy backing (services/service-com-amazonaws-cloudwatchlogs-logs-20140328): DeleteLogAnomalyDetector input anomalyDetectorArn @required @length{min:1} @pattern ^[\w#+=/:,.@-]*$; modeled errors InvalidParameterException/OperationAbortedException/ResourceNotFoundException (400) and ServiceUnavailableException (500); output Unit.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus); fixture `logs-delete-log-anomaly-detector-arn-pattern` steps task#3 and task#4 both report mismatch.
2. Cause 1 by hand: call DeleteLogAnomalyDetector with an anomalyDetectorArn that is not an anomaly-detector ARN (e.g. a bare non-ARN token). Expect 400 with message "1 validation error detected: Value at 'anomalyDetectorArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws:logs:[a-z0-9-]+:\\d{12}:anomaly-detector:[a-zA-Z0-9-]+"; observe the emulator quoting [\\w#+=/:,.@-]* instead.
3. Cause 2 by hand: call DeleteLogAnomalyDetector with an ARN-shaped value whose detector-id segment breaks [a-zA-Z0-9-] (e.g. arn:aws:logs:<region>:<account>:anomaly-detector:detector_id, note the underscore). Expect 400 __type InvalidParameterException with the same validation message; observe the emulator answering __type ResourceNotFoundException and "The specified ARN does not exist or already deleted : <arn>".
4. Confirm validation ordering: with no anomaly detectors in state, a conforming-but-absent ARN must still give ResourceNotFoundException, while a non-conforming ARN must give InvalidParameterException regardless of state.
5. Re-replay fixture `logs-delete-log-anomaly-detector-arn-pattern` and confirm both task#3 and task#4 pass before closing.
