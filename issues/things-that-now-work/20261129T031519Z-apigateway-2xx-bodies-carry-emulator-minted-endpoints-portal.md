Issue-Source: trace-sweep-divergence
Issue-Trace: apigatewayv2-import-export-reimport-api-round-trip
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigatewayv2-import-export-reimport-api-round-trip apigatewayv2-portal-create-update-delete-lifecycle apigatewayv2-portal-multiple-isolation apigatewayv2-product-rest-endpoint-page-lifecycle
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigateway|ExportApi|2xx->2xx|$.servers[*].url
Issue-Key: apigateway|CreatePortal|2xx->2xx|$.endpointConfiguration.portalDefaultDomainName
Issue-Key: apigateway|GetProductRestEndpointPage|2xx->2xx|$.statusException.message
Issue-Commit: f8382a004139f8601c699caea7d42364f2c99bfe

# apigateway 2xx bodies carry emulator-minted endpoints, portal domains and status messages (3 causes)

> _Note: this issue was identified against the code base at commit `f8382a004139f8601c699caea7d42364f2c99bfe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExportApi

## Description
THREE net-new causes on the ApiGatewayV2 wire surface whose replayed `service` token is `apigateway`, sharing one fault: the HTTP status and body framing are right, but a client-visible member of a 2xx body is filled with a string the emulator minted for itself (its own listener authority, or an internal validator complaint) instead of the service-shaped value AWS reports there. ALL THREE causes must be closed before this issue is submitted.

Cause 1 of 3: ExportApi's exported OpenAPI document advertises the emulator's own path-style loopback URL as the API's server (fixture apigatewayv2-import-export-reimport-api-round-trip, step task#4).
AWS: Smithy apigatewayv2 ExportApi — GET /v2/apis/{ApiId}/exports/{Specification}, success code 200, output is the single ExportedApi blob bound as @httpPayload (input ApiId/Specification @httpLabel required, OutputType required, ExportVersion/IncludeExtensions/StageName @httpQuery; errors BadRequestException 400, NotFoundException 404, TooManyRequestsException 429). The model does not describe the document body, so for the `servers` entry this is RECORDED BEHAVIOR ONLY: the recording shows servers[0].url as a scheme + a DNS authority of the API's own execute-api domain form + the base-path server variable, i.e. `https://<api-id>.execute-api.<region>.<dns-suffix>/{basePath}`. The fixed parts are the `https://` scheme, the `.execute-api.` label and the trailing `/{basePath}` variable segment; the api id and the region are values taken from the request and from state (one recorded run rendered `https://mp67t4dbd4.execute-api.us-west-2.amazonaws.com/{basePath}` — that api id, region and suffix are per-run values and are NOT the requirement). Status is 200 on both sides and no error code or message is involved.
Emulator: answers 200 with servers[0].url = `https://<listener-host>:<port>/_aws/execute-api/<api-id>/{basePath}` (this run: `https://127.0.0.1:38901/_aws/execute-api/mp67t4dbd4/{basePath}`) — an authority-plus-port literal with the api id demoted into a path prefix, so the document carries none of the domain structure the recording shows.
Why: the export is the artifact clients feed to code generators, spec importers, mock servers and HTTP clients. A generated client or a re-import built from this document has no execute-api host at all: it hard-codes one environment's address and port and a private `/_aws/...` path prefix, so the spec is not portable, any client that parses the host to recover the api id or region gets nothing, and virtual-host routing (custom domains, API mappings) cannot be exercised through the published spec.
Fix: the ExportApi handler's OpenAPI-document builder — the `servers[]` renderer — must render an execute-api-shaped authority for the API (api id as the first DNS label, `.execute-api.<region>` and the configured DNS suffix) rather than splicing the data listener's host:port and a `/_aws/execute-api/<api-id>` path prefix into the URL.
Traces: apigatewayv2-import-export-reimport-api-round-trip#task#4 (ExportApi, 200 vs 200, key $.servers[0].url).

Cause 2 of 3: CreatePortal publishes endpointConfiguration.portalDefaultDomainName as a host:port literal instead of a domain name (fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#1).
AWS: Smithy apigatewayv2 CreatePortal — POST /v2/portals, success code 201, output CreatePortalResponse{authorization, endpointConfiguration -> EndpointConfigurationResponse, includedPortalProductArns, lastModified, portalArn, portalContent, portalId, publishStatus, tags, ...}; errors AccessDeniedException 403, BadRequestException 400, TooManyRequestsException 429. EndpointConfigurationResponse.PortalDefaultDomainName (jsonName `portalDefaultDomainName`) targets __stringMin3Max256, is required, and is documented as "The portal default domain name. This domain name is generated and managed by API Gateway." The recording shape-asserts this member (no literal is pinned), and the asserted requirement is the value's SHAPE: a DNS domain name — a dotted sequence of host labels with NO `:<port>` suffix — which a client can resolve, place in a URL or use as a CNAME target. Status is 201 on both sides; no error is involved.
Emulator: answers 201 with portalDefaultDomainName = an address-and-port literal of the form `<address>:<port>` (this run: `127.0.0.1:42037`); the port and the bare IP literal are what diverge, not the particular address of this run.
Why: this is the value a client caches straight after the create and then uses to build the portal URL or to publish a DNS alias — an authority carrying a port cannot be a CNAME target, and a bare IP literal is not a name anything can resolve, so the portal created against the emulator is unusable by a client written against AWS.
Fix: the CreatePortal response serializer / the portal state's endpoint-configuration projection in the apigatewayv2 portal handler — it must render a domain-name-shaped value and keep the port out of this member, sharing whatever projection the read and update views use.
Related but NOT covering: open issue 20261128T021230Z-apigateway-getportal-and-updateportal-publish-portaldefaultdomainname-as-a.md carries the GetPortal/UpdatePortal keys, and 20261113T182955Z-apigateway-listportals-summaries-publish-a-host-port-portal.md the ListPortals key; neither carries the CreatePortal replay key. The earlier CreatePortal issue 20261119T122508Z-apigateway-createportal-announces-a-portal-default-domain-the.md is RESOLVED and therefore covers nothing — the replay reports this cluster with owned_by [].
Traces: apigatewayv2-portal-create-update-delete-lifecycle#task#1 (CreatePortal, 201 vs 201, key $.endpointConfiguration.portalDefaultDomainName; the cluster also covers apigatewayv2-portal-multiple-isolation#task#1 and #task#2).

Cause 3 of 3: GetProductRestEndpointPage reports its own internal validator complaint in statusException.message (fixture apigatewayv2-product-rest-endpoint-page-lifecycle, step task#7).
AWS: Smithy apigatewayv2 GetProductRestEndpointPage — GET /v2/portalproducts/{PortalProductId}/productrestendpointpages/{ProductRestEndpointPageId}, success code 200, output carries status (enum Status: AVAILABLE | IN_PROGRESS | FAILED), restEndpointIdentifier, tryItState, displayContent and statusException -> StatusException{exception __stringMin1Max256 "The exception.", message __stringMin1Max2048 "The error message."}; errors AccessDeniedException 403, BadRequestException 400, NotFoundException 404, TooManyRequestsException 429. The model gives the member no wording or pattern, so the text is RECORDED BEHAVIOR ONLY: the recording shape-asserts statusException.message, i.e. the requirement is that the page's status exception carries the service-shaped message AWS reports for that page's status (a service-worded explanation naming the REST endpoint the page refers to), not any one run's literal text. Status is 200 on both sides and no modeled error is raised.
Emulator: answers 200 with statusException.message set to the fixed internal string 'Invalid restEndpointIdentifier stage or restApiId' — the whole text is a hard-coded validator complaint, with no value taken from the request or from the page's state, and it is emitted for a page whose restEndpointIdentifier the emulator itself accepted at create time. Hypothesis: the read path re-runs a create-time identifier validation and parks its own error string in the response member instead of projecting the stored page status.
Why: statusException is the member a portal client surfaces to a developer and uses to decide whether to retry, re-point or hide a REST endpoint page. A client reading this sees a fabricated, non-service-worded reason that contradicts the create it just performed, so error handling keyed on the service's own wording never fires and a page that the emulator otherwise serves is reported as broken.
Fix: the GetProductRestEndpointPage handler's status / statusException projection in the apigatewayv2 portal-product surface — it must project the stored page status and its service-shaped exception (or omit statusException when the page has none) instead of serializing an internal identifier-validation message.
Traces: apigatewayv2-product-rest-endpoint-page-lifecycle#task#7 and #task#9 (GetProductRestEndpointPage, 200 vs 200, key $.statusException.message).

Related but NOT covering (whole bundle): 20261127T065843Z-apigateway-200-response-bodies-carry-emulator-minted-endpoints.md covers the REST GetExport servers[].url and GetApiKeys position keys; 20261125T231452Z-apigatewayv2-exportapi-advertises-an-execute-api-host-the.md carries the apigatewayv2|ExportApi key (and the opposite symptom — the public AWS host); 20261125T063702Z-apigateway-createapi-and-reimportapi-publish-apiendpoint-as-a.md carries the CreateApi/ReimportApi apiEndpoint keys; 20261030T153728Z-apigateway-portal-product-page-delete-and-list-responses-diverge.md carries the DeleteProductPage/ListPortalProducts keys. None of them carries any of the three replay keys above — all three clusters are reported with stub_path "" and owned_by [].

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true ("/__admin/health answered 200 and the :41005 data listener accepts"), bootstrap_signal false, 138 fixtures replayed, 1225 steps (1143 passed, 76 mismatched, 0 errored, 6 blocked), score 93.3%, 43 divergence clusters. The three clusters below are the only ones carrying both stub_path "" and owned_by [].

Cause 1 of 3 — fixture apigatewayv2-import-export-reimport-api-round-trip, step task#4, service apigateway, operation ExportApi, verdict mismatch, affected_count 1:
  divergence_key: service=apigateway|ExportApi|status=200->200|keys=$.servers[0].url
  status: expected 200, got 200 (status agrees; no error code or message involved)
  $.servers[0].url: value_mismatch
    Expected: an execute-api-shaped server URL — 'https://' + <api-id>.execute-api.<region>.<dns-suffix> + '/{basePath}' (recorded run rendered 'https://mp67t4dbd4.execute-api.us-west-2.amazonaws.com/{basePath}'; the api id, region and suffix are per-run request/state values).
    Actual:   'https://127.0.0.1:38901/_aws/execute-api/mp67t4dbd4/{basePath}' — a host:port authority plus a private '/_aws/execute-api/<api-id>' path prefix (this run's host and port are not the defect; the URL FORM is).
  Smithy: ExportApi GET /v2/apis/{ApiId}/exports/{Specification}, code 200, output ExportedApi (blob, @httpPayload); the document body is not modeled, so the servers[] contract is recorded behavior only.

Cause 2 of 3 — fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#1, service apigateway, operation CreatePortal, verdict mismatch, affected_count 3 (also apigatewayv2-portal-multiple-isolation#task#1, #task#2):
  divergence_key: service=apigateway|CreatePortal|status=201->201|keys=$.endpointConfiguration.portalDefaultDomainName
  status: expected 201, got 201 (status agrees; no error involved)
  $.endpointConfiguration.portalDefaultDomainName: value_mismatch
    Expected: '<shaped-not-asserted>' — a DNS domain-name-shaped value (dotted host labels, no ':<port>' suffix), as required by the shape assertion.
    Actual:   '127.0.0.1:42037' — an IP-literal-plus-port authority (this run's address/port are per-run values; the host:port FORM is the defect).
  Smithy: CreatePortal POST /v2/portals, code 201; EndpointConfigurationResponse.PortalDefaultDomainName -> __stringMin3Max256, required, doc 'The portal default domain name. This domain name is generated and managed by API Gateway.'

Cause 3 of 3 — fixture apigatewayv2-product-rest-endpoint-page-lifecycle, step task#7, service apigateway, operation GetProductRestEndpointPage, verdict mismatch, affected_count 2 (also #task#9):
  divergence_key: service=apigateway|GetProductRestEndpointPage|status=200->200|keys=$.statusException.message
  status: expected 200, got 200 (status agrees; no modeled error is raised)
  $.statusException.message: value_mismatch
    Expected: '<shaped-not-asserted>' — the service-shaped status-exception message AWS reports for the page's status (its wording and the endpoint it names come from the service and the page's state; no literal is pinned).
    Actual:   'Invalid restEndpointIdentifier stage or restApiId' — entirely fixed internal text, with no part taken from the request or from the page's stored state, on a page whose restEndpointIdentifier the emulator accepted at create time.
  Smithy: GetProductRestEndpointPage GET /v2/portalproducts/{PortalProductId}/productrestendpointpages/{ProductRestEndpointPageId}, code 200, output {status -> Status enum [AVAILABLE, IN_PROGRESS, FAILED], statusException -> StatusException{exception __stringMin1Max256, message __stringMin1Max2048}, restEndpointIdentifier, tryItState, displayContent, ...}.

Per-run values (listener hosts and ports, generated api/portal/page ids, timestamps and request ids) are not asserted and are not requirements. The asserted requirements are the execute-api URL form of the exported server, the domain-name shape of portalDefaultDomainName, and a service-shaped statusException message.

## Steps to Reproduce
Cause 1 of 3 (ExportApi):
1. git_clone(), then replay_wire_corpus() and locate the cluster service=apigateway|ExportApi|status=200->200|keys=$.servers[0].url (fixture apigatewayv2-import-export-reimport-api-round-trip, step task#4).
2. By hand: POST /v2/apis to create an HTTP API (or ImportApi an OpenAPI document), then GET /v2/apis/{apiId}/exports/OAS30?outputType=JSON.
3. Parse the returned document and read servers[0].url. Expected: 'https://<apiId>.execute-api.<region>.<dns-suffix>/{basePath}'. Actual: 'https://<listener-host>:<port>/_aws/execute-api/<apiId>/{basePath}'.

Cause 2 of 3 (CreatePortal):
1. Replay fixture apigatewayv2-portal-create-update-delete-lifecycle and stop at step task#1 (cluster also covers apigatewayv2-portal-multiple-isolation#task#1 and #task#2).
2. By hand: POST /v2/portals with authorization, endpointConfiguration and portalContent, then read endpointConfiguration.portalDefaultDomainName from the 201 body.
3. Expected: a DNS domain name (dotted labels, no port). Actual: an '<address>:<port>' literal, e.g. '127.0.0.1:42037'. Confirm the same value cannot be used as a CNAME target or resolved by name.

Cause 3 of 3 (GetProductRestEndpointPage):
1. Replay fixture apigatewayv2-product-rest-endpoint-page-lifecycle and stop at step task#7 (step task#9 repeats it).
2. By hand: POST /v2/portalproducts, then POST /v2/portalproducts/{portalProductId}/productrestendpointpages with a restEndpointIdentifier the emulator accepts, then GET /v2/portalproducts/{portalProductId}/productrestendpointpages/{productRestEndpointPageId}.
3. Read statusException.message in the 200 body. Expected: the service-shaped status-exception message for the page's status (or no statusException when the page has none). Actual: the fixed string 'Invalid restEndpointIdentifier stage or restApiId', contradicting the create that was just accepted.
