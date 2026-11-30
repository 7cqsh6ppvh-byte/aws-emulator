Issue-Source: trace-sweep-divergence
Issue-Trace: emr-serverless-start-job-run-list-attempts
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: emr-serverless-start-job-run-list-attempts emr-serverless-start-stop-dashboard-endpoint-attempts-not-found
Issue-Shape-Id: com.amazonaws.emrserverless#AwsToledoWebService
Issue-Key: emr-serverless|ListJobRunAttempts|2xx->2xx|$.jobRunAttempts[arn="arn:aws:emr-serverless:us-west-2:000000000000:/applications/0000000000000001/jobruns/0000000000000001"].extendedSupportEnabled
Issue-Key: emr-serverless|ListJobRunAttempts|4xx->4xx|$.message
Issue-Key: emr-serverless|ListJobRunAttempts|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: emr-serverless|ListJobRunAttempts|4xx->4xx|status
Issue-Commit: c2a60fd87bb87043874ef5a6d9d298a695072a53

# EMR Serverless ListJobRunAttempts responses diverge from AWS: attempt summaries drop extendedSupportEnabled and an unknown job-run id is misrouted

> _Note: this issue was identified against the code base at commit `c2a60fd87bb87043874ef5a6d9d298a695072a53`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListJobRunAttempts

## Description
Two net-new root causes in the EMR Serverless ListJobRunAttempts path (GET /applications/{applicationId}/jobruns/{jobRunId}/attempts). Both are response-fidelity defects of the SAME operation: the success path under-populates each attempt summary, and the failure path for an unresolvable jobRunId answers the wrong status, the wrong error code and a message about the wrong resource. A fixer must close BOTH causes before submitting.

Smithy model used throughout: services/service-com-amazonaws-emrserverless-awstoledowebservice/smithy-model/com-amazonaws-emrserverless-awstoledowebservice.json (com.amazonaws.emrserverless#AwsToledoWebService). ListJobRunAttempts: input applicationId (@httpLabel @required @length 1..64 @pattern ^[0-9a-z]+$), jobRunId (@httpLabel @required @length 1..64 @pattern ^[0-9a-z]+$), nextToken, maxResults; output jobRunAttempts (@required, list of JobRunAttemptSummary) + nextToken; modeled errors ValidationException (400), ResourceNotFoundException (404), InternalServerException (500).

--- Cause 1 of 2: attempt summaries omit the extendedSupportEnabled flag. Fixture emr-serverless-start-job-run-list-attempts, step task#4.
AWS: recorded behavior only — the on-disk model's JobRunAttemptSummary (applicationId, id, name, mode, arn, createdBy, jobCreatedAt, createdAt, updatedAt, executionRole, state, stateDetails, releaseLabel, type, attempt, flexExecution) does not declare this member, so the checkout's model predates it; the recorded AWS response for ListJobRunAttempts carries, on every element of jobRunAttempts, the boolean member `extendedSupportEnabled`, serialized explicitly (the recording shows it present with value false for an attempt of a freshly started job run). The requirement is that the member is ALWAYS emitted for each attempt summary, with the boolean value derived from the job run's / application's extended-support setting — not that it is literally false; false is simply what a run created with the default (no extended support requested) yields. The attempt the recording identifies by ARN is the fixture's generated id and is not part of the requirement.
Emulator: the same call returns HTTP 200 with the attempt list, but each element omits `extendedSupportEnabled` entirely (replay: `$.jobRunAttempts[arn=...].extendedSupportEnabled: missing (expected False, got None)`). No other member of the summary diverged.
Why: a client that reads the flag gets a null/absent value instead of a boolean. SDKs surface it as None/null rather than false, so code that branches on `attempt.extended_support_enabled` (or asserts the field's presence in a snapshot/contract test) sees a tri-state where AWS gives a boolean, and an operator auditing which attempts ran under extended support cannot tell "not enabled" from "not reported". Any strict output-shape comparison against AWS fails.
Fix: the ListJobRunAttempts response serializer / attempt-summary projection in the emr-serverless service crate — populate `extendedSupportEnabled` on every JobRunAttemptSummary from the stored job-run state (adding the field to the stored attempt record and its default if the state does not track it yet), and serialize it unconditionally rather than skipping it when false/unset. The same projection is used wherever attempt summaries are built, so fix it at the projection, not at the call site.
Traces: emr-serverless-start-job-run-list-attempts#task#4.

--- Cause 2 of 2: an unresolvable jobRunId is refused 404 ResourceNotFoundException "Application does not exist" instead of 400 ValidationException "Invalid ID: <jobRunId>". Fixture emr-serverless-start-stop-dashboard-endpoint-attempts-not-found, step task#5.
AWS: recorded behavior only for the message text (the model declares the error shapes but documents no message template): ListJobRunAttempts called on an EXISTING application with a jobRunId that satisfies @length 1..64 and @pattern ^[0-9a-z]+$ but is not a well-formed EMR Serverless job-run id is refused with HTTP 400 and the body `{"message": "Invalid ID: <jobRunId>"}` (recorded response; the recording's id is a 31-character lowercase-alphanumeric value that no job run owns). Message anatomy: fixed text "Invalid ID: " followed by one variable part — the jobRunId exactly as supplied in the request's URI label. Per the model, 400 is ValidationException's httpError; the recorded step does not assert x-amzn-errortype, so the status and the message are the requirements, with ValidationException the error shape the model binds to 400 for this operation. The service does NOT report the application as missing: the application in this fixture exists (it was created and stopped by earlier steps of the same fixture, all of which passed).
Emulator: the same call is answered HTTP 404 with x-amzn-errortype `ResourceNotFoundException` and `{"message": "Application does not exist"}` — a different status class (404 vs 400), a different modeled error shape, and a message naming the application rather than the offending job-run id. Hypothesis: the handler resolves the (applicationId, jobRunId) pair through a single lookup and reports the application-missing error whenever the pair is absent, so a bad job-run id is attributed to the application; the id is never checked for well-formedness before lookup.
Why: the status class is what clients branch on. A caller probing for attempts of a possibly-mistyped job-run id gets a retriable-looking "resource not found" for what AWS calls a client input error, so repair logic that re-prompts or re-derives the id on ValidationException never fires, and error handlers keyed on ResourceNotFoundException wrongly conclude the APPLICATION was deleted and may tear down or re-create it. The message compounds it: it points the operator at the wrong resource, and it omits the offending id AWS echoes, so logs lose the only datum needed to find the bad id.
Fix: the ListJobRunAttempts handler and its input validation in the emr-serverless service crate — validate the jobRunId's id form before resolving it, and raise ValidationException (400) with message "Invalid ID: " + the request's jobRunId when it is not a well-formed job-run id; reserve ResourceNotFoundException/404 with the application-missing message for the case where the applicationId itself does not resolve, and when a well-formed job-run id simply is not present under an existing application report it against the job run, not the application.
Traces: emr-serverless-start-stop-dashboard-endpoint-attempts-not-found#task#5.

Relation to open issues: 20261128T023725Z-emr-serverless-validationexception-messages-interpolate-an-offending-value.md owns the two "<N> validation error detected" constraint-template clusters replayed in this run (GetJobRun#task#5, ListJobRuns#task#7) and covers neither cause here — cause 2 is a different message family ("Invalid ID: <id>", where AWS DOES carry the id) and a wrong status/error-shape choice, not a clause-rendering defect. The other open emr-serverless issues concern job-run execution and lifecycle state (20261022T154846Z, 20261024T013257Z, 20261026T072046Z, 20261130T134035Z), tagging 204 headers (20261113T152206Z) and CloudFormation provisioning (20261109T141917Z); none covers ListJobRunAttempts' response shape or its not-found refusal. Neither replayed step here was reported as owned (owned_by empty) or stub-blocked (stub_path empty).

## Evidence
Replay of simparity-wire-aws-v1 against this checkout: emulator_up true (/__admin/health answered 200 and the data listener accepts), 12 fixtures replayed, 105 steps, 95 passed, 10 mismatched, 0 errored, 0 blocked, score 90.5%, 4 divergence clusters (2 of them owned by 20261128T023725Z-emr-serverless-validationexception-messages-interpolate-an-offending-value.md and skipped).

Cause 1 — [mismatch] fixture emr-serverless-start-job-run-list-attempts, step task#4, operation ListJobRunAttempts, service emr-serverless, affected_count 1, divergence_key service=emr-serverless|ListJobRunAttempts|status=200->200|keys=$.jobRunAttempts[arn="arn:aws:emr-serverless:us-west-2:000000000000:/applications/0000000000000001/jobruns/0000000000000001"].extendedSupportEnabled
  Expected status 200, actual status 200 — the success body is the only divergence.
  detail: $.jobRunAttempts[arn="..."].extendedSupportEnabled: missing (expected False, got None)
  Expected (AWS, recorded): the attempt summary carries extendedSupportEnabled = false.
  Actual (emulator): the member is absent from the attempt summary. The ARN/ids in the key are this environment's generated values and are not part of the requirement.
  Model corroboration: JobRunAttemptSummary in the checkout's model declares no extendedSupportEnabled member (model predates it), hence "recorded behavior only".

Cause 2 — [mismatch] fixture emr-serverless-start-stop-dashboard-endpoint-attempts-not-found, step task#5, operation ListJobRunAttempts, service emr-serverless, affected_count 1, divergence_key service=emr-serverless|ListJobRunAttempts|status=400->404|keys=$.message,$headers.x-amzn-errortype,status
  status: expected 400, got 404
  $.message expected (AWS, recorded): "Invalid ID: 00fakejobrunnonexistent00000000"  — fixed text "Invalid ID: " plus the request's jobRunId; the id shown is this fixture's request value.
  $.message actual (emulator):       "Application does not exist"
  $headers.x-amzn-errortype: expected <shaped-not-asserted>, got "ResourceNotFoundException" — the recorded step does not assert the header, but 404/ResourceNotFoundException contradicts the recorded 400, which the model binds to ValidationException for this operation.
  Preceding steps of the same fixture (create/start/stop/dashboard-endpoint) all passed, so the application referenced by the failing call exists in emulator state; the emulator's "Application does not exist" is therefore also wrong on its own terms.

Model corroboration (smithy_query, services/service-com-amazonaws-emrserverless-awstoledowebservice/smithy-model/com-amazonaws-emrserverless-awstoledowebservice.json): ListJobRunAttempts GET /applications/{applicationId}/jobruns/{jobRunId}/attempts, output jobRunAttempts @required list<JobRunAttemptSummary> + nextToken, errors ValidationException(400)/ResourceNotFoundException(404)/InternalServerException(500); ValidationException.message @required String1024; ResourceNotFoundException.message @required String1024.

## Steps to Reproduce
Boot the emulator from this checkout and replay the two fixtures named in Issue-Trace / Issue-Trace-Ids (emr-serverless-start-job-run-list-attempts#task#4 and emr-serverless-start-stop-dashboard-endpoint-attempts-not-found#task#5). By hand, with botocore/aws-cli pointed at the emulator's data listener:

Cause 1 (missing extendedSupportEnabled):
1. emr-serverless CreateApplication(releaseLabel='emr-7.13.0', type='SPARK'); poll GetApplication until state CREATED; keep applicationId.
2. StartApplication(applicationId), then StartJobRun(applicationId, executionRoleArn=<any role arn matching the model pattern>, jobDriver={...}); keep the returned jobRunId.
3. Call ListJobRunAttempts(applicationId=<id>, jobRunId=<id>).
4. Expect HTTP 200 and each element of jobRunAttempts to contain the boolean member extendedSupportEnabled (false for a run created without extended support).
5. Observe HTTP 200 with the member absent from every attempt summary (SDK surfaces None/null).

Cause 2 (unresolvable job-run id misrouted to a 404 about the application):
1. Using the same existing applicationId (the fixture stops the application first; the defect does not depend on the application's state, only on its existing), call ListJobRunAttempts(applicationId=<that existing id>, jobRunId='00fakejobrunnonexistent00000000') — any value satisfying @length 1..64 and @pattern ^[0-9a-z]+$ that is not a well-formed/owned job-run id works.
2. Expect HTTP 400 with body {"message": "Invalid ID: 00fakejobrunnonexistent00000000"} — i.e. "Invalid ID: " + the jobRunId exactly as sent, on the ValidationException shape the model binds to 400.
3. Observe HTTP 404, x-amzn-errortype: ResourceNotFoundException, body {"message": "Application does not exist"}.
4. Confirm the application does exist by calling GetApplication(applicationId=<same id>) immediately afterwards — it succeeds, so the 404's message names a resource that is present.
5. Repeat with a different invalid jobRunId and confirm the emulator's message never carries the supplied id while AWS's does.
