Issue-Source: trace-sweep-divergence
Issue-Trace: kinesisanalyticsv2-application-maintenance-and-config-deletes-rejected
Issue-Step: task#11
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kinesisanalyticsv2-application-maintenance-and-config-deletes-rejected
Issue-Shape-Id: com.amazonaws.kinesisanalyticsv2#KinesisAnalytics_20180523
Issue-Key: kinesisanalyticsv2|DeleteApplicationOutput|4xx->4xx|$.Message
Issue-Commit: 0f0913610cfed530cf52f7fe7f4fff2a09435ace

# DeleteApplicationOutput error message interpolates OutputId instead of AWS's fixed no-outputs text

> _Note: this issue was identified against the code base at commit `0f0913610cfed530cf52f7fe7f4fff2a09435ace`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteApplicationOutput

## Description
Cause 1 of 1: DeleteApplicationOutput rejects a delete of a non-existent output with the correct HTTP status and error code, but with a message the emulator composes itself rather than the message AWS returns for that error class.

AWS: Smithy (com-amazonaws-kinesisanalyticsv2-kinesisanalytics-20180523): DeleteApplicationOutput takes required ApplicationName, CurrentApplicationVersionId and OutputId (Id, @length 1..50, pattern ^[a-zA-Z0-9_.-]+$), and models the client errors ConcurrentModificationException (409), InvalidArgumentException, InvalidRequestException, ResourceInUseException and ResourceNotFoundException (all 400). The model does not state the message text, so for the wording this is recorded behavior only: when the named OutputId does not exist on the application, AWS answers HTTP 400 with the Message member set to the fixed, output-id-free sentence 'There are no outputs associated with the application that you would like to delete'. Every word of that message is fixed text; it has NO variable parts - AWS deliberately does not echo the requested OutputId, the application name or the version id into it.

Emulator: the replayed step answers HTTP 400 (status matches) and the error code matches - the only diverging member is $.Message, which comes back as 'There are no outputs with OutputId 1.1 that you would like to delete', i.e. a different sentence template into which the emulator interpolates the OutputId value taken from the request ('1.1' is merely this recording's request value, not part of the requirement). The expected fixed text 'There are no outputs associated with the application that you would like to delete' never appears.

Why: the error message is part of the contract clients see. Callers and test suites that assert on, log-scrape or pattern-match the documented AWS sentence (and SDK/CLI users reading it) get a message AWS never emits, so error-handling branches keyed on the AWS wording do not fire. Worse, the emulator's template leaks the caller-supplied OutputId into the message, so a client that compares messages across requests sees a per-request-varying string where AWS returns one constant string.

Fix: the DeleteApplicationOutput handler's error construction for the missing-output case (the validation step that looks the OutputId up in the application's current output list before deleting) must emit the fixed AWS sentence verbatim and must stop formatting the requested OutputId into it. The status and error code already match and need no change; only the message template belongs in this fix.

Traces: kinesisanalyticsv2-application-maintenance-and-config-deletes-rejected#task#11 (divergence key service=kinesisanalyticsv2|DeleteApplicationOutput|status=400->400|keys=$.Message).

Not covered by an existing open issue: the open issue '20261022T071206Z-kinesis-analytics-v2-is-entirely-unreachable-router-refuses.md' (AmbiguousService routing refusal) describes the service not answering at all, whereas here the service answers and answers with the wrong message text; and '20261109T143515Z-cloudformation-glue-iam-kinesisanalytics-...' concerns CloudFormation resource support. Neither carries this replay key.

## Evidence
Fixture kinesisanalyticsv2-application-maintenance-and-config-deletes-rejected, step task#11, operation DeleteApplicationOutput.
Expected: HTTP 400, $.Message = 'There are no outputs associated with the application that you would like to delete' (fixed text, no variable parts).
Actual:   HTTP 400, $.Message = 'There are no outputs with OutputId 1.1 that you would like to delete' (different fixed text, plus the request's OutputId interpolated).
Replay detail: "$.Message: value_mismatch (expected 'There are no outputs associated with the application that you would like to delete', got 'There are no outputs with OutputId 1.1 that you would like to delete')". Status and error code agree; $.Message is the only diverging key.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture 'kinesisanalyticsv2-application-maintenance-and-config-deletes-rejected'.
2. At step task#11 the fixture calls DeleteApplicationOutput with an OutputId that is not present on the named application at the given CurrentApplicationVersionId.
3. Observe the 400 response body: $.Message is the emulator's own 'There are no outputs with OutputId <requested OutputId> that you would like to delete' template instead of AWS's fixed 'There are no outputs associated with the application that you would like to delete'.
