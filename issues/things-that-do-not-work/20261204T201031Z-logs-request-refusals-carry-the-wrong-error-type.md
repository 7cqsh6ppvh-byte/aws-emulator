Issue-Source: trace-sweep-divergence
Issue-Trace: logs-associate-kms-key-resource-identifier-length-floor
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: logs-associate-kms-key-resource-identifier-length-floor logs-list-log-anomaly-detectors-filter-arn-pattern-invalid logs-delivery-tag-value-length-bound logsdslogtype-delivery-source-log-type-length-bound
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs|AssociateKmsKey|4xx->4xx|$.message
Issue-Key: logs|ListLogAnomalyDetectors|4xx->4xx|$.message
Issue-Key: logs|CreateDelivery|4xx->4xx|$.message
Issue-Key: logs|PutDeliverySource|4xx->4xx|$.message
Issue-Related: 20261128T021229Z-logs-pre-flight-refusals-are-answered-as-resourcenotfoundexception.md
Issue-Commit: d2984a87a201b7836aef6ce7dde001992451cf52

# logs request refusals carry the wrong error type and the wrong refusal text across five operations

> _Note: this issue was identified against the code base at commit `d2984a87a201b7836aef6ce7dde001992451cf52`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateKmsKey

## Description
FIVE net-new causes (Cause 1 of 5 .. Cause 5 of 5), all in the logs refusal path: every one of them answers the correct HTTP status (400) but picks the wrong modeled error shape and/or renders a refusal message CloudWatch Logs does not serve. A fixer must close all five; each has its own fixture and step listed under its Traces line.

=== Cause 1 of 5: AssociateKmsKey rejects a non-ARN resourceIdentifier with the wrong error shape and emulator-authored text (fixture logs-associate-kms-key-resource-identifier-length-floor, step task#4) ===
AWS: Smithy: AssociateKmsKey.resourceIdentifier targets ResourceIdentifier (@length min 1 max 2048, @pattern ^[\w+=/:,.@\-\*]*$); kmsKeyId is @required. The modeled error list for AssociateKmsKey is InvalidParameterException / OperationAbortedException / ResourceNotFoundException / ServiceUnavailableException, all httpError 400 except the 500 server one — ValidationException is NOT modeled on this operation, so the error shape is recorded behavior only: for a resourceIdentifier that satisfies the length floor and the pattern but is not a parseable ARN, the recording answers HTTP 400 with __type ValidationException and message "Failed to parse a to ARN". Message template: fixed text "Failed to parse " + <the resourceIdentifier value exactly as submitted> + " to ARN"; the only variable part is the submitted value (here the single character the fixture sent), and there is no member name, no constraint clause and no "validation error detected" preamble.
Emulator: HTTP 400 but __type InvalidParameterException, message "resourceIdentifier must be a log group ARN or a query-result ARN, got 'a'" — a sentence of the emulator's own composition, naming the member and the two accepted ARN flavours, under an error shape AWS does not use for this refusal.
Why: a client branching on the error code sees InvalidParameterException where AWS raises ValidationException, so a handler that treats ValidationException as a non-retryable request defect (and InvalidParameterException as something else) takes the wrong branch; any assertion on the documented refusal text fails.
Fix: the AssociateKmsKey handler's resourceIdentifier pre-flight ARN parse — it must raise the ValidationException shape and emit the "Failed to parse <value> to ARN" template rather than a hand-written sentence.
Traces: logs-associate-kms-key-resource-identifier-length-floor#task#4.

=== Cause 2 of 5: ListLogAnomalyDetectors answers a malformed filterLogGroupArn as ResourceNotFoundException instead of InvalidParameterException "Invalid ARN" (fixture logs-list-log-anomaly-detectors-filter-arn-pattern-invalid, step task#5) ===
AWS: Smithy: ListLogAnomalyDetectors.filterLogGroupArn targets LogGroupArn (@length min 1 max 2048, @pattern ^[\w#+=/:,.@-]*$); modeled errors include InvalidParameterException (errorKind client, httpError 400) and ResourceNotFoundException (client, 400). The model does not state message text, so the wording is recorded behavior only: a filterLogGroupArn that is syntactically not a log-group ARN is refused BEFORE any lookup, with HTTP 400, __type InvalidParameterException and message "Invalid ARN". That message is entirely fixed text — it interpolates nothing from the request or from state.
Emulator: HTTP 400 but __type ResourceNotFoundException and message "The specified log group does not exist." — it skips the ARN syntax gate and goes straight to a state lookup, so a malformed ARN is reported as a missing resource.
Why: the two conditions are not interchangeable for a caller — a client that retries or falls back on ResourceNotFoundException (resource may appear later) will loop on an input it must instead fix, and a client that surfaces invalid input to a user shows "log group does not exist" for a string that was never a log-group ARN.
Fix: ListLogAnomalyDetectors' request validation must run the filterLogGroupArn ARN syntax gate before the anomaly-detector/log-group lookup, and raise InvalidParameterException("Invalid ARN").
Traces: logs-list-log-anomaly-detectors-filter-arn-pattern-invalid#task#5.

=== Cause 3 of 5: ListLogAnomalyDetectors reports a length-constraint message where AWS's ARN gate answers "Invalid ARN" (fixture logs-list-log-anomaly-detectors-filter-arn-pattern-invalid, step task#6) ===
AWS: same member and same modeled error as Cause 2 (filterLogGroupArn -> LogGroupArn, @length min 1 max 2048). Recorded behavior only: for a filterLogGroupArn that exceeds the 2048 bound AND is not a well-formed ARN, the recording still answers HTTP 400 __type InvalidParameterException with the fixed message "Invalid ARN" — i.e. the ARN-parse refusal takes precedence over the generic length-constraint report, and the message carries no member name, no bound and no rejected value.
Emulator: HTTP 400 with the correct code InvalidParameterException but message "1 validation error detected: Value at 'filterLogGroupArn' failed to satisfy constraint: Member must have length less than or equal to 2048" — the generic constraint formatter runs first and produces a message of a different class entirely.
Why: a client matching the refusal CloudWatch Logs documents for a bad ARN filter never sees it, and the emulator's message exposes an internal validation ordering AWS does not have; the two refusals are not textually reconcilable, so equality or substring assertions on "Invalid ARN" fail.
Fix: the precedence between the shared constraint validator and the ARN gate in ListLogAnomalyDetectors' validation — the ARN gate must be consulted first for filterLogGroupArn, emitting the same "Invalid ARN" text as Cause 2.
Traces: logs-list-log-anomaly-detectors-filter-arn-pattern-invalid#task#6.

=== Cause 4 of 5: CreateDelivery's over-long tag value is refused with the aggregated map-value message instead of the per-entry 'content.tags.<n>.member.value' form that quotes the value (fixture logs-delivery-tag-value-length-bound, step task#5) ===
AWS: Smithy: CreateDelivery.tags targets Tags (map, @length min 1 max 50) whose value targets TagValue (@length min 0 max 256, @pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$); CreateDelivery models ValidationException (client, httpError 400). Message wording is recorded behavior only: HTTP 400 with message "1 validation error detected: Value '<the rejected tag value>' at 'content.tags.1.member.value' failed to satisfy constraint: Member must have length less than or equal to 256". Fixed text of that class: "<n> validation error(s) detected: ", "Value '", "' at '", "' failed to satisfy constraint: Member must have length less than or equal to ". Variable parts: the error count, the rejected value echoed verbatim from the request, the path — 'content.' prefix + the map member name as the request spells it + the 1-based index of the failing map entry + ".member.value" — and the bound taken from the model (256). Only the single constraint that actually failed is reported.
Emulator: HTTP 400 with message "1 validation error detected: Value at 'tags' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 0, Member must satisfy regular expression pattern: ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$]" — it drops the rejected value, drops the 'content.' prefix and the entry index, names the container member 'tags', and wraps the whole declared constraint set of TagValue in a bracketed group.
Why: a client that reads the member path back to bind the error to the offending tag entry is pointed at the whole map, and the value it submitted is not echoed, so it cannot tell which of up to 50 entries was rejected.
Fix: the CreateDelivery branch of the logs request-validation message formatter. NOTE on interaction: open issue 20261130T033602Z-logs-validation-refusals-name-the-collection-element-instead.md asks for the OPPOSITE rendering (container member + bracketed constraint set) for CreateLogGroup.tags and for list elements on DescribeImportTaskBatches/DescribeFieldIndexes/GetScheduledQueryHistory, and does NOT carry this cluster's replay key, so it does not cover this cause. Both are real: the older InvalidParameterException operations use the aggregated container form, while CreateDelivery's ValidationException framework uses the per-entry 'content.<member>.<n>.member.value' form with the value quoted. The formatter must therefore be per-operation-family, not switched globally from one form to the other.
Traces: logs-delivery-tag-value-length-bound#task#5.

=== Cause 5 of 5: PutDeliverySource's invalid-LogType refusal advertises a two-element option list instead of the options supported for the resource (fixture logsdslogtype-delivery-source-log-type-length-bound, step task#3) ===
AWS: Smithy: PutDeliverySource.logType is @required, targets LogType (string, @length min 1 max 255, @pattern ^[\w]*$ — the model declares no enum, so the accepted set is per-resource and not expressible in the model); modeled errors include ValidationException (client, httpError 400) and ResourceNotFoundException. Message wording is recorded behavior only: HTTP 400 with message "Provided LogType is not valid. Supported options are [ERROR_LOGS, INFO_LOGS, TRACES, TRACE_LOGS]." Fixed text: "Provided LogType is not valid. Supported options are [", the ", " separators, and "]." The variable part is the option list itself, which AWS derives from the resource named by the request's resourceArn (its service and resource type) — for the resource this fixture registers the recorded set is ERROR_LOGS, INFO_LOGS, TRACES, TRACE_LOGS, in that order.
Emulator: HTTP 400 with the right code but message "Provided LogType is not valid. Supported options are [INFO_LOGS, ERROR_LOGS]." — a single hard-coded two-element list, independent of the resourceArn, in a different order, missing TRACES and TRACE_LOGS.
Why: the option list is the only machine-readable statement of what the caller may send; a client that reads it to retry with a legal log type will never discover TRACES/TRACE_LOGS and concludes the resource cannot emit them, and callers that DO send a valid TRACES log type are presumably refused outright.
Fix: PutDeliverySource's logType validation — the supported-option set must be looked up from the delivery-source resource type implied by resourceArn (the same per-resource table DescribeConfigurationTemplates draws its logType values from) instead of a global constant, and rendered in that table's order.
Traces: logsdslogtype-delivery-source-log-type-length-bound#task#3.

Related but NOT covering: 20261128T021229Z-logs-pre-flight-refusals-are-answered-as-resourcenotfoundexception.md (same family as Cause 2) and 20261127T155721Z-logs-10-net-new-causes-where-a-documented.md (names AssociateKmsKey) are open, but the replay reports all five clusters above as owned by no issue — no open issue carries their replay keys — so each must be re-replayed on its own fixture to be closed.

## Evidence
Replayed expected (AWS recording) vs actual (emulator). All five answer HTTP 400, as AWS does; the divergence is the error shape (__type) and/or the message string.

1) logs-associate-kms-key-resource-identifier-length-floor#task#4 — AssociateKmsKey
   expected: 400, __type 'ValidationException', message 'Failed to parse a to ARN'
   actual:   400, __type 'InvalidParameterException', message "resourceIdentifier must be a log group ARN or a query-result ARN, got 'a'"

2) logs-list-log-anomaly-detectors-filter-arn-pattern-invalid#task#5 — ListLogAnomalyDetectors
   expected: 400, __type 'InvalidParameterException', message 'Invalid ARN'
   actual:   400, __type 'ResourceNotFoundException', message 'The specified log group does not exist.'

3) logs-list-log-anomaly-detectors-filter-arn-pattern-invalid#task#6 — ListLogAnomalyDetectors
   expected: 400, __type 'InvalidParameterException', message 'Invalid ARN'
   actual:   400, correct __type, message "1 validation error detected: Value at 'filterLogGroupArn' failed to satisfy constraint: Member must have length less than or equal to 2048"

4) logs-delivery-tag-value-length-bound#task#5 — CreateDelivery
   expected: 400, message "1 validation error detected: Value '<256+-char tag value from the request>' at 'content.tags.1.member.value' failed to satisfy constraint: Member must have length less than or equal to 256"
   actual:   400, message "1 validation error detected: Value at 'tags' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 0, Member must satisfy regular expression pattern: ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$]"
   (the recording echoes the rejected value verbatim; that value is request data, the template is the requirement)

5) logsdslogtype-delivery-source-log-type-length-bound#task#3 — PutDeliverySource
   expected: 400, message 'Provided LogType is not valid. Supported options are [ERROR_LOGS, INFO_LOGS, TRACES, TRACE_LOGS].'
   actual:   400, message 'Provided LogType is not valid. Supported options are [INFO_LOGS, ERROR_LOGS].'

Cluster sizes from the replay: causes 1,2,3,4,5 each cover 1 replayed step; none is owned by an open issue and none is blocked by an unimplemented operation (stub_path empty throughout).

## Steps to Reproduce
Cause 1: call logs.AssociateKmsKey with a valid kmsKeyId and resourceIdentifier set to a single legal-charset character (length 1, so the @length min 1 floor and the @pattern both pass) that is not an ARN. Expect 400 ValidationException with message 'Failed to parse <value> to ARN'; the emulator answers 400 InvalidParameterException with its own sentence. (Fixture logs-associate-kms-key-resource-identifier-length-floor, step task#4.)

Cause 2: call logs.ListLogAnomalyDetectors with filterLogGroupArn set to a non-ARN string that still matches ^[\w#+=/:,.@-]*$. Expect 400 InvalidParameterException 'Invalid ARN'; the emulator answers 400 ResourceNotFoundException 'The specified log group does not exist.'. (Fixture logs-list-log-anomaly-detectors-filter-arn-pattern-invalid, step task#5.)

Cause 3: repeat Cause 2 with a filterLogGroupArn longer than 2048 characters. Expect the same 400 InvalidParameterException 'Invalid ARN'; the emulator reports the @length max 2048 constraint message instead. (Same fixture, step task#6.)

Cause 4: call logs.CreateDelivery with a legal deliverySourceName/deliveryDestinationArn and tags={"<key>": "<value longer than 256 characters>"}. Expect 400 with "1 validation error detected: Value '<value>' at 'content.tags.1.member.value' failed to satisfy constraint: Member must have length less than or equal to 256"; the emulator reports the aggregated 'tags' / 'Map value must satisfy constraint: [...]' form. (Fixture logs-delivery-tag-value-length-bound, step task#5.)

Cause 5: call logs.PutDeliverySource with a legal name and resourceArn and a logType that matches ^[\w]*$ but is not supported for that resource. Expect 400 'Provided LogType is not valid. Supported options are [<the option list for that resource type>].' — for the fixture's resource, [ERROR_LOGS, INFO_LOGS, TRACES, TRACE_LOGS]; the emulator always answers [INFO_LOGS, ERROR_LOGS]. (Fixture logsdslogtype-delivery-source-log-type-length-bound, step task#3.)

After fixing, re-run replay_wire_corpus and confirm all five listed fixture#step keys pass.
