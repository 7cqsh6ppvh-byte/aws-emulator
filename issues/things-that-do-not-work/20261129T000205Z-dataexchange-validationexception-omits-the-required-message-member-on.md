Issue-Source: trace-sweep-divergence
Issue-Trace: start-job-job-id-pattern-validation
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: start-job-job-id-pattern-validation
Issue-Shape-Id: com.amazonaws.dataexchange#DataExchange
Issue-Key: dataexchange|StartJob|4xx->4xx|$.Message
Issue-Commit: 7e1fe40398b551e143940f3bb8e46c9205199f35

# DataExchange ValidationException omits the required Message member on StartJob JobId validation

> _Note: this issue was identified against the code base at commit `7e1fe40398b551e143940f3bb8e46c9205199f35`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartJob

## Description
Cause 1 of 1: DataExchange StartJob refuses a malformed JobId path label with the correct HTTP status (400) but serializes a ValidationException body that carries NO Message member at all, so the refusal has no text explaining what was invalid.

AWS: Smithy (services/service-com-amazonaws-dataexchange-dataexchange) models StartJob as PATCH /v1/jobs/{JobId} with JobId as an @httpLabel @required member targeting Id, constrained @pattern ^[a-zA-Z0-9]{30,40}$, and lists ValidationException (httpError 400) among its errors. Smithy: ValidationException.Message targets __string and is @required, documented as "The message that informs you about what was invalid about the request" — so a ValidationException body WITHOUT Message is not a legal instance of the modeled shape. The exact wording is recorded behavior only: the recording shows AWS answering a StartJob whose JobId is shorter than the pattern's 30-character minimum with HTTP 400 and Message 'The following parameter(s) are not valid: "JobId" length must be at least 30 characters long.'. In that message the fixed text is 'The following parameter(s) are not valid: ' then the quoted API member name, then ' length must be at least ' <min> ' characters long.'; the variable parts are the member name taken from the request (here the path label JobId, in the API's PascalCase spelling) and the numeric minimum taken from the member's own modeled constraint (30 for Id) — neither the member name nor the number is part of the template, and no value from any single recorded run belongs in it.
Emulator: the same call answers 400, but $.Message is absent from the response body (replay reports '$.Message: missing (expected ... got None)'). The status is right and the error code matches; the entire explanatory message is dropped. The same gap appears for every malformed-JobId variant in the fixture (steps task#4, task#5 and task#6 of the cluster), i.e. it is the error serializer and not one input value.
Why: a client relying on AWS's behavior reads the refusal reason from ValidationException.Message — botocore surfaces it as the exception's string, SDK retry/branching logic and operator logs quote it, and a strict SDK can fail to deserialize a required member that is absent. With Message missing, a caller that sent a too-short or otherwise non-conforming job id learns only "something was invalid" and cannot tell which parameter failed or what the constraint was, so the refusal is unactionable and cannot be distinguished from any other 400.
Fix: DataExchange's StartJob input validation and its ValidationException serializer — the path-label constraint check for JobId must populate the required Message with DataExchange's 'The following parameter(s) are not valid: "<Member>" length must be at least <min> characters long.' form (member name in the API's PascalCase spelling, minimum taken from the member's modeled length/pattern constraint) and the shared error serializer must never emit a ValidationException body without its required Message. Note the related open issue 20261127T100806Z-apigateway-dataexchange-dataexchange-createjob-rejects-a-missing-required-details-member.md, which reports CreateJob emitting the GENERIC Smithy constraint wording instead of DataExchange's; that issue does not cover this one — here the member is emitted with no message at all, on a different operation and a different constraint class.
Traces: start-job-job-id-pattern-validation#task#4 (representative), also task#5 and task#6 of the same cluster.

## Evidence
Fixture start-job-job-id-pattern-validation, step task#4 (cluster also covers task#5, task#6), operation StartJob, verdict mismatch.
Expected status 400, actual status 400 — the status is correct.
Expected body member $.Message = 'The following parameter(s) are not valid: "JobId" length must be at least 30 characters long.'
Actual body member $.Message = <missing> (replay detail: '$.Message: missing (expected ... got None)').
Smithy: ValidationException { Message: __string @required, ExceptionCause: ExceptionCause }, httpError 400; StartJob.JobId @httpLabel @required, target Id @pattern ^[a-zA-Z0-9]{30,40}$.
Fixed text of the required message: 'The following parameter(s) are not valid: "' + <member name> + '" length must be at least ' + <min> + ' characters long.'; variable parts are the member name (from the request, PascalCase API spelling) and the minimum (from the member's modeled constraint).

## Steps to Reproduce
1. git_clone the repo and boot the emulator built from it.
2. Replay fixture start-job-job-id-pattern-validation (replay_wire_corpus) and look at step task#4.
3. Equivalently by hand: PATCH /v1/jobs/<jobId shorter than 30 chars, e.g. 'abc123'> against the emulator's dataexchange endpoint (or botocore dataexchange.start_job(JobId='abc123') with Config(parameter_validation=False) so the request reaches the service).
4. Observe HTTP 400 with a response body that has no Message member, instead of Message 'The following parameter(s) are not valid: "JobId" length must be at least 30 characters long.'
5. Re-replay start-job-job-id-pattern-validation steps task#4, task#5 and task#6 to confirm a fix.
