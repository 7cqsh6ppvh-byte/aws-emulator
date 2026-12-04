Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway.access-log-format-with-line-break-rejected apigateway.integration-response-template-input-json-reserializes-backend-json apigateway.request-template-context-authorizer-reads-the-lambda-authorizer-context apigateway.response-template-foreach-past-1000-iterations-rejected
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway.access-log-format-with-line-break-rejected|run#14|AssertionError|assert got == (
Issue-Key: apigateway.integration-response-template-input-json-reserializes-backend-json|run#14|AssertionError|assert view == want, f"the response template rendered {view!r}, expected {want!r}"
Issue-Key: apigateway.request-template-context-authorizer-reads-the-lambda-authorizer-context|run#29|AssertionError|assert got == (202, "gold-context"), f"the gold caller's context rendered {got!r}"
Issue-Key: apigateway.response-template-foreach-past-1000-iterations-rejected|run#10|AssertionError|assert (status, body) == (500, '{"message": "Internal server error"}'), (
Issue-Commit: 4ef1b4a119ec09ef605bd927c8bb38922148e7d7

# apigateway: 4 net-new causes — the access-log line-break refusal is emulator-worded, $input.json renders an absent JSONPath as null, $context.authorizer is unreadable from a request template, and the gateway's 500 body is compact JSON

> _Note: this issue was identified against the code base at commit `4ef1b4a119ec09ef605bd927c8bb38922148e7d7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStage

## Description
Four independent API Gateway defects, all grounded in behavioral checks that are not covered by any open issue (the nearest open items — 20261027T030000Z-apigateway-a-token-lambda-authorizer-allow-decision-is-never-obtained.md and 20261127T214652Z-apigateway-7-net-new-execute-api-causes-sigv4.md — are about a stage that never answers / SigV4 enforcement, not about mapping-template rendering or refusal wording, so they do not cover these).

Cause 1 of 4: UpdateStage's refusal of a multi-line access log format carries emulator-authored prose instead of AWS's message.
AWS: Smithy (apigateway, UpdateStage): patchOperations replaces /accessLogSettings/format; modeled error BadRequestException, errorKind client, httpError 400. The message text is not in the model — recorded behavior only: AWS refuses a format whose line break is not the last character with code BadRequestException and message "Access Log format must be single line, new line character is allowed only at end of the format: '<format>'". Fixed text: "Access Log format must be single line, new line character is allowed only at end of the format: "; variable part: the rejected format string from the request, single-quoted. A format whose ONLY break is trailing is accepted and stored verbatim (the emulator gets that part right).
Emulator: the refusal is raised with the right code but the message is "Access log format must be a single line" — different fixed text, and it drops the quoted offending format entirely.
Why: a client (or a CLI/console surface) that matches or displays the refusal reason sees text AWS never emits and cannot tell which format value was rejected; message-equality assertions against AWS fail.
Fix: the UpdateStage handler's access-log-settings validation, where the /accessLogSettings/format patch is checked — the message template must be AWS's, with the request's format interpolated.
Traces: apigateway.access-log-format-with-line-break-rejected.

Cause 2 of 4: $input.json('<path>') for a JSONPath that matches nothing renders JSON null instead of AWS's empty value.
AWS: recorded behavior only (mapping-template reference, not the Smithy model). For a path present in the body, $input.json returns the JSON text of that node (arrays and objects as JSON, 10.50 re-serialised as 10.5, a string quoted). For a path that matches NOTHING, the rendered template parses with that member as an empty string, i.e. the expression contributes AWS's empty-string result, never the token `null`.
Emulator: the same template renders `null` for the non-matching path, so the response parses with absent => None instead of "". Everything else in the same template matched (items, second, secondPath, qty, priceText, raw via $util.escapeJavaScript($input.body)), so only the no-match case diverges.
Why: a client reading a field that a template fills from an optional JSONPath receives JSON null where AWS gives an empty string — a type change that breaks consumers doing string operations on the field, and it silently changes payloads for every optional field in every mapping template.
Fix: the VTL $input.json evaluator used by integration-response (and request) template rendering — the no-match result must be AWS's empty result, not a JSON null literal.
Traces: apigateway.integration-response-template-input-json-reserializes-backend-json.

Cause 3 of 4: a REQUEST Lambda authorizer's principalId and context map are not readable through $context.authorizer in a request mapping template.
AWS: recorded behavior only. After a REQUEST authorizer allows the call, $context.authorizer.principalId holds the authorizer's principalId and $context.authorizer.<key> holds each context entry, with non-string values delivered as strings (a numeric 202 arrives as "202" with .length()==3, a boolean true as "true" with .length()==4). A request template branching on those values therefore selects the matching branch, and the MOCK integration answers that branch's statusCode with the matching integration response body (gold => 202 "gold-context", silver => 203 "silver-context").
Emulator: the gold caller's request answers 200 "context-unmatched" — the template fell through to #else, so the $context.authorizer comparisons did not hold. Hypothesis: the authorizer's principalId/context is not published into the template context at all, or its non-string values are not coerced to strings.
Why: any REST API that passes authorizer-derived identity or claims to its backend through a request mapping template sends the fallback payload instead, so the backend loses the caller's identity and the gateway returns the wrong status — a silent authorization-context loss, not a visible error.
Fix: the execute-api request-mapping-template rendering path — the $context.authorizer namespace populated from the Lambda authorizer's response (principalId plus the context map, values stringified).
Traces: apigateway.request-template-context-authorizer-reads-the-lambda-authorizer-context.

Cause 4 of 4: the gateway's own 500 error body is serialized as compact JSON, so its bytes differ from AWS's.
AWS: Smithy (apigateway, TestInvokeMethod) returns status + body; recorded behavior only for the body bytes. When a mapping template fails (here a #foreach needing 1001 passes, past the 1000-pass ceiling) the method answers status 500 with body exactly `{"message": "Internal server error"}` — fixed text, with a space after the colon — and the test-invoke log carries the line "Execution failed due to configuration error: Unable to transform response".
Emulator: the status is right (500) but the body is `{"message":"Internal server error"}` — the same JSON with the space after the colon dropped, so the body bytes and Content-Length do not match AWS's.
Why: clients and tests that compare the gateway's error body byte-for-byte (a very common assertion for the "Internal server error" body) fail, and any digest/length over the body diverges.
Fix: the serializer that emits the gateway's standard error bodies on the execute-api/test-invoke path — it must emit AWS's exact text, not a compact re-serialisation.
Traces: apigateway.response-template-foreach-past-1000-iterations-rejected.

## Evidence
Cause 1 — apigateway.access-log-format-with-line-break-rejected:
  expected ('BadRequestException', "Access Log format must be single line, new line character is allowed only at end of the format: '$context.requestId $context.httpMethod\n$context.status'")
  got      ('BadRequestException', 'Access log format must be a single line')

Cause 2 — apigateway.integration-response-template-input-json-reserializes-backend-json:
  template: {"items": $input.json('$.items'), ..., "absent": $input.json('$.missing'), "raw": "$util.escapeJavaScript($input.body)"}
  expected {'items': [...], 'second': 'b-2', 'secondPath': 'b-2', 'qty': 2, 'priceText': '10.5', 'absent': '', 'raw': '{"items": [...], "price": 10.50}'}
  got      the same object but 'absent': None (JSON null)

Cause 3 — apigateway.request-template-context-authorizer-reads-the-lambda-authorizer-context:
  authorizer returns principalId 'caller-gold', context {tier: 'gold', code: 202, vip: true}
  expected (202, 'gold-context') for header x-tier: gold
  got      (200, 'context-unmatched')  [the template's #else branch]

Cause 4 — apigateway.response-template-foreach-past-1000-iterations-rejected:
  TestInvokeMethod on a response template with #foreach($n in [1..1001])
  expected (500, '{"message": "Internal server error"}')
  got      (500, '{"message":"Internal server error"}')

## Steps to Reproduce
Cause 1: CreateRestApi (REGIONAL) + MOCK GET at the root + CreateDeployment(stageName). UpdateStage replace /accessLogSettings/format with "$context.requestId $context.httpMethod $context.status\n" (accepted, stored verbatim), then UpdateStage replace the same path with "$context.requestId $context.httpMethod\n$context.status" and read the ClientError's Code and Message.

Cause 2: On one REST API create a MOCK POST /catalog whose 200 integration response returns '{"items": [{"sku": "a-1", "qty": 2}, {"sku": "b-2", "qty": 5}], "price": 10.50}', and an HTTP POST /view integration pointed at /catalog whose 200 integration response template is {"items": $input.json('$.items'), "second": $input.json('$.items[1].sku'), "secondPath": "$input.path('$.items[1].sku')", "qty": $input.json('$.items[0].qty'), "priceText": "$input.json('$.price')", "absent": $input.json('$.missing'), "raw": "$util.escapeJavaScript($input.body)"}. Deploy, POST {} to /view and parse the body: the 'absent' member is null instead of "".

Cause 3: Create a python3.12 Lambda authorizer that returns principalId "caller-<tier>", an Allow policy for event['methodArn'], and context {tier, code: 202|203, vip: true|false}. Attach it as a REQUEST authorizer (identitySource method.request.header.x-tier, authorizerResultTtlInSeconds 0) to a CUSTOM-authorized GET /tiered whose MOCK request template branches on $context.authorizer.principalId/.tier/.code/.vip (with .length() on the stringified number and boolean) and emits {"statusCode": 202|203|200}; give 200/202/203 integration responses the bodies context-unmatched/gold-context/silver-context. Deploy and GET /tiered with header x-tier: gold.

Cause 4: Create a MOCK GET whose 200 integration response template is '#set($passes = 0)#foreach($n in [1..1001])#set($passes = $passes + 1)#end{"passes": $passes}', then TestInvokeMethod it and compare status and body bytes (1000 passes answers 200 '{"passes": 1000}'; 1001 must answer 500 '{"message": "Internal server error"}').
