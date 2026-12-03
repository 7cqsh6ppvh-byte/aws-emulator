Issue-Source: trace-sweep-divergence
Issue-Trace: apigatewayv2-export-import-reimport-roundtrip
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigatewayv2-export-import-reimport-roundtrip apigatewayv2-import-export-reimport-api-round-trip apigatewayv2-portal-create-update-delete-lifecycle apigatewayv2-portal-multiple-isolation apigatewayv2-product-rest-endpoint-page-lifecycle
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigateway|ExportApi|2xx->2xx|$.servers[*].url
Issue-Key: apigateway|CreatePortal|2xx->2xx|$.endpointConfiguration.portalDefaultDomainName
Issue-Key: apigateway|GetProductRestEndpointPage|2xx->2xx|$.statusException.message
Issue-Commit: 10c324f4b5ee875226e4e7bda22f944fc9219893

# apigateway export and portal responses publish addresses and status text the emulator invents (3 causes)

> _Note: this issue was identified against the code base at commit `10c324f4b5ee875226e4e7bda22f944fc9219893`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExportApi

## Description
Three net-new causes on the apigateway surface, all of them a response BODY field the emulator fills from its own local listener/state shortcut instead of the value AWS computes: an exported endpoint address, a generated portal domain name, and a page's status-exception text. ALL THREE must be closed before this issue is submitted.

Cause 1 of 3 - ExportApi advertises a `servers[0].url` host the emulator does not answer on (fixture apigatewayv2-export-import-reimport-roundtrip, step task#3; same cluster also at apigatewayv2-import-export-reimport-api-round-trip#task#4).
AWS: Smithy apigatewayv2 ExportApi - GET /v2/apis/{ApiId}/exports/{Specification}, success code 200, output is the single `ExportedApi` blob bound as @httpPayload (ApiId/Specification @httpLabel required, OutputType required, ExportVersion/IncludeExtensions/StageName @httpQuery; errors BadRequestException 400, NotFoundException 404, TooManyRequestsException 429). The model documents the payload only as an exported definition of an API and says nothing about the document's contents, so for the `servers` entry this is RECORDED BEHAVIOR ONLY: the recording shows `servers[0].url` is the endpoint the API is actually served on, with the base-path server variable appended - `https://<authority that serves this API>/{basePath}`. The fixed parts are the `https://` scheme and the trailing `/{basePath}` variable segment; the api id and the region are values taken from the request and state. The requirement is that the advertised authority is one the serving host answers on - no single run's host string is itself the requirement.
Emulator: answers 200 and renders the authority from a fixed `<apiId>.execute-api.<region>.localhost:<port>` template, i.e. a name built around a `.localhost` suffix plus the data listener's port. The replay verdict for `$.servers[0].url` is `host_not_own`: the emulator announced an address other than the one it is reached on. Status agrees (200 vs 200); no error code or error message is involved, only this field.
Why: the exported document is the artifact clients hand to code generators, spec importers, mock servers and plain HTTP clients. Built against the emulator's export, every generated client and every re-import targets an authority that does not resolve to (or is not served by) the emulator, so invoke traffic never reaches the emulated API even though the export itself succeeded.
Fix: the ExportApi handler's OpenAPI-document builder - the `servers[]` renderer - must derive the advertised authority from the address the emulator actually serves this API's execute-api traffic on (the request's Host / the configured data listener), instead of expanding a fixed `execute-api.<region>.localhost:<port>` template.
Traces: apigatewayv2-export-import-reimport-roundtrip#task#3 and apigatewayv2-import-export-reimport-api-round-trip#task#4 (ExportApi, 200 vs 200, key $.servers[0].url, verdict host_not_own).

Cause 2 of 3 - CreatePortal's response publishes `endpointConfiguration.portalDefaultDomainName` as a host:port literal instead of a generated domain name (fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#1; same cluster also at apigatewayv2-portal-multiple-isolation#task#1 and #task#2).
AWS: Smithy apigatewayv2 CreatePortal - POST /v2/portals, success code 201, output member `endpointConfiguration` targets EndpointConfigurationResponse, whose `portalDefaultDomainName` is @required with @length min 3 max 256 and is documented as "The portal default domain name. This domain name is generated and managed by API Gateway." So the member is a DOMAIN NAME the service mints for the portal - a DNS host, with no port authority and no IP literal. The recording asserts the member's shape rather than one literal value; the per-run portal id and region inside that name are request/state values, not requirements.
Emulator: answers 201 and fills `endpointConfiguration.portalDefaultDomainName` with the emulator's own listener authority in `<ip>:<port>` form (recorded run: `127.0.0.1:40993`), which is not a domain name at all - it carries a port and its labels are an IP literal.
Why: the create response is where a client learns the portal's address: it is what gets put into a CNAME/alias record, handed to a browser, or used to build the portal URL. A host:port IP literal cannot be used as a domain name, so every consumer of the newly created portal's address is broken at the moment of creation, and nothing downstream can reach the portal site.
Fix: the CreatePortal handler/serializer and the portal state that mints the default domain name - the generated value must be a DNS domain name for the portal (the same generator that must serve the portal's data plane), not the local listener's host:port authority.
Traces: apigatewayv2-portal-create-update-delete-lifecycle#task#1, apigatewayv2-portal-multiple-isolation#task#1 and #task#2 (CreatePortal, 201 vs 201, key $.endpointConfiguration.portalDefaultDomainName).

Cause 3 of 3 - GetProductRestEndpointPage's `statusException.message` is emulator-authored text, not AWS's message for a page that cannot render its endpoint (fixture apigatewayv2-product-rest-endpoint-page-lifecycle, step task#7; same cluster also at #task#9).
AWS: Smithy apigatewayv2 GetProductRestEndpointPage - GET /v2/portalproducts/{PortalProductId}/productrestendpointpages/{ProductRestEndpointPageId}, success code 200, output members `status` (enum Status = AVAILABLE | IN_PROGRESS | FAILED) and `statusException` (structure StatusException with `exception` @length 1..256 documented "The exception" and `message` @length 1..2048 documented "The error message"). The model does not state the text of that message, so this is RECORDED BEHAVIOR ONLY: the recording asserts the SHAPE of `statusException.message` - AWS's own error text for a product REST endpoint page whose referenced REST endpoint cannot be resolved into display content - and the replay grades the emulator's value against that shape rather than against one run's literal string.
Emulator: answers 200 with a `statusException.message` of its own composition that narrates the emulator's internal lookup - the whole sentence "Unable to generate the display content for restApiId <apiId> stage <stageName> endpoint <method> <path>" is emulator-authored fixed text, with the rest-api id, the stage name and the endpoint method+path interpolated from request/state. The replay flags `$.statusException.message` as value_mismatch against the recorded shape; this is a divergence of the message's FIXED text, not of a per-run value inside an otherwise correct template.
Why: `statusException.message` is the only explanation a client or portal console surfaces when a product endpoint page fails. A message that does not match AWS's wording for this failure class defeats clients that match on the service's text, and it leaks the emulator's internal identifiers in place of the service's explanation, so operators debugging a FAILED page are told something AWS never says.
Fix: the portal-product REST-endpoint-page handler/state that settles the page's status - the StatusException it stores must carry AWS's `exception`/`message` text for an unresolvable REST endpoint reference (fixed wording from the service, with the referenced endpoint's identifiers as the only interpolated values), instead of the emulator's own "Unable to generate the display content ..." sentence.
Traces: apigatewayv2-product-rest-endpoint-page-lifecycle#task#7 and #task#9 (GetProductRestEndpointPage, 200 vs 200, key $.statusException.message).

Related but NOT covering: open issue 20261125T231452Z-apigatewayv2-exportapi-advertises-an-execute-api-host-the.md reports the same ExportApi renderer fault for the cluster whose replayed service token is `apigatewayv2`; it carries a different service token and a different replay key, so it does not cover Cause 1's clusters (the replay reports them with empty owned_by). Open issues 20261201T060209Z-apigateway-portal-read-and-update-views-publish-portaldefaultdomainname.md (GetPortal/UpdatePortal), 20261113T182955Z-apigateway-listportals-summaries-publish-a-host-port-portal.md (ListPortals) and 20261202T020115Z-apigatewayv2-portal-data-plane-the-announced-portaldefaultdomainname-is.md (the portal data plane) cover the READ/LIST/serving views of the same value, not the CreatePortal response of Cause 2, which the replay reports unowned. Resolved issue 20261124T190644Z-apigateway-export-and-portal-product-page-responses-report.md covered the earlier, different symptoms (a loopback `host:port` + `/_aws/execute-api/<id>` export URL, and a page that reported status AVAILABLE with NO statusException at all); the page now reports FAILED with a statusException present, and only its message text diverges, so that resolved issue does not cover Cause 3.

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true, 1225 steps (1170 passed, 53 mismatched, 0 errored, 2 blocked), 27 divergence clusters, score 95.5%, bootstrap_signal false. All three clusters below carry stub_path "" and owned_by [].

Cause 1 - fixture apigatewayv2-export-import-reimport-roundtrip, step task#3, service apigateway, operation ExportApi, verdict mismatch, affected_count 2 (also apigatewayv2-import-export-reimport-api-round-trip#task#4):
  divergence_key: service=apigateway|ExportApi|status=200->200|keys=$.servers[0].url
  status: expected 200, got 200 (status agrees; no error code or message involved)
  $.servers[0].url: host_not_own
    Expected: 'https://mp67t4dbd4.execute-api.us-west-2.amazonaws.com/{basePath}' in the recording - the requirement being scheme + an authority the serving host answers on + '/{basePath}'; the api id and region are per-run request/state values.
    Actual:   'https://mp67t4dbd4.execute-api.us-west-2.localhost:37871/{basePath}' - a '.localhost:<port>' authority the emulator does not answer on, hence verdict host_not_own.
  Smithy: ExportApi GET /v2/apis/{ApiId}/exports/{Specification}, code 200, output ExportedApi (blob, @httpPayload); errors BadRequestException 400 / NotFoundException 404 / TooManyRequestsException 429. The document body is undocumented, so servers[] is recorded behavior only.

Cause 2 - fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#1, service apigateway, operation CreatePortal, verdict mismatch, affected_count 3 (also apigatewayv2-portal-multiple-isolation#task#1 and #task#2):
  divergence_key: service=apigateway|CreatePortal|status=201->201|keys=$.endpointConfiguration.portalDefaultDomainName
  status: expected 201, got 201
  $.endpointConfiguration.portalDefaultDomainName: value_mismatch
    Expected: <shaped-not-asserted> - a generated DNS domain name (no port, not an IP literal), @length 3..256.
    Actual:   '127.0.0.1:40993' (a second run of the same cluster: '127.0.0.1:34393') - the emulator's listener authority.
  Smithy: CreatePortal POST /v2/portals, code 201; EndpointConfigurationResponse.portalDefaultDomainName @required @length(min 3, max 256), doc "The portal default domain name. This domain name is generated and managed by API Gateway."

Cause 3 - fixture apigatewayv2-product-rest-endpoint-page-lifecycle, step task#7, service apigateway, operation GetProductRestEndpointPage, verdict mismatch, affected_count 2 (also #task#9):
  divergence_key: service=apigateway|GetProductRestEndpointPage|status=200->200|keys=$.statusException.message
  status: expected 200, got 200
  $.statusException.message: value_mismatch
    Expected: <shaped-not-asserted> - AWS's error text for a product REST endpoint page whose referenced REST endpoint cannot be rendered.
    Actual:   'Unable to generate the display content for restApiId mp67t4dbd4 stage sim2real-probe-apigatewayv2-prepstg-0c1247d8 endpoint GET /items' - the sentence itself is the emulator's fixed text; the rest-api id, stage name and 'GET /items' are interpolated request/state values.
  Smithy: StatusException{exception @length 1..256 "The exception", message @length 1..2048 "The error message"}; Status enum = AVAILABLE | IN_PROGRESS | FAILED.

Hosts, ports, generated api/portal ids, stage names and timestamps differ per run and are not requirements; the asserted requirements are that an advertised address is one the emulator answers on, that a generated domain name is a DNS name, and that an error message is AWS's wording for its error class.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(). The three clusters appear with empty stub_path and empty owned_by.

Cause 1 (ExportApi):
  a. Replay fixture apigatewayv2-export-import-reimport-roundtrip and look at step task#3, or by hand: POST /v2/apis to create an HTTP API, then GET /v2/apis/{apiId}/exports/OAS30?outputType=JSON.
  b. Parse the returned OpenAPI document and read servers[0].url.
     Expected: an authority the emulator answers on (the Host the request arrived on, or the listener serving this API's execute-api traffic) followed by '/{basePath}'.
     Actual: 'https://<apiId>.execute-api.<region>.localhost:<port>/{basePath}'.
  c. Point curl or a generated client at the advertised authority: nothing the emulator serves is reached.

Cause 2 (CreatePortal):
  a. Replay fixture apigatewayv2-portal-create-update-delete-lifecycle step task#1, or by hand: POST /v2/portals with authorization, endpointConfiguration and portalContent.
  b. Read endpointConfiguration.portalDefaultDomainName in the 201 body.
     Expected: a generated DNS domain name for the portal (3..256 chars, no port).
     Actual: the emulator's '<ip>:<port>' listener authority.

Cause 3 (GetProductRestEndpointPage):
  a. Replay fixture apigatewayv2-product-rest-endpoint-page-lifecycle; it creates a portal product and a product REST endpoint page whose restEndpointIdentifier cannot be rendered, then reads the page at steps task#7 and task#9.
  b. Read statusException.message in the 200 body.
     Expected: AWS's error text for that failure class (fixed service wording, with only the referenced endpoint's identifiers interpolated).
     Actual: 'Unable to generate the display content for restApiId <apiId> stage <stage> endpoint <method> <path>' - an emulator-authored sentence.
