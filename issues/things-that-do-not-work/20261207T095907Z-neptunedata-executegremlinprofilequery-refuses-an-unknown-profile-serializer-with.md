Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.data-plane-parameter-refusals-name-the-rejected-value
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata.data-plane-parameter-refusals-name-the-rejected-value|run#15|AssertionError|assert code == "InvalidParameterException" and msg.startswith("Unsupported serializer") and msg.endswith(
Issue-Commit: c17131fd1a972ac967539bb43eeb0edc3fbeccdf

# neptunedata ExecuteGremlinProfileQuery refuses an unknown profile.serializer with IllegalArgumentException and its own wording instead of InvalidParameterException "Unsupported serializer <value>"

> _Note: this issue was identified against the code base at commit `c17131fd1a972ac967539bb43eeb0edc3fbeccdf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteGremlinProfileQuery

## Description
One root cause, grounded in the behavioral check neptunedata.data-plane-parameter-refusals-name-the-rejected-value.

Cause 1 of 1: the parameter refusal for an unsupported Gremlin profile serializer carries the wrong error code and the wrong message text.

AWS: a Neptune cluster's data-plane endpoint refuses ExecuteGremlinProfileQuery when the `serializer` input member (wire name `profile.serializer`) names a serialization format the engine does not produce. The refusal is the modelled `InvalidParameterException` — Smithy (services/service-com-amazonaws-neptunedata-amazonneptunedataplane/smithy-model/com-amazonaws-neptunedata-amazonneptunedataplane.json): ExecuteGremlinProfileQuery.serializer (String, optional), errors include both InvalidParameterException (HTTP 400, "Raised when a parameter value is not valid") and IllegalArgumentException (HTTP 400, "Raised when an argument in a request is not supported"); a bad *parameter value* is the former. Recorded behavior: HTTP 400 with Error.Code `InvalidParameterException` and a message whose fixed leading text is `Unsupported serializer` and whose trailing variable part is the rejected serializer value taken verbatim from the request's `serializer` member (so the message both starts with that fixed text and ends with the value the caller sent). The model states nothing further about the message body, so the rest is recorded behavior only.

Emulator: the same request is refused HTTP 400 with Error.Code `IllegalArgumentException` and an entirely different message of the emulator's own composition: `Supplied profile.serializer <value> is invalid. Accepted profile.serializers: <comma-separated accepted list>` (observed: "Supplied profile.serializer application/x-sim2real-unknown is invalid. Accepted profile.serializers: application/vnd.gremlin-v3.0+json, application/vnd.gremlin-v3.0+json;types=false, application/json"). The code is wrong and the message neither begins with `Unsupported serializer` nor ends with the rejected value — it ends with the emulator's accepted-format list.

Why: a client that classifies data-plane refusals by error code never sees InvalidParameterException for a bad parameter value, so error-handling branches keyed on that code (retry/report/surface-to-user logic, and the common pattern of distinguishing an invalid parameter value from an unsupported argument) take the wrong path or fall through to a generic failure. A client that parses the rejected value out of the end of the message to point the user at the offending input extracts the emulator's accepted-serializer list instead of the value it sent.

Fix: the refusal branch in the operation's own validation — the `serializer` match in `handle` of the ExecuteGremlinProfileQuery handler, which selects the modelled error variant and the message helper. It must raise the InvalidParameterException variant and a message of AWS's form (fixed text `Unsupported serializer`, with the rejected `profile.serializer` value from the request as its trailing variable part) rather than the generic unsupported-member-value helper and the IllegalArgumentException variant.

Note: because this refusal mismatches, the remainder of the same check never runs — its ListMLEndpoints assertions (maxItems at 1024 reaching the missing-IAM-role refusal, a well-formed but unassociated role ARN, maxItems=1025 refused with InvalidParameterException "Max allowed value of maxItems ... 1024", and a non-ARN role refused with "Invalid IAM Role ARN ... provided.") are unverified behind it; re-replaying this check after the fix is what exercises them. This is distinct from the open issues 20261206T155652Z-neptunedata-four-data-plane-checks-never-reach-a.md (cluster instance never becomes available) and 20261206T021925Z-neptunedata-neptune-ml-job-lookup-cancel-answer-501.md (ML job lookup/cancel 501), neither of which covers this serializer refusal: this check reached the emulator and got an answer.

Traces: neptunedata.data-plane-parameter-refusals-name-the-rejected-value (the loader-job limit, malformed/unknown loadId and profile-report assertions preceding it all passed, so the divergence is isolated to the serializer refusal).

## Evidence
Check: neptunedata.data-plane-parameter-refusals-name-the-rejected-value (mismatch)

Request: ExecuteGremlinProfileQuery(gremlinQuery="g.V().limit(1)", serializer="application/x-sim2real-unknown") against a fresh one-instance Neptune cluster's data-plane endpoint on port 8182.

Expected (AWS, asserted by the check):
  HTTP 400
  Error.Code    = "InvalidParameterException"
  Error.Message starts with the fixed text "Unsupported serializer" and ends with the rejected value from the request's `serializer` member.

Actual (emulator):
  HTTP 400
  Error.Code    = "IllegalArgumentException"
  Error.Message = "Supplied profile.serializer application/x-sim2real-unknown is invalid. Accepted profile.serializers: application/vnd.gremlin-v3.0+json, application/vnd.gremlin-v3.0+json;types=false, application/json"
  (fixed text here is "Supplied ", " is invalid. Accepted profile.serializers: "; the variable parts are the member wire name, the request's serializer value, and the emulator's accepted list — the value is mid-message, not at the end.)

Assertion raised:
  AssertionError: an unknown profile serializer: ('IllegalArgumentException', 'Supplied profile.serializer application/x-sim2real-unknown is invalid. Accepted profile.serializers: application/vnd.gremlin-v3.0+json, application/vnd.gremlin-v3.0+json;types=false, application/json')
  at check_neptunedata_data_plane_parameter_refusals_name_the_rejected_value.py line 60:
  assert code == "InvalidParameterException" and msg.startswith("Unsupported serializer") and msg.endswith(serializer)

Emulator source responsible (file/line citation): services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/execute_gremlin_profile_query.rs lines 254-272 — the `None` arm of `crate::state::result_serializer(named)` returns `ExecuteGremlinProfileQueryErrorModeled::IllegalArgumentException(crate::state::unsupported_member_value(SERIALIZER_MEMBER, named, crate::state::GREMLIN_RESULT_SERIALIZERS))`; `SERIALIZER_MEMBER` is declared as "profile.serializer" at line 197.

## Steps to Reproduce
1. Create a one-instance Neptune DB cluster and wait for its writer instance to report status 'available'.
2. Build a neptunedata client against the cluster's published endpoint (DBCluster.Endpoint:Port, 8182).
3. Confirm the happy path still works: ExecuteGremlinProfileQuery(gremlinQuery="g.V().limit(1)") returns a profile report containing "Neptune Gremlin Profile" (this passes today).
4. Call ExecuteGremlinProfileQuery(gremlinQuery="g.V().limit(1)", serializer="application/x-sim2real-unknown") — any media type the engine does not produce.
5. Inspect the ClientError: the emulator answers Error.Code "IllegalArgumentException" with message "Supplied profile.serializer <value> is invalid. Accepted profile.serializers: ...". AWS answers Error.Code "InvalidParameterException" with a message beginning "Unsupported serializer" and ending with the serializer value that was sent.
6. Equivalently: replay the behavioral check neptunedata.data-plane-parameter-refusals-name-the-rejected-value; it fails at line 60.
