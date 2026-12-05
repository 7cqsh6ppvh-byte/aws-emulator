Issue-Source: trace-sweep-divergence
Issue-Trace: lightsail-distribution-metric-data-request-validation
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lightsail-distribution-metric-data-request-validation lightsail-metric-and-log-stream-refusals lightsail-relational-database-log-streams-refusals
Issue-Shape-Id: com.amazonaws.lightsail#Lightsail_20161128
Issue-Key: lightsail|GetDistributionMetricData|4xx->4xx|$.code
Issue-Key: lightsail|GetRelationalDatabaseLogStreams|4xx->4xx|$.code
Issue-Commit: bba635bf700a615e5c6d59f1857912d8652141de

# Lightsail error payloads carry the wrong code member on refusals

> _Note: this issue was identified against the code base at commit `bba635bf700a615e5c6d59f1857912d8652141de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDistributionMetricData

## Description
Lightsail's exception payloads are not bare Smithy errors: InvalidInputException (and its siblings NotFoundException/UnauthenticatedException) model four members — `code`, `docs`, `message`, `tip` — and the `code` member names the SPECIFIC refusal class, independently of the exception shape in `__type`. The emulator does not derive that member from the refusal it is raising: it emits one constant value ("InvalidParams") on some paths and omits the member entirely on others, while the HTTP status, `__type` and `message` of the same responses are correct. Two distinct causes of this fault were found in this replay and BOTH must be closed before this issue is submitted.

Related open issues that do NOT cover these: 20261201T040231Z-lightsail-getdistributionmetricdata-accepts-a-period-that-is-not.md covers a MISSING divisibility check on this same operation (a 200 where AWS answers 400) and says nothing about the `code` member on refusals that do fire; 20261127T163509Z-lightsail-response-payloads-diverge-from-aws-snapshot-availability.md owns the CreateInstanceSnapshot duplicate-name cluster (code expected 'NameExists', got 'InvalidParams'), which is the same root fault on a third operation and is further confirmation that the `code` member is hardcoded — it does not carry either step below.

=== Cause 1 of 2: GetDistributionMetricData's refusal reports code "InvalidParams" where AWS reports "UnsupportedOperation" ===
AWS: Smithy (services/service-com-amazonaws-lightsail-lightsail-20161128/smithy-model/com-amazonaws-lightsail-lightsail-20161128.json): GetDistributionMetricData models errors AccessDeniedException(403), InvalidInputException(400), NotFoundException(404), OperationFailureException(400), ServiceException(500), UnauthenticatedException(401); InvalidInputException is a client error, httpError 400, members {code, docs, message, tip} typed as plain strings, documented "Lightsail throws this exception when user input does not conform to the validation rules of an input field" with the note that "Domain and distribution APIs are only available in the N. Virginia (us-east-1) Amazon Web Services Region". The model enumerates no value list for `code`, so the value is recorded behavior only: for this refusal of GetDistributionMetricData the recording carries HTTP 400 with `code` = "UnsupportedOperation". `code` is a fixed class token for the refusal class — it is not derived from any value in the request, so it is reproducible verbatim once the handler knows which class it is refusing. The same step's `__type` and `message` matched the recording exactly, so only the class token diverges. Hypothesis: the refused request asks for distribution metrics on a path Lightsail declares unsupported (per the model note, distribution APIs outside us-east-1), which is why AWS classes it "UnsupportedOperation" rather than a malformed-parameter failure.
Emulator: HTTP 400 with `$.code` = "InvalidParams" — the generic malformed-parameter token, emitted for a refusal AWS does not class that way.
Why: `code` is the machine-readable discriminator a client branches on, because every Lightsail validation failure shares the one exception shape in `__type`. A client that retries only on "UnsupportedOperation" (e.g. by re-driving the call against us-east-1, or by marking the metric unavailable in this region) never takes that branch, and instead treats a structural/region refusal as a bad argument it should "fix" — so it rewrites the request and retries forever against an operation that will keep refusing.
Fix: the error construction for GetDistributionMetricData in the lightsail service crate's operations module — the refusal must populate the InvalidInputException `code` member from the class of failure it raises instead of a constant. Because the value is per-refusal-class and not per-operation, it belongs in the shared Lightsail error builder that serializes {code, docs, message, tip}, with each refusal site passing its own class token.
Traces: lightsail-distribution-metric-data-request-validation#task#7 (cluster member: lightsail-metric-and-log-stream-refusals#task#3, the same refusal reached through the metric/log-stream refusal fixture).

=== Cause 2 of 2: GetRelationalDatabaseLogStreams' refusal omits the code member entirely where AWS reports "MissingParams" ===
AWS: Smithy: GetRelationalDatabaseLogStreams takes exactly one input member, relationalDatabaseName -> ResourceName, REQUIRED, @pattern ^\\w[\\w\\-]*\\w$; errors AccessDeniedException(403), AccountSetupInProgressException(428), InvalidInputException(400), NotFoundException(404), OperationFailureException(400), RegionSetupInProgressException(428), ServiceException(500), UnauthenticatedException(401). The refusal in the recording is HTTP 400 and carries `code` = "MissingParams" — recorded behavior only, since the model types `code` as a plain string and lists no values. "MissingParams" is Lightsail's class token for a request that does not supply a required input member (here the single required relationalDatabaseName); it is fixed text for that class and embeds no request value. The step's status and message matched the recording, so the response is correct apart from the absent member.
Emulator: HTTP 400 whose body has NO `code` member at all ($.code expected 'MissingParams', got None) — so on this path the member is not merely mis-valued but dropped from serialization.
Why: a client reading `error.code` to distinguish "you forgot a parameter" from "the parameter you sent is malformed" or "the database does not exist" gets a null/absent field and cannot classify the failure; SDK/user code that keys a dict on the code token raises on the missing key, and the caller is told nothing actionable even though AWS names the exact failure class.
Fix: the request-validation/error path for GetRelationalDatabaseLogStreams in the lightsail service crate's operations module, plus the shared Lightsail error serializer — a refusal must always emit the modelled `code` member, and the missing-required-member path must set it to Lightsail's missing-parameter class token rather than leaving it unset.
Traces: lightsail-relational-database-log-streams-refusals#task#3.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator booted from this checkout: 131 steps, 119 passed, 12 mismatched, score 90.8%, 11 divergence clusters, emulator_up=true, bootstrap_signal=false. Nine of the eleven clusters are already owned by open issues or by an unimplemented-operation stub; the two clusters below are owned by nothing and are both the same `code`-member fault.

Cause 1 — cluster divergence_key `service=lightsail|GetDistributionMetricData|status=400->400|keys=$.code`, verdict=mismatch, affected_count 2:
  fixture lightsail-distribution-metric-data-request-validation, step task#7
  also affected: lightsail-metric-and-log-stream-refusals#task#3
  status: expected 400, got 400 (matches)
  $.code: expected 'UnsupportedOperation', got 'InvalidParams'
  No other key diverged, so $.__type and $.message of this refusal already match the recording.
  Message anatomy: `code` is a whole fixed class token for this refusal class — there are no variable parts drawn from the request or from emulator state.

Cause 2 — cluster divergence_key `service=lightsail|GetRelationalDatabaseLogStreams|status=400->400|keys=$.code`, verdict=mismatch, affected_count 1:
  fixture lightsail-relational-database-log-streams-refusals, step task#3
  status: expected 400, got 400 (matches)
  $.code: expected 'MissingParams', got None (member absent from the response body)
  Again the only diverging key, so status and message are already right and only the class token is missing.
  Message anatomy: 'MissingParams' is entirely fixed text for the missing-required-member class; no request value appears in it.

Cross-check in the same replay (already owned, quoted only as corroboration that the token is constant): cluster `service=lightsail|CreateInstanceSnapshot|status=400->400|keys=$.code,$.message` on lightsail-instance-snapshot-create-and-delete#task#5 expected code 'NameExists' and also got 'InvalidParams'. Three different refusal classes on three different operations collapse to the one constant or to nothing, which places the defect in the shared error construction rather than in any single handler.

Model check (services/service-com-amazonaws-lightsail-lightsail-20161128/smithy-model/com-amazonaws-lightsail-lightsail-20161128.json): InvalidInputException — errorKind client, httpError 400, members {code: string, docs: string, message: string, tip: string}; NotFoundException and UnauthenticatedException carry the identical four members. The `code` member is modelled on every Lightsail error shape and is therefore part of every refusal's wire contract; nothing in the model constrains its values, so the recordings are the authority for the per-class tokens above.

## Steps to Reproduce
1. Clone this checkout and boot the emulator from it.
2. Replay the simparity-wire-aws-v1 wire corpus against it.
3. Cause 1: replay fixture lightsail-distribution-metric-data-request-validation step task#7 (and the same refusal via lightsail-metric-and-log-stream-refusals step task#3) — a GetDistributionMetricData call that AWS refuses as unsupported. Read the JSON error body: the emulator answers HTTP 400 with "code": "InvalidParams"; expected HTTP 400 with "code": "UnsupportedOperation" and the same __type/message it already emits.
4. Cause 2: replay fixture lightsail-relational-database-log-streams-refusals step task#3 — a GetRelationalDatabaseLogStreams call whose required relationalDatabaseName is not supplied. The emulator answers HTTP 400 with no "code" member in the body at all; expected HTTP 400 with "code": "MissingParams" alongside the already-correct message.
5. In both cases assert on the error body's `code` member specifically (not on __type or the HTTP status, which already match), e.g. by dumping the raw response JSON rather than reading it through an SDK exception class.
6. For corroboration that the token is a constant, replay lightsail-instance-snapshot-create-and-delete step task#5 (duplicate snapshot name): the emulator again answers "code": "InvalidParams" where AWS answers "NameExists" (that cluster is owned by issue 20261127T163509Z-lightsail-response-payloads-diverge-from-aws-snapshot-availability.md and is not part of this issue's scope).
