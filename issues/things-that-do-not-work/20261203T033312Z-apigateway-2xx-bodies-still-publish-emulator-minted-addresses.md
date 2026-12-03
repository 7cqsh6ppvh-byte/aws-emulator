Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-deploy-and-export-api-definition
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-deploy-and-export-api-definition apigw-envelope-api-keys-position-walk
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|GetExport|2xx->2xx|$
Issue-Key: apigateway|GetApiKeys|2xx->2xx|$.position
Issue-Commit: f1957ac3f3a48fa2d91733ba48ec16a485e7b7ed

# apigateway 2xx bodies still publish emulator-minted addresses and page tokens (2 causes)

> _Note: this issue was identified against the code base at commit `f1957ac3f3a48fa2d91733ba48ec16a485e7b7ed`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetExport

## Description
TWO net-new causes on the apigateway (REST, BackplaneControlService) wire surface sharing ONE fault: the HTTP status is right and the body is well-formed, but a field the emulator MINTS itself has a different form from the value AWS reports there - an advertised endpoint inside the exported API document, and a pagination cursor. The literal value of any one run (host, port, generated rest-api/api-key id) is never the requirement; its form is. BOTH causes must be closed before this issue is submitted.

Cause 1 of 2: GetExport's exported OpenAPI document advertises a path-style loopback URL carrying the emulator's internal routing prefix (fixture apigateway-deploy-and-export-api-definition, step task#6).
AWS: Smithy apigateway GetExport - GET /restapis/{restApiId}/stages/{stageName}/exports/{exportType}, success code 200, output ExportResponse{contentType @httpHeader, contentDisposition @httpHeader, body @httpPayload blob}; errors BadRequestException 400, ConflictException 409, NotFoundException 404, LimitExceededException/TooManyRequestsException 429, UnauthorizedException 401. The model describes `body` only as the exported definition and says nothing about the document's contents, so this is RECORDED BEHAVIOR ONLY: the recording shows the exported OAS3 document carries exactly one servers entry whose url is the stage's own invoke endpoint rendered as scheme + the authority that serves this API + '/{basePath}', with the basePath server variable defaulting to the exported stage name. The FIXED parts are the 'https://' scheme, an authority and no further path segments, and the trailing '/{basePath}'; the api id, the region and the stage name are values taken from the request and state. The requirement is that the advertised url has that structure and names an address a client can reach this API's execute-api traffic on - no single run's host:port literal is itself the requirement.
Emulator: answers 200 and renders the servers entry as a bare loopback host:port followed by an INTERNAL ROUTING PREFIX plus the api id - '/_aws/execute-api/<restApiId>/{basePath}' - so the document has path segments AWS's export never contains and no execute-api authority at all. Everything else in the document (title, version, paths, components, x-amazon-apigateway-security-policy) matches; the replay reports the whole-payload key `$` as value_mismatch solely on that one url line. Hypothesis: the builder expands the emulator's internal path-style invoke route into the document instead of asking where this API is served. Observation from the same replay: the advertised port is not even the data listener the replay reached (the summary reports the accepting data listener on a different port), so the announced address is not the one the emulator is reached on.
Why: the export is the artifact clients hand to code generators, spec importers, mock servers and plain HTTP clients. A servers url that is a loopback IP:port plus an emulator-private '/_aws/execute-api/<id>' prefix is not a URL any AWS-targeting consumer can use: generated SDKs, re-imports and spec validators that expect '<authority>/{basePath}' build the wrong invoke URL, so export -> import -> invoke round trips never reach the emulated stage even though the export itself succeeded.
Fix: the GetExport handler's OpenAPI/Swagger document builder - the servers[] (OAS3) / host+basePath (Swagger 2) renderer - must derive the advertised endpoint from the address this API's execute-api traffic is actually served on and emit it as authority + '/{basePath}', without the emulator's internal path prefix.
Traces: apigateway-deploy-and-export-api-definition#task#6 (GetExport, 200 vs 200, key $, affected_count 1).

Cause 2 of 2: GetApiKeys mints a pagination `position` of a form AWS does not emit (fixture apigw-envelope-api-keys-position-walk, step task#3).
AWS: Smithy apigateway GetApiKeys - GET /apikeys, success code 200, output ApiKeys{warnings, items (jsonName 'item'), position}; @paginated inputToken=position, outputToken=position, items=items, pageSize=limit; errors BadRequestException 400, NotFoundException 404, TooManyRequestsException 429, UnauthorizedException 401. The model documents `position` only as 'The current pagination position in the paged result set.', so this is RECORDED BEHAVIOR ONLY: the recording shape-asserts $.position (its literal is explicitly not asserted) and the emulator's value fails that shape assertion. Hypothesis: AWS's position for an api-key page is an opaque cursor derived from the page it continues (it is echoed back verbatim as ?position=), not a freshly minted random identifier - so a token that bears no relation to the page's last element has the wrong form however short it is.
Emulator: answers 200 with a 10-character lowercase-alphanumeric token minted per call (this run 'uan5s7swmk'), reported value_mismatch against the shape-asserted recording. Status agrees (200 vs 200); no error code or message is involved. Note this is a REGRESSION of a previously filed form: resolved issue 20261127T065843Z-apigateway-200-response-bodies-carry-emulator-minted-endpoints.md reported this same key when the emulator emitted a 64-character SHA-256 digest there; the digest is gone, the shape assertion still fails, and a resolved issue covers nothing now.
Why: `position` is a public, client-visible continuation token: SDK paginators, CLI --starting-token plumbing and persisted cursors carry it, and clients sometimes size- or form-validate it or correlate it with the page it continues. A cursor of a form the service never emits makes those clients and any test that pins cursor form behave differently against the emulator even when the walk itself advances.
Fix: the GetApiKeys handler's pagination-token minter / ApiKeys response serializer - mint `position` the way AWS derives it for an api-key page (a cursor tied to the page it continues) and keep accepting it on the way back in.
Traces: apigw-envelope-api-keys-position-walk#task#3 (GetApiKeys, 200 vs 200, key $.position, affected_count 1).

Related but NOT covering: open issue 20261130T050522Z-apigateway-2xx-bodies-carry-emulator-minted-ids-and.md covers CreateAuthorizer/GenerateClientCertificate id shapes and the TestInvokeMethod log, and explicitly notes it does not carry these two clusters. Open issue 20261203T015014Z-apigateway-export-and-portal-responses-publish-addresses-and.md covers the apigatewayv2 ExportApi servers[].url cluster (a different operation and replay key), not this REST GetExport cluster. Open issue 20261127T014922Z-apigatewayv2-cloudcontrol-cloudformation-apigatewayv2-getapi-publishes-apiendpoint-as-a-path-style.md reports the same path-style '/_aws/execute-api/<id>' rendering for apigatewayv2 GetApi's ApiEndpoint member, not for this exported document. Resolved issue 20261127T065843Z-apigateway-200-response-bodies-carry-emulator-minted-endpoints.md covered the earlier forms of both causes here (a real execute-api.amazonaws.com host, and a SHA-256 digest position) and, being resolved, covers nothing now. Both clusters are reported with stub_path "" and owned_by [].

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true ('/__admin/health answered 200 and the :41299 data listener accepts'), 238 fixtures replayed, 2301 steps (2244 passed, 57 mismatched, 0 errored, 0 blocked), score 97.5%, 41 divergence clusters, bootstrap_signal false. Both clusters below: stub_path "", owned_by [].

Cause 1 - fixture apigateway-deploy-and-export-api-definition, step task#6, service apigateway, operation GetExport, verdict mismatch, affected_count 1:
  divergence_key: service=apigateway|GetExport|status=200->200|keys=$
  status: expected 200, got 200 (no error involved)
  $: value_mismatch on the exported document; the ONLY differing line is the servers entry:
    Expected (recorded): 'servers:\n- url: "https://ti8p8e3v9l.execute-api.us-west-2.amazonaws.com/{basePath}"\n  variables:\n    basePath:\n      default: "prod"' - i.e. scheme + a single authority + '/{basePath}'; the api id 'ti8p8e3v9l', the region and the stage name 'prod' are per-run request/state values, not the requirement.
    Actual:   'servers:\n- url: "https://127.0.0.1:39697/_aws/execute-api/ti8p8e3v9l/{basePath}"' - a loopback host:port plus the emulator-internal path prefix '/_aws/execute-api/<restApiId>'. The host:port literal is per-run; the extra path segments are the defect. Note the replay's own summary reports the accepting data listener on :41299, so :39697 is not the address the emulator was reached on in this run.
    All other document content agrees verbatim (openapi 3.0.1, info.title/version, paths./pets.get.responses.200, components, x-amazon-apigateway-security-policy TLS_1_0).
  Smithy: GetExport GET /restapis/{restApiId}/stages/{stageName}/exports/{exportType}, code 200, output ExportResponse{contentType @httpHeader, contentDisposition @httpHeader, body @httpPayload blob}; errors BadRequestException 400 / ConflictException 409 / NotFoundException 404 / LimitExceededException 429 / TooManyRequestsException 429 / UnauthorizedException 401.

Cause 2 - fixture apigw-envelope-api-keys-position-walk, step task#3, service apigateway, operation GetApiKeys, verdict mismatch, affected_count 1:
  divergence_key: service=apigateway|GetApiKeys|status=200->200|keys=$.position
  status: expected 200, got 200
  $.position: value_mismatch
    Expected: '<shaped-not-asserted>' - a position cursor of the recorded form (the recording asserts the form, not the literal).
    Actual:   'uan5s7swmk' - a 10-character lowercase-alphanumeric token minted for this call (this run's value; the FORM, not the literal, is the defect).
  Smithy: GetApiKeys GET /apikeys, code 200, output ApiKeys{warnings, items jsonName 'item', position}; @paginated inputToken=position/outputToken=position/items=items/pageSize=limit; ApiKeys$position doc 'The current pagination position in the paged result set.'

Per-run values (hosts, ports, generated rest-api and api-key ids, timestamps, request ids) are not asserted and are not requirements. The asserted requirements are that the exported document advertises a reachable '<authority>/{basePath}' endpoint with no emulator-private path prefix, and that `position` is a cursor of the form AWS emits there.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(); both clusters appear with stub_path "" and owned_by [].

Cause 1 (GetExport):
  a. Replay fixture apigateway-deploy-and-export-api-definition and stop at step task#6, or by hand: CreateRestApi + a /pets GET resource/method, CreateDeployment onto stage 'prod', then GET /restapis/{restApiId}/stages/prod/exports/oas30 with Accept: application/yaml.
  b. Parse the returned document and read servers[0].url.
     Expected: 'https://<authority that serves this API>/{basePath}' with basePath.default = the stage name, and no further path segments.
     Actual: 'https://<ip>:<port>/_aws/execute-api/<restApiId>/{basePath}'.
  c. Hand that document to an OpenAPI client generator or re-importer: the invoke URL it builds carries the emulator's internal '/_aws/execute-api/<id>' prefix and the loopback authority, and in this run that port is not even the listener the replay reached.

Cause 2 (GetApiKeys):
  a. Replay fixture apigw-envelope-api-keys-position-walk and stop at step task#3, or by hand: CreateApiKey several times, then GET /apikeys?limit=1 and read `position`.
  b. Expected: a cursor of the form AWS emits for an api-key page (derived from the page it continues). Actual: a freshly minted 10-character lowercase-alphanumeric token, e.g. 'uan5s7swmk'.
  c. Echo it back as GET /apikeys?limit=1&position=<token> to confirm the walk still advances - only the cursor's form diverges.
