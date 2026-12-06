Issue-Source: trace-sweep-divergence
Issue-Trace: sagemakerjobruntime-validation-errors
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemakerjobruntime-validation-errors
Issue-Shape-Id: com.amazonaws.sagemakerjobruntime#AgenticRFTRuntimeService
Issue-Key: sagemakerjobruntime|Sample|4xx->4xx|$.Message
Issue-Commit: 3042db7784c9ade8508bcd149da7bcdb2ac06a50

# sagemakerjobruntime Sample folds a malformed JobArn into the counted validation-errors envelope instead of refusing the ARN on its own

> _Note: this issue was identified against the code base at commit `3042db7784c9ade8508bcd149da7bcdb2ac06a50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Sample

## Description
One net-new cause on service token sagemakerjobruntime. Cause 1 of 1: when a Sample request carries a JobArn that is not a job ARN at all AND also breaks another modelled input constraint (here: no request payload, so the @required Body member is absent), the emulator reports BOTH clauses inside the counted "N validation errors detected: " envelope, where AWS refuses the request on the malformed ARN alone. Fixture sagemakerjobruntime-validation-errors, step task#1.

AWS: Smithy com.amazonaws.sagemakerjobruntime#Sample (POST /sample, restJson1) models SampleRequest$JobArn as @required httpHeader X-Amzn-SageMaker-Job-Arn, @length 1..256, @pattern ^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/[a-zA-Z0-9_\-]+/[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$, and SampleRequest$Body as @required @sensitive httpPayload; the operation's refusal shape is ValidationException (errorKind client, httpError 400, single @required member Message targeting FailureReason @length 0..1024). The recorded response is 400 ValidationException whose Message is exactly "Input arn <jobArn> is malformed" — fixed text "Input arn " … " is malformed" with the ARN taken verbatim from the request's X-Amzn-SageMaker-Job-Arn header as its only variable part. There is NO "N validation errors detected: " prefix and NO clause about the absent body, even though the same request carries no payload: AWS parses the input ARN ahead of the constraint pass over the rest of the request shape and short-circuits there, so the malformed-ARN sentence is the whole Message. (The constraint-template clause "Value at 'body' failed to satisfy constraint: Member must not be null" — fixed text with the member's lowerCamel wire name 'body' as its only member-derived part and no echoed value because Body is @sensitive — is the wording AWS uses for an absent payload when the ARN is well formed; it is not reached when the ARN cannot be parsed.)

Emulator: the same request is answered 400 with Message "2 validation errors detected: Input arn <jobArn> is malformed; Value at 'body' failed to satisfy constraint: Member must not be null" — the ARN clause is correct in isolation but is counted and joined with the required-payload clause. The service's refusal wording (services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/service.rs) uses the bare malformed-ARN sentence ONLY when the ARN violation is the single collected violation (`refusal_message`, the `if let [only] = violations` branch); for any other clause count it substitutes the ARN wording clause-for-clause inside `service_common::validation_message::envelope_over` (`worded`). The clause set itself is assembled with no ARN-first precedence: the pre-dispatch wrapper collects the framework's constraint violations and then appends the required-payload violation to the same list before wording them together (`InModelledEnvelope::run`, `violations.extend(required_payload::absent_payload(O::NAME, req))`).

Why: a client that mistyped or truncated its job ARN is handed a two-clause sentence that also accuses it of omitting a body it may have deliberately deferred, and a client that keys on the refusal text — matching the whole Message, or parsing the leading error count to decide how many request problems to fix — sees a count and a clause AWS never emits for this input. The reverse case is worse for diagnosis: once the ARN is unparseable AWS reports nothing about the rest of the request, so the emulator's extra clauses describe validation AWS never performed and may be stale or contradictory once the ARN is corrected.

Fix: the request-validation precedence in this service's pre-dispatch refusal layer — the input-ARN syntax check must be evaluated and answered BEFORE the remaining modelled constraints and before the required-payload check contribute violations, so an unparseable ARN yields the single unprefixed "Input arn <value> is malformed" sentence regardless of what else the request got wrong; the clause-substitution-inside-the-envelope wording is then only reachable for requests whose ARN parses.

Traces: sagemakerjobruntime-validation-errors#task#1 (cluster of 1).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator: 1 divergence cluster, service token sagemakerjobruntime, operation Sample, verdict=mismatch, expected_status 400 and actual_status 400 — the HTTP status and the error shape are correct; the divergence is the error MESSAGE text.

Fixture sagemakerjobruntime-validation-errors, step task#1, divergence_key service=sagemakerjobruntime|Sample|status=400->400|keys=$.Message:
  $.Message: value_mismatch
  expected: 'Input arn not-a-valid-job-arn is malformed'
  actual:   "2 validation errors detected: Input arn not-a-valid-job-arn is malformed; Value at 'body' failed to satisfy constraint: Member must not be null"

The recorded value not-a-valid-job-arn is the request's own X-Amzn-SageMaker-Job-Arn header value and fills the template's single slot; "Input arn " and " is malformed" are the fixed text. The emulator's extra "2 validation errors detected: " envelope and the trailing body clause have no counterpart in the recording.

Model evidence (services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/smithy-model/com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice.json): sdkId "SagemakerJobRuntime", restJson1, sigv4; Sample POST /sample, success 200; SampleRequest = {JobArn: required httpHeader X-Amzn-SageMaker-Job-Arn, @length 1..256, @pattern ^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/[a-zA-Z0-9_\-]+/[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$; TrajectoryId: required httpHeader X-Amzn-SageMaker-Trajectory-Id, @length 1..256; Body: required @sensitive httpPayload blob}; errors include ValidationException (client, httpError 400, Message required, FailureReason @length 0..1024).

Code evidence (services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/service.rs): `malformed_arn_message` renders "Input arn {value} is malformed"; `refusal_message` returns that sentence unenveloped only under `if let [only] = violations`, otherwise falls through to `worded`, which maps each violation through `nameable_malformed_arn` and wraps the clauses in `service_common::validation_message::envelope_over` (the "N validation errors detected: " counter); the file's own test `a_refusal_of_any_clause_count_fits_the_carrying_member` asserts the counted envelope for multi-clause sentences, and the module docs state the substitution is deliberately "CLAUSE-level". `InModelledEnvelope::run` builds the clause list as `refused_by::<O>(protocol, req)` then `violations.extend(required_payload::absent_payload(O::NAME, req))`, with no ARN-first short circuit.

## Steps to Reproduce
1. Boot the emulator and replay trace set simparity-wire-aws-v1 fixture sagemakerjobruntime-validation-errors, step task#1 — or drive the call directly.
2. POST /sample at the sagemakerjobruntime (job-runtime.sagemaker) endpoint with header X-Amzn-SageMaker-Job-Arn set to a string that is not an ARN at all (e.g. a bare token containing no "arn:" prefix), a well-formed X-Amzn-SageMaker-Trajectory-Id, and NO request body at all.
3. Observe 400 ValidationException with Message "2 validation errors detected: Input arn <value> is malformed; Value at 'body' failed to satisfy constraint: Member must not be null".
4. AWS answers 400 ValidationException with Message "Input arn <value> is malformed" and nothing else — no error count prefix and no body clause.
5. Control A: send the same unparseable ARN WITH a well-formed payload. Both AWS and the emulator answer the single "Input arn <value> is malformed" sentence, confirming the wording itself is right and only the precedence/aggregation is wrong.
6. Control B: send a well-formed in-scope JobArn with NO payload. The absent-payload refusal "1 validation error detected: Value at 'body' failed to satisfy constraint: Member must not be null" is the correct answer there — it must not be reachable once the ARN is unparseable.
7. Assert on $.Message only; the HTTP status (400) and the ValidationException shape already match.
