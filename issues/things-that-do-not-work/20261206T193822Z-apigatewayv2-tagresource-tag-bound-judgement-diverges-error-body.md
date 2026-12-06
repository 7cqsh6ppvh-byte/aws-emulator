Issue-Source: trace-sweep-divergence
Issue-Trace: apigatewayv2-api-tag-key-value-boundaries
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigatewayv2-api-tag-key-value-boundaries
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigatewayv2|TagResource|4xx->4xx|$
Issue-Key: apigatewayv2|TagResource|4xx->2xx|$
Issue-Key: apigatewayv2|TagResource|4xx->2xx|$headers.content-length
Issue-Key: apigatewayv2|TagResource|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: apigatewayv2|TagResource|4xx->2xx|status
Issue-Commit: 4bf8386c939839144bce22cb55416edfef94ca29

# apigatewayv2 TagResource tag-bound judgement diverges: error body carries an extra __type and an over-long tag value is accepted (2 causes)

> _Note: this issue was identified against the code base at commit `4bf8386c939839144bce22cb55416edfef94ca29`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
Two net-new causes on the apigatewayv2 resource-tagging write path, both in how TagResource judges tag key/value bounds and reports the verdict. BOTH must be closed before this issue is submitted. Neither cluster is stub-blocked and both are reported with empty owned_by.

Cause 1 of 2 - the 400 BadRequestException body for an over-long tag KEY carries an extra `__type` member AWS does not emit (fixture apigatewayv2-api-tag-key-value-boundaries, step task#4).
AWS: Smithy apigatewayv2 (restJson1, sdkId ApiGatewayV2, sigv4Name/endpointPrefix apigateway) TagResource - POST /v2/tags/{ResourceArn}; input ResourceArn @httpLabel @required and Tags (jsonName `tags`, map Tags); modeled errors BadRequestException 400, ConflictException 409, NotFoundException 404, TooManyRequestsException 429. BadRequestException declares exactly ONE member, Message (jsonName `message`, doc "Describes the error encountered."). For restJson1 the error's discriminator travels in the `x-amzn-ErrorType` header, not in the payload, so the refusal body is `{"message": "<text>"}` and nothing else. The message itself is AWS's standard constraint-violation sentence for this error class: the fixed text is "<n> validation error detected: Value '<rejected value>' at '<memberName>' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"; the count, the rendered offending map literal and the member name (here the tagging member `addedTags`) are values taken from the request, and 128/1 are the key-length limits AWS enforces on this path.
Emulator: answers the right status (400 vs 400) and the message text matches AWS's wording character for character, but the JSON body is `{"__type": "BadRequestException", "message": "<same text>"}` - an additional `__type` member on top of `message`, so the whole payload (`$`) diverges from the recorded shape (verdict type_mismatch at `$`).
Why: a client that round-trips or compares the modeled BadRequestException payload sees a member the shape does not declare; strict decoders and payload-equality assertions fail, and SDKs that resolve the error code from the body rather than the header can read a discriminator AWS never sends - so the refusal is not the one AWS serializes even though its status and text are right.
Fix: the apigatewayv2 error serializer for the restJson1 refusal payload (the component that renders a modeled exception into the response body) - it must emit only the exception's modeled members (`message`) and carry the type in `x-amzn-ErrorType`, not inject a `__type` discriminator into the body.
Traces: apigatewayv2-api-tag-key-value-boundaries#task#4 (TagResource, 400 vs 400, key `$`).

Cause 2 of 2 - a tag VALUE longer than the tagging limit is accepted instead of refused (fixture apigatewayv2-api-tag-key-value-boundaries, step task#5; same cluster also at #task#6).
AWS: same TagResource binding as above. The model's Tags map targets StringWithLengthBetween1And1600 for its value, so the model does NOT state this bound - this is recorded behavior: AWS's tagging layer rejects a tag value past the tag-value maximum with 400 BadRequestException whose message is the same validation-error class, here naming the map VALUE constraint: fixed text "<n> validation error detected: Value '<rejected value>' at '<memberName>' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 0]"; the count, the rendered offending entry and the member name (`addedTags`) come from the request, and 256/0 are the value-length limits. The refusal also carries the framing of an error response - a Content-Length for the JSON body and the `x-amzn-ErrorType` header.
Emulator: performs no value-length check at all. It accepts the oversized tag value and answers 204 with an EMPTY body (status: expected 400, got 204; `$`: empty_body; `$headers.content-length` missing; `$headers.x-amzn-errortype` missing) - i.e. it reports the write as having succeeded. The two affected steps exercise the value bound at and past the limit, and both are admitted.
Why: a client relying on AWS's behavior gets the opposite verdict for an invalid request: it believes an out-of-bounds tag was stored, so it never truncates or re-spells the value, and code paths that exist to handle the tag-value refusal are unreachable. Worse, state now holds a tag value no real account could contain, so later reads and tag-based lookups built against AWS diverge from what AWS would ever return.
Fix: TagResource's input validation for the Tags map in the apigatewayv2 tagging handler - apply the tag-value length bound alongside the key bound that is already applied (Cause 1 shows the key path does validate), and raise the same BadRequestException with the "Map value must satisfy constraint: [...]" clause and the `addedTags` member name.
Traces: apigatewayv2-api-tag-key-value-boundaries#task#5 and #task#6 (TagResource, expected 400, got 204).

Related but NOT covering: resolved issue 20261128T021230Z-apigatewayv2-input-validation-missing-oversized-tag-keys-invalid.md covered the earlier oversized-tag-KEY admission (the key path now validates and produces AWS's exact text, which is why Cause 1 is only about the body's extra member); a resolved issue never covers a live failure, and the replay reports both clusters here with empty owned_by. Open issue 20261117T231134Z-apigatewayv2-204-delete-responses-omit-the-content-length.md concerns the framing of legitimate 204 delete answers, not a 204 served where AWS answers 400.

## Evidence
Replay of simparity-wire-aws-v1: emulator_up true, 1225 steps (1189 passed, 35 mismatched, 0 errored, 1 blocked), 18 divergence clusters, score 97.1%, bootstrap_signal false. Both clusters below carry stub_path "" and owned_by [].

Cause 1 - fixture apigatewayv2-api-tag-key-value-boundaries, step task#4, service apigatewayv2, operation TagResource, verdict mismatch, affected_count 1.
  divergence_key: service=apigatewayv2|TagResource|status=400->400|keys=$
  status: expected 400, got 400 (status agrees)
  $: type_mismatch
    Expected body: {"message": "1 validation error detected: Value '{kkkk...k=v}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}  - message ONLY.
    Actual body:   {"__type": "BadRequestException", "message": "<the identical sentence>"} - an extra `__type` member.
  The 129-character key literal in the recorded message is a per-run request value filling the template; the requirement is the sentence's fixed text plus the 128/1 limits and the `addedTags` member name.
  Smithy: TagResource POST /v2/tags/{ResourceArn}; BadRequestException httpError 400 with the single member Message (jsonName `message`); protocol restJson1.

Cause 2 - fixture apigatewayv2-api-tag-key-value-boundaries, step task#5, service apigatewayv2, operation TagResource, verdict mismatch, affected_count 2 (also #task#6).
  divergence_key: service=apigatewayv2|TagResource|status=400->204|keys=$,$headers.content-length,$headers.x-amzn-errortype,status
  status: expected 400, got 204
  $: empty_body
    Expected body: {"message": "1 validation error detected: Value '{env=vvvv...v}' at 'addedTags' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 0]"}
    Actual body:   {} (empty 204)
  $headers.content-length: missing (expected present, got None)
  $headers.x-amzn-errortype: missing (expected present, got None)
  Smithy: Tags map value targets StringWithLengthBetween1And1600 - the 256-character tagging bound is NOT in the model, so it is recorded behavior; key `__string` likewise carries no modeled length, yet the 128 key bound IS enforced by the emulator (Cause 1).

The oversized key/value literals, the resource ARN and the api id in the recording are per-run request values; the requirements are the status (400), the error class (BadRequestException / x-amzn-ErrorType) and the fixed wording of the validation-error sentence with its documented limits and member name.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(). Both clusters appear with empty stub_path and empty owned_by.

Cause 1 (extra __type in the refusal body):
  a. Replay fixture apigatewayv2-api-tag-key-value-boundaries step task#4, or by hand: POST /v2/apis to create an API, then POST /v2/tags/<url-encoded api ARN> with body {"tags": {"<a 129-character key>": "v"}}.
  b. The status is 400 and the message is correct; read the JSON body.
     Expected: exactly {"message": "1 validation error detected: ... Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"} with the error class in the x-amzn-ErrorType header.
     Actual: the same message plus an extra "__type": "BadRequestException" member.

Cause 2 (over-long tag value admitted):
  a. Replay the same fixture steps task#5 and task#6, or by hand: POST /v2/tags/<url-encoded api ARN> with body {"tags": {"env": "<a value longer than 256 characters>"}}.
     Expected: 400 BadRequestException, body {"message": "1 validation error detected: Value '{env=...}' at 'addedTags' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 256, Member must have length greater than or equal to 0]"}, with Content-Length and x-amzn-ErrorType set.
     Actual: 204 with an empty body and neither header - the write is reported as successful.
  b. GET /v2/tags/<url-encoded api ARN>: the oversized value is present in the tag map, which AWS could never return.
