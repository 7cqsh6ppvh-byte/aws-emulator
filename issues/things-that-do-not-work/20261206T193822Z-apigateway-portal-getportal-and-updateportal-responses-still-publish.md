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
Issue-Commit: 4bf8386c939839144bce22cb55416edfef94ca29

# apigateway portal GetPortal and UpdatePortal responses still publish the emulator's listener authority as portalDefaultDomainName (REOPENS, 2 causes)

> _Note: this issue was identified against the code base at commit `4bf8386c939839144bce22cb55416edfef94ca29`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPortal

## Description
The portal READ and UPDATE views still answer with the emulator's own data-listener authority in `endpointConfiguration.portalDefaultDomainName`, so neither response carries a domain name at all. Two clusters, one shared root cause in the portal representation these two handlers serialize; BOTH must be closed before this issue is submitted. Both clusters are reported with empty stub_path and empty owned_by.

Cause 1 of 2 - GetPortal publishes portalDefaultDomainName as an `<ip>:<port>` authority (fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#2; same cluster also at apigatewayv2-portal-create-update-delete-lifecycle#task#5, apigatewayv2-portal-multiple-isolation#task#4 and #task#5).
AWS: Smithy apigatewayv2 (restJson1) GetPortal - GET /v2/portals/{PortalId}, success code 200, output member EndpointConfiguration (jsonName `endpointConfiguration`) targets EndpointConfigurationResponse. Its PortalDefaultDomainName (jsonName `portalDefaultDomainName`) is @required with @length min 3 max 256 and is documented "The portal default domain name. This domain name is generated and managed by API Gateway." The member is therefore a DNS domain name the service mints for the portal: dot-separated host labels only - no scheme, no `:port` authority, no path, and not an IP literal. The recording asserts the member by SHAPE rather than by one literal value, because the generated name is per-account; the portal id and region inside such a name are state values, not requirements.
Emulator: answers 200 with the rest of the portal body correct (portalArn, portalId, portalContent, publishStatus, preview, tags, includedPortalProductArns all match) but fills `endpointConfiguration.portalDefaultDomainName` with its own loopback listener authority in `<ip>:<port>` form (recorded run: `127.0.0.1:41343`). The particular address and port are per-run; the divergence is the FORM - a port-bearing IP literal where a DNS name is required (verdict value_mismatch on that key).
Why: GetPortal is where a client re-reads a portal's address after creation - to build `https://<portalDefaultDomainName>`, to point a CNAME / Route 53 alias record at the portal, or to validate the portal's host name. A host:port IP literal is not a DNS name, so DNS wiring is impossible, URL construction yields an unusable address, and any client-side hostname validation rejects the portal that AWS would have described successfully.
Fix: the portal representation builder shared by the portal read path and its serializer in the apigateway/apigatewayv2 portal handler - the stored/derived default domain name must be a generated DNS domain name for the portal (host labels only), not the emulator's data-listener host:port. The value must be minted once in the portal state and rendered identically by every view (create, read, update, list).
Traces: apigatewayv2-portal-create-update-delete-lifecycle#task#2 and #task#5, apigatewayv2-portal-multiple-isolation#task#4 and #task#5 (GetPortal, 200 vs 200, key $.endpointConfiguration.portalDefaultDomainName).

Cause 2 of 2 - UpdatePortal's response republishes the same malformed member (fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#4).
AWS: Smithy apigatewayv2 UpdatePortal - PATCH /v2/portals/{PortalId}, success code 200; its output carries the same EndpointConfiguration member targeting EndpointConfigurationResponse, so the updated portal's `portalDefaultDomainName` is the same @required, @length 3..256, API-Gateway-generated DNS domain name. An update of the portal's content/authorization does not change that name, and the response must still present it in domain-name form.
Emulator: answers 200 and echoes the same `<ip>:<port>` listener authority for `endpointConfiguration.portalDefaultDomainName` (recorded run: `127.0.0.1:41343`), confirming the defect is in the shared portal representation rather than in one read path.
Why: a client that updates a portal and reconciles the returned object against the address it already wired cannot match it, and a client that takes the address from the update response - the usual pattern after changing portal configuration - gets the same unusable port-bearing literal.
Fix: same component as Cause 1; the fix to the shared portal representation must be reflected on the update response path too.
Traces: apigatewayv2-portal-create-update-delete-lifecycle#task#4 (UpdatePortal, 200 vs 200, key $.endpointConfiguration.portalDefaultDomainName).

This REOPENS a previously-closed fault class: resolved issues 20261103T032504Z-apigateway-portal-responses-return-a-host-port-url.md, 20261123T034529Z-apigateway-portal-reads-publish-a-host-port-portaldefaultdomainname.md, 20261128T021230Z-apigateway-getportal-and-updateportal-publish-portaldefaultdomainname-as-a.md and 20261201T060209Z-apigateway-portal-read-and-update-views-publish-portaldefaultdomainname.md all reported this same member on the read/update views, and are all in the resolved folder while the divergence is still live - a resolved issue never covers a failure, and the replay reports these two clusters with empty owned_by. Related but NOT covering, because they carry different replay keys and different operations: open issue 20261113T182955Z-apigateway-listportals-summaries-publish-a-host-port-portal.md (the ListPortals summary view - whose clusters the replay still reports as owned by it) and open issue 20261203T015014Z-apigateway-export-and-portal-responses-publish-addresses-and.md (CreatePortal, ExportApi and GetProductRestEndpointPage). A fixer should expect one shared root cause with those.

## Evidence
Replay of simparity-wire-aws-v1: emulator_up true, 1225 steps (1189 passed, 35 mismatched, 0 errored, 1 blocked), 18 divergence clusters, score 97.1%, bootstrap_signal false. Both clusters below carry stub_path "" and owned_by [].

Cause 1 - fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#2, service apigateway, operation GetPortal, verdict mismatch, affected_count 4 (also apigatewayv2-portal-create-update-delete-lifecycle#task#5, apigatewayv2-portal-multiple-isolation#task#4 and #task#5):
  divergence_key: service=apigateway|GetPortal|status=200->200|keys=$.endpointConfiguration.portalDefaultDomainName
  status: expected 200, got 200 (status agrees; no error code or message involved)
  $.endpointConfiguration.portalDefaultDomainName: value_mismatch
    Expected: <shaped-not-asserted> - a generated DNS domain name, 3..256 characters, host labels only, no port.
    Actual:   '127.0.0.1:41343' - the emulator's data-listener authority (an IP literal plus a port).
  Smithy: GetPortal GET /v2/portals/{PortalId}, code 200; EndpointConfigurationResponse.PortalDefaultDomainName jsonName portalDefaultDomainName, @required (clientOptional), @length(min 3, max 256), doc "The portal default domain name. This domain name is generated and managed by API Gateway."

Cause 2 - fixture apigatewayv2-portal-create-update-delete-lifecycle, step task#4, service apigateway, operation UpdatePortal, verdict mismatch, affected_count 1:
  divergence_key: service=apigateway|UpdatePortal|status=200->200|keys=$.endpointConfiguration.portalDefaultDomainName
  status: expected 200, got 200
  $.endpointConfiguration.portalDefaultDomainName: value_mismatch
    Expected: <shaped-not-asserted> - as above.
    Actual:   '127.0.0.1:41343'.
  Smithy: UpdatePortal PATCH /v2/portals/{PortalId}, code 200, output EndpointConfiguration -> EndpointConfigurationResponse (same required member and constraints).

In the same bodies the sibling member portalDomainHostedZoneId and every other portal member match, so the divergence is isolated to this one value. The recorded host, port, portal id and lastModified timestamp are per-run values and are not requirements; the requirement is that portalDefaultDomainName be a generated DNS domain name (no port, not an IP literal) within @length 3..256.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(). Both clusters appear with empty stub_path and empty owned_by.

Cause 1 (GetPortal):
  a. Replay fixture apigatewayv2-portal-create-update-delete-lifecycle step task#2, or by hand: POST /v2/portals with authorization, endpointConfiguration and portalContent, then GET /v2/portals/<portalId>.
  b. Read endpointConfiguration.portalDefaultDomainName in the 200 body.
     Expected: a generated DNS domain name for the portal - dot-separated host labels, 3..256 characters, no ':port', not an IP literal.
     Actual: the emulator's '<ip>:<port>' listener authority.
  c. Try to use it: 'https://<portalDefaultDomainName>' is not a usable URL host and the value cannot be used as a CNAME / Route 53 alias target.
  d. The same cluster is reproducible at step task#5 of that fixture and at apigatewayv2-portal-multiple-isolation#task#4 and #task#5.

Cause 2 (UpdatePortal):
  a. Replay the same fixture step task#4, or by hand: PATCH /v2/portals/<portalId> changing portalContent (e.g. its description).
  b. Read endpointConfiguration.portalDefaultDomainName in the 200 body: it is the same '<ip>:<port>' authority instead of the portal's generated domain name, so the update response cannot be reconciled against an AWS-shaped portal address.
