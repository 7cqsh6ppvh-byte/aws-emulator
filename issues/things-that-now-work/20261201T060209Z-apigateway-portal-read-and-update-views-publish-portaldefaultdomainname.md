Issue-Source: trace-sweep-divergence
Issue-Trace: apigatewayv2-portal-create-update-delete-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigatewayv2-portal-create-update-delete-lifecycle apigatewayv2-portal-multiple-isolation
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigateway|GetPortal|2xx->2xx|$.endpointConfiguration.portalDefaultDomainName
Issue-Key: apigateway|UpdatePortal|2xx->2xx|$.endpointConfiguration.portalDefaultDomainName
Issue-Commit: ba5af67d0beb6200f15b3c1543a5f287c59b2530

# apigateway portal read and update views publish portalDefaultDomainName as a host:port literal (2 causes)

> _Note: this issue was identified against the code base at commit `ba5af67d0beb6200f15b3c1543a5f287c59b2530`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPortal

## Description
TWO net-new causes on the ApiGatewayV2 portal surface whose replayed `service` token is `apigateway`, sharing one fault: the status and body framing of the 2xx response are correct, but the required `endpointConfiguration.portalDefaultDomainName` member is filled with the emulator's own listener authority (an address plus a `:<port>` suffix) instead of the DNS domain name AWS generates for the portal. The create view of the same member is filed separately (see Related below); these two are the READ and UPDATE views, and BOTH causes must be closed before this issue is submitted.

Cause 1 of 2: GetPortal publishes endpointConfiguration.portalDefaultDomainName as a host:port literal instead of a domain name (fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#2).
AWS: Smithy apigatewayv2 GetPortal — GET /v2/portals/{PortalId} (PortalId @httpLabel required), success code 200, output GetPortalResponse{authorization, endpointConfiguration -> EndpointConfigurationResponse, includedPortalProductArns, lastModified, lastPublished, portalArn, portalContent, portalId, preview, publishStatus, statusException, tags, ...}; errors AccessDeniedException 403, BadRequestException 400, NotFoundException 404, TooManyRequestsException 429. EndpointConfigurationResponse.PortalDefaultDomainName (jsonName `portalDefaultDomainName`) targets __stringMin3Max256 and is documented: "The portal default domain name. This domain name is generated and managed by API Gateway." The recording shape-asserts this member (no literal is pinned), so the requirement is the value's SHAPE: a DNS domain name — a dotted sequence of host labels, resolvable by name and usable as a CNAME target, with NO `:<port>` suffix and no bare IP literal. Status is 200 on both sides and no error code or message is involved.
Emulator: answers 200 with portalDefaultDomainName = an `<address>:<port>` authority literal (this run rendered `127.0.0.1:33103`; the particular address and port are per-run values and are NOT the defect — the host:port FORM, and the bare IP literal in place of a name, are).
Why: this is the member a client re-reads to recover a portal's published domain after create — to build the portal URL, to publish a DNS alias, or to configure a custom domain. An authority carrying a port cannot be a CNAME target and a bare IP literal is not a name anything resolves, so a client written against AWS cannot address a portal it just read back from the emulator, and any code that parses the value as a hostname silently takes the port as part of the label.
Fix: the GetPortal handler's endpoint-configuration projection in the apigatewayv2 portal surface (the portal state's EndpointConfigurationResponse renderer) — it must render a domain-name-shaped value for the portal and keep the data listener's port out of this member, sharing one projection with the create, update and list views.
Traces: apigatewayv2-portal-create-update-delete-lifecycle#task#2 (GetPortal, 200 vs 200, key $.endpointConfiguration.portalDefaultDomainName; the cluster also covers apigatewayv2-portal-create-update-delete-lifecycle#task#5, apigatewayv2-portal-multiple-isolation#task#4 and #task#5).

Cause 2 of 2: UpdatePortal publishes endpointConfiguration.portalDefaultDomainName as a host:port literal instead of a domain name (fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#4).
AWS: Smithy apigatewayv2 UpdatePortal — PATCH /v2/portals/{PortalId} (PortalId @httpLabel required; input authorization, endpointConfiguration -> EndpointConfigurationRequest, includedPortalProductArns, logoUri, portalContent, rumAppMonitorName), success code 200, output UpdatePortalResponse carrying the same endpointConfiguration -> EndpointConfigurationResponse; errors AccessDeniedException 403, BadRequestException 400, ConflictException 409, NotFoundException 404, TooManyRequestsException 429. The same documented member applies: PortalDefaultDomainName -> __stringMin3Max256, "The portal default domain name. This domain name is generated and managed by API Gateway." The recording shape-asserts it, so the requirement is again the domain-name shape, not any literal. Status is 200 on both sides; no error is involved.
Emulator: answers 200 with portalDefaultDomainName = the same `<address>:<port>` authority literal (this run `127.0.0.1:33103`), i.e. the update's echo of the portal carries the emulator's listener authority rather than a domain name.
Why: an update response is the authoritative post-mutation view a client caches instead of issuing another read. A client that re-derives its portal URL or DNS alias from the update body gets an unresolvable address-and-port string, so every configuration step downstream of an update (custom domain, alias record, link generation) is built on a value AWS would never return.
Fix: the UpdatePortal handler's response serializer / the shared portal endpoint-configuration projection — the mutation path must emit the same domain-name-shaped value as the read path instead of splicing the listener host and port into the member.
Traces: apigatewayv2-portal-create-update-delete-lifecycle#task#4 (UpdatePortal, 200 vs 200, key $.endpointConfiguration.portalDefaultDomainName).

Related but NOT covering (whole bundle): open issue 20261129T031519Z-apigateway-2xx-bodies-carry-emulator-minted-endpoints-portal.md carries the CreatePortal, ExportApi and GetProductRestEndpointPage keys, and 20261113T182955Z-apigateway-listportals-summaries-publish-a-host-port-portal.md carries the ListPortals key — neither carries the GetPortal or UpdatePortal replay key. Issue 20261128T021230Z-apigateway-getportal-and-updateportal-publish-portaldefaultdomainname-as-a.md named these two operations but is RESOLVED and therefore covers nothing: the replay still reports both clusters, with stub_path "" and owned_by [], so the behaviour is back (or was never corrected) on the read and update views.

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true ("/__admin/health answered 200 and the :35061 data listener accepts"), bootstrap_signal false, 138 fixtures replayed, 1225 steps (1150 passed, 69 mismatched, 0 errored, 6 blocked), score 93.9%, 37 divergence clusters. These two clusters are the ONLY ones in the whole run carrying both stub_path "" and owned_by [] — every other cluster is owned by an open issue.

Cause 1 of 2 — fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#2, service apigateway, operation GetPortal, verdict mismatch, affected_count 4 (also apigatewayv2-portal-create-update-delete-lifecycle#task#5, apigatewayv2-portal-multiple-isolation#task#4 and #task#5):
  divergence_key: service=apigateway|GetPortal|status=200->200|keys=$.endpointConfiguration.portalDefaultDomainName
  status: expected 200, got 200 (status agrees; no error code and no error message are involved)
  $.endpointConfiguration.portalDefaultDomainName: value_mismatch
    Expected: '<shaped-not-asserted>' — a DNS domain-name-shaped value (dotted host labels, no ':<port>' suffix, not a bare IP literal), per the shape assertion and the member's documentation.
    Actual:   '127.0.0.1:33103' — an IP-literal-plus-port authority. The address and port are per-run values; the host:port FORM is the requirement that is violated.
  Smithy: GetPortal GET /v2/portals/{PortalId}, code 200; EndpointConfigurationResponse.PortalDefaultDomainName -> __stringMin3Max256, jsonName 'portalDefaultDomainName', doc 'The portal default domain name. This domain name is generated and managed by API Gateway.'

Cause 2 of 2 — fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#4, service apigateway, operation UpdatePortal, verdict mismatch, affected_count 1:
  divergence_key: service=apigateway|UpdatePortal|status=200->200|keys=$.endpointConfiguration.portalDefaultDomainName
  status: expected 200, got 200 (status agrees; no error involved)
  $.endpointConfiguration.portalDefaultDomainName: value_mismatch
    Expected: '<shaped-not-asserted>' — the same domain-name-shaped value.
    Actual:   '127.0.0.1:33103' — the emulator's listener address and port.
  Smithy: UpdatePortal PATCH /v2/portals/{PortalId}, code 200, output carries endpointConfiguration -> EndpointConfigurationResponse (same member/constraints as the read view); errors AccessDeniedException 403, BadRequestException 400, ConflictException 409, NotFoundException 404, TooManyRequestsException 429.

Per-run values (listener host and port, generated portal ids, lastModified timestamps, request ids) are not asserted and are not requirements here. The asserted requirement in both causes is the domain-name shape of portalDefaultDomainName.

## Steps to Reproduce
Cause 1 of 2 (GetPortal):
1. git_clone(), then replay_wire_corpus() and locate the cluster service=apigateway|GetPortal|status=200->200|keys=$.endpointConfiguration.portalDefaultDomainName (fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#2; the cluster also covers that fixture's task#5 and apigatewayv2-portal-multiple-isolation#task#4 and #task#5).
2. By hand: POST /v2/portals with authorization, endpointConfiguration and portalContent to create a portal, then GET /v2/portals/{portalId}.
3. Read endpointConfiguration.portalDefaultDomainName from the 200 body. Expected: a DNS domain name (dotted labels, no port). Actual: an '<address>:<port>' literal such as '127.0.0.1:33103'. Confirm the value cannot be resolved by name or used as a CNAME target.

Cause 2 of 2 (UpdatePortal):
1. Replay fixture apigatewayv2-portal-create-update-delete-lifecycle and stop at step task#4 (cluster service=apigateway|UpdatePortal|status=200->200|keys=$.endpointConfiguration.portalDefaultDomainName).
2. By hand: against the portal created above, PATCH /v2/portals/{portalId} changing portalContent (e.g. the description).
3. Read endpointConfiguration.portalDefaultDomainName from the 200 update body. Expected: the same DNS domain name the read view should report. Actual: the '<address>:<port>' listener authority, identical to the read view's defect.
