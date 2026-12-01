Issue-Source: trace-sweep-divergence
Issue-Trace: glue-publish-data-quality-result-v2-input-rejections
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-publish-data-quality-result-v2-input-rejections glue-data-quality-result-v2-lookup
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|PublishDataQualityResultV2|4xx->2xx|$.Message
Issue-Key: glue|PublishDataQualityResultV2|4xx->2xx|$.__type
Issue-Key: glue|PublishDataQualityResultV2|4xx->2xx|status
Issue-Key: glue|BatchGetDataQualityResultV2|4xx->2xx|$.__type
Issue-Key: glue|BatchGetDataQualityResultV2|4xx->2xx|status
Issue-Key: glue|PublishDataQualityResultV2|2xx->2xx|$.ResultId
Issue-Key: glue|PublishDataQualityResultV2|4xx->4xx|$.Message
Issue-Commit: e11da922ae2cd9d2046bbf0386d2925304a59ae1

# glue: 4 net-new causes — DataQualityResultV2 publish/batch-get input rejections are not enforced, and the result id and idempotency refusal are emulator-authored

> _Note: this issue was identified against the code base at commit `e11da922ae2cd9d2046bbf0386d2925304a59ae1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PublishDataQualityResultV2

## Description
The emulator's Glue Data Quality Result V2 surface (PublishDataQualityResultV2, BatchGetDataQualityResultV2) accepts input AWS refuses, mints result ids in a shape AWS does not use, and rewrites the idempotency-conflict message. Four distinct causes, all on service glue. No open issue covers this surface: 20261201T021023Z-glue-batchgetdataqualityresult-stub.md is the V1 BatchGetDataQualityResult stub, a different operation, and 20261127T133330Z-glue-batchgetdataqualityrulesetevaluationrun-...md covers the ruleset-evaluation-run read, not these.

Cause 1 of 4: PublishDataQualityResultV2 accepts a request that omits ClientToken instead of refusing it (fixture glue-publish-data-quality-result-v2-input-rejections, step task#2; same cluster also task#3 and task#4).
AWS: recorded behavior only — Smithy models PublishDataQualityResultV2.ClientToken as an optional ClientTokenString (@idempotencyToken, @length 1-64, @pattern ^[a-zA-Z0-9_-]+$), so the model does not state the requirement, but the recording shows the service enforcing it: HTTP 400 with __type "InvalidInputException" (modeled error of this operation, client error, httpError 400) and Message "Invalid request: ClientToken is required". In that message the fixed text is the whole string "Invalid request: ClientToken is required"; it has no variable part. Two sibling steps in the same cluster are refused the same way for their own omitted/invalid input.
Emulator: answers HTTP 200 with a success body — no __type, no Message. Replay detail: "status: expected 400, got 200 / $.__type: missing (expected 'InvalidInputException', got None) / $.Message: missing (expected 'Invalid request: ClientToken is required', got None)".
Why: a client that relies on the service to reject an unidempotent publish gets a silent success, so a retried publish is written twice and the caller never learns its request was malformed. Validation bugs in the caller stay invisible until the duplicated results are read back.
Fix: PublishDataQualityResultV2's input validation in the glue service crate — reject the request before any state mutation with InvalidInputException/400 and AWS's message text.
Traces: glue-publish-data-quality-result-v2-input-rejections#task#2 (representative), #task#3, #task#4.

Cause 2 of 4: BatchGetDataQualityResultV2 accepts an invalid ResultIds input instead of refusing it (fixture glue-data-quality-result-v2-lookup, step task#2).
AWS: recorded behavior only — Smithy models BatchGetDataQualityResultV2.ResultIds as required DataQualityResultV2IdList (@length 1-100, member HashString @length 1-255) and binds InvalidInputException (client, httpError 400). The recording shows HTTP 400 with __type "InvalidInputException" for this input; the recording asserts the status and error code and does not pin a message, so the message is not part of this requirement.
Emulator: answers HTTP 200 with a result body. Replay detail: "status: expected 400, got 200 / $.__type: missing (expected 'InvalidInputException', got None)".
Why: a client cannot distinguish a malformed lookup from a lookup that legitimately found nothing — the emulator reports success where AWS reports a client error, so error-handling paths in the caller are never exercised and bad ids are silently treated as absent.
Fix: BatchGetDataQualityResultV2's input validation in the glue service crate — validate ResultIds before the state lookup and raise InvalidInputException/400.
Traces: glue-data-quality-result-v2-lookup#task#2.

Cause 3 of 4: PublishDataQualityResultV2 returns a ResultId in a shape AWS does not mint (fixture glue-publish-data-quality-result-v2-input-rejections, step task#5).
AWS: recorded behavior only — Smithy types the output member ResultId as required HashString (@length 1-255, permissive @pattern), so the model does not constrain its form; the recording pins its shape class. AWS Data Quality identifiers carry a kind prefix followed by a hex body — the same corpus records recommendation-run ids as "dqrun-<32 hex>" (fixture glue-cancel-data-quality-rule-recommendation-run-refused-ids-and-stopped-recancel) — and the recorded publish result id is of that prefixed form, not a bare hex string. Hypothesis: the prefix is the "dqresult-" kind tag for data quality results. The requirement is the generated id's form (kind prefix + hex body); the specific hex digits are a per-run value and are not part of it.
Emulator: returns a bare 32-character hex string with no kind prefix. Replay detail: "$.ResultId: value_mismatch (expected '<shaped-not-asserted>', got 'ff4d2295c2adb3eaf1ce370bf56fe065')".
Why: clients and tools that parse or route on the identifier kind (and anything that round-trips a published id into BatchGetDataQualityResultV2 or a DQ console/CLI path that expects the prefixed form) mis-handle the emulator's id, and a recorded id from AWS will not validate against the emulator's id generator.
Fix: the id minting in PublishDataQualityResultV2's handler/state for the glue service crate — emit the prefixed result-id form used for data quality results.
Traces: glue-publish-data-quality-result-v2-input-rejections#task#5.

Cause 4 of 4: the ClientToken-reuse refusal message is emulator-authored (fixture glue-publish-data-quality-result-v2-input-rejections, step task#7).
AWS: recorded behavior only for the wording — the status (400) and error code already match, and Smithy binds IdempotentParameterMismatchException ("The same unique identifier was associated with two different records", client, httpError 400) and InvalidInputException to this operation. The recording pins the message "ClientToken was reused with a different request body". That whole string is fixed text; it has no variable part taken from the request or state.
Emulator: sends "Data Quality Result already submitted with different configuration." for the same condition. Replay detail: "$.Message: value_mismatch (expected 'ClientToken was reused with a different request body', got 'Data Quality Result already submitted with different configuration.')".
Why: a message that differs from AWS's wording breaks clients, tests and log scrapers that match on the service's text to tell an idempotency-token conflict apart from other 400s, and it misnames the cause (the token, not the "configuration").
Fix: the error message construction on PublishDataQualityResultV2's idempotency path in the glue service crate — emit AWS's fixed text verbatim.
Traces: glue-publish-data-quality-result-v2-input-rejections#task#7.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout: 1709 steps, 1568 passed, 139 mismatched, score 91.7%, emulator_up=true, bootstrap_signal=false. 32 divergence clusters, all service=glue; 28 carry an owned_by and are skipped. The four net-new clusters:

1) glue|PublishDataQualityResultV2|status=400->200 — fixture glue-publish-data-quality-result-v2-input-rejections step task#2 (cluster also task#3, task#4).
   Expected: 400, $.__type='InvalidInputException', $.Message='Invalid request: ClientToken is required'.
   Actual:   200, no __type, no Message.

2) glue|BatchGetDataQualityResultV2|status=400->200 — fixture glue-data-quality-result-v2-lookup step task#2.
   Expected: 400, $.__type='InvalidInputException'.
   Actual:   200, no __type.

3) glue|PublishDataQualityResultV2|status=200->200|keys=$.ResultId — fixture glue-publish-data-quality-result-v2-input-rejections step task#5.
   Expected: ResultId of the recorded AWS data-quality-result id form (kind prefix + hex body; cf. recorded 'dqrun-d015988242d35b6176273e4ec133fde6' for run ids).
   Actual:   'ff4d2295c2adb3eaf1ce370bf56fe065' — bare hex, no kind prefix.

4) glue|PublishDataQualityResultV2|status=400->400|keys=$.Message — fixture glue-publish-data-quality-result-v2-input-rejections step task#7.
   Expected message: 'ClientToken was reused with a different request body'.
   Actual message:   'Data Quality Result already submitted with different configuration.'

Model basis (services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json): PublishDataQualityResultV2 input ClientToken -> ClientTokenString @idempotencyToken @length 1-64 @pattern ^[a-zA-Z0-9_-]+$; output ResultId -> required HashString @length 1-255; errors InvalidInputException(400), IdempotentParameterMismatchException(400), ResourceNumberLimitExceededException(400), OperationTimeoutException(400), InternalServiceException(500). BatchGetDataQualityResultV2 input ResultIds -> required DataQualityResultV2IdList @length 1-100 (member HashString @length 1-255); errors InvalidInputException(400), OperationTimeoutException(400), InternalServiceException(500).

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout.
2. Replay the simparity-wire-aws-v1 wire corpus against it.
3. Cause 1: replay fixture glue-publish-data-quality-result-v2-input-rejections and stop at step task#2 — PublishDataQualityResultV2 with the recorded body that omits ClientToken. Emulator answers 200; AWS answers 400 InvalidInputException 'Invalid request: ClientToken is required'. Steps task#3 and task#4 of the same fixture are the other members of the cluster.
4. Cause 2: replay fixture glue-data-quality-result-v2-lookup step task#2 — BatchGetDataQualityResultV2 with the recorded invalid ResultIds. Emulator answers 200; AWS answers 400 with __type InvalidInputException.
5. Cause 3: replay fixture glue-publish-data-quality-result-v2-input-rejections step task#5 — a valid PublishDataQualityResultV2. Inspect $.ResultId: the emulator returns a bare 32-hex string with no data-quality-result kind prefix.
6. Cause 4: replay the same fixture through step task#7 — re-publish with an already-used ClientToken and a different request body. Status/code match but $.Message reads 'Data Quality Result already submitted with different configuration.' instead of AWS's 'ClientToken was reused with a different request body'.
