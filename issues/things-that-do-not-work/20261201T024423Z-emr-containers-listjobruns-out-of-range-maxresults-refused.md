Issue-Source: trace-sweep-divergence
Issue-Trace: emr-containers-job-run-read-refusals
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: emr-containers-job-run-read-refusals
Issue-Shape-Id: com.amazonaws.emrcontainers#AwsChicagoWebService
Issue-Key: emr-containers|ListJobRuns|4xx->4xx|$.message
Issue-Commit: 02a9534c941bf95a725b43d394a4f2f2836b6665

# emr-containers ListJobRuns: out-of-range maxResults refused with wrong ValidationException message

> _Note: this issue was identified against the code base at commit `02a9534c941bf95a725b43d394a4f2f2836b6665`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListJobRuns

## Description
One net-new root cause in the emr-containers emulator, found by replaying the WIRE corpus simparity-wire-aws-v1: ListJobRuns refuses an out-of-range `maxResults` with the right status and error code but the wrong error message.

Cause 1 of 1: ListJobRuns' maxResults range refusal carries a hand-written emulator message instead of AWS's fixed ValidationException text.

AWS: Smithy (services/service-com-amazonaws-emrcontainers-awschicagowebservice/smithy-model/com-amazonaws-emrcontainers-awschicagowebservice.json): ListJobRuns is GET /virtualclusters/{virtualClusterId}/jobruns, @paginated {inputToken: nextToken, outputToken: nextToken, items: jobRuns, pageSize: maxResults}; input member `maxResults` targets JavaInteger and is bound @httpQuery("maxResults") with NO @range in the model, so the page-size bound is enforced by the service rather than by a modeled constraint. ListJobRuns' only modeled client error is ValidationException (errorKind client, httpError 400, doc "There are invalid parameters in the client request.", single member `message` -> String1024). For a maxResults value outside the accepted page-size window, AWS refuses the request with HTTP 400, error code (x-amzn-errortype) ValidationException and the message "Invalid maxResults value" — the whole message is FIXED text, with NO variable part: the offending value is deliberately not echoed, and no bound is named. The recorded response confirms status 400 with that message for the refused page size.

Emulator: status 400 and the ValidationException classification are correct, but the emulator substitutes its own generated text that both names a bound and echoes the request's value: for the refused page size it answers message 'maxResults must be at least 1, but 0 was requested' where 'Invalid maxResults value' is required. The same wrong-message path covers both recorded refusals in this cluster (fixture steps task#2 and task#3), i.e. it is the single range-validation branch, not a per-value quirk.

Why: the error message is part of the error contract. A client or test that branches on the refusal text — logging why pagination was rejected, surfacing the reason to an operator, or asserting on it — does not match AWS's text and so treats the refusal as an unknown failure. The emulator's wording also reports a different, narrower failure class (a specific minimum bound violated by a specific value) than the one AWS reports (the supplied maxResults is simply not a valid value), so a caller that parses the bound out of the message learns a limit AWS never states.

Fix: the input validation of ListJobRuns in the emr-containers service crate — the maxResults page-size check in that operation's handler/validation path must raise the modeled ValidationException with the exact fixed message "Invalid maxResults value" (no interpolated value, no named bound), leaving the existing HTTP 400 / ValidationException classification unchanged. Valid page sizes must keep paginating as they do today.

Traces: emr-containers-job-run-read-refusals#task#2 (representative) and emr-containers-job-run-read-refusals#task#3, both in the same divergence cluster service=emr-containers|ListJobRuns|status=400->400|keys=$.message.

## Evidence
Replay of WIRE corpus simparity-wire-aws-v1 (emulator up and serving: /__admin/health 200, data listener accepts; 39 steps, 36 passed, 3 mismatched).

Divergence cluster service=emr-containers|ListJobRuns|status=400->400|keys=$.message
  fixture_id: emr-containers-job-run-read-refusals
  step_key:   task#2   (verdict: mismatch)
  affected:   emr-containers-job-run-read-refusals#task#2, emr-containers-job-run-read-refusals#task#3 (affected_count 2)
  operation:  ListJobRuns
  expected_status: 400   actual_status: 400
  detail: $.message: value_mismatch (expected 'Invalid maxResults value', got 'maxResults must be at least 1, but 0 was requested')

  expected: HTTP 400, x-amzn-errortype ValidationException, body {"message": "Invalid maxResults value"}
  actual:   HTTP 400, ValidationException, body {"message": "maxResults must be at least 1, but 0 was requested"}

Message anatomy: the required message is entirely fixed text — the whole string "Invalid maxResults value". It has no variable part; nothing from the request (the maxResults value) and nothing from emulator state appears in it. The emulator's text is wrong on both counts: it interpolates the request's maxResults value and asserts a minimum bound that neither the Smithy model nor the recording states.

Model evidence: ListJobRuns input maxResults -> com.amazonaws.emrcontainers#JavaInteger, @httpQuery("maxResults"), no @range; errors = {InternalServerException 500, ValidationException 400}; ValidationException.message -> String1024 (@length 1..1024, @pattern \\S).

Not covered by an open issue: 20261128T011817Z-emr-containers-3-net-new-root-causes-job.md (behavioral) covers the ListJobRuns *nextToken* refusal wording ("Invalid NextToken Value"), job-run terminal state and CreateSecurityConfiguration validation — not the maxResults range message; 20261022T001417Z-emr-containers-error-paths-missing-input-validation-on.md covers CreateVirtualCluster/DescribeJobRun identifier validation (and already owns the DescribeJobRun divergence in this same replay). The divergence reported here carries no owned_by and no stub_path.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the WIRE corpus simparity-wire-aws-v1 and look at fixture emr-containers-job-run-read-refusals, steps task#2 and task#3.
3. By hand: create an EKS cluster and an EMR-on-EKS virtual cluster over it, then call ListJobRuns on that virtual cluster with a maxResults value outside the accepted page-size window (e.g. GET /virtualclusters/<virtualClusterId>/jobruns?maxResults=0).
4. Expected HTTP 400 with x-amzn-errortype ValidationException and body {"message": "Invalid maxResults value"}; observed HTTP 400 ValidationException with body {"message": "maxResults must be at least 1, but 0 was requested"}.
5. Confirm a valid maxResults (e.g. 1) still returns 200 and paginates as before.
6. Re-replay emr-containers-job-run-read-refusals#task#2 and #task#3 to confirm the fix; both must pass.
