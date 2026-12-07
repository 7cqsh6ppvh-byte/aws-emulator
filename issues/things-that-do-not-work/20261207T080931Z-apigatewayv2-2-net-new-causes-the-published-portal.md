Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2.disable-portal-revokes-access-server-side apigatewayv2.e2e-portal-product-publish-flow apigatewayv2.http-proxy-payload-format-version-2-rejected
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigatewayv2.disable-portal-revokes-access-server-side|run#7|PublishedUrlRejected|url = f"{ctx.endpoint_url(domain)}/"
Issue-Key: apigatewayv2.e2e-portal-product-publish-flow|_fetch_status#15|PublishedUrlRejected|req = urllib.request.Request(f"{ctx.endpoint_url(host)}{path}", method="GET")
Issue-Key: apigatewayv2.http-proxy-payload-format-version-2-rejected|run#10|AssertionError|assert message == PFV2_HTTP_PROXY_MESSAGE, (
Issue-Commit: 55b49505570b3fbb1cfe97d232a757931f3e292e

# apigatewayv2: 2 net-new causes — the published portal website is served on no reachable address, and the HTTP_PROXY PayloadFormatVersion 2.0 refusal is re-worded

> _Note: this issue was identified against the code base at commit `55b49505570b3fbb1cfe97d232a757931f3e292e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PublishPortal

## Description
Two independent ApiGatewayV2 defects, one in the portal data plane and one in the integration-validation message. BOTH must be closed before this issue is submitted.

Cause 1 of 2: a PUBLISHED portal's default domain is not an address the emulator serves, so the portal website never answers and DisablePortal's revocation is unobservable.
Failing checks: apigatewayv2.disable-portal-revokes-access-server-side, apigatewayv2.e2e-portal-product-publish-flow.
AWS: Smithy com.amazonaws.apigatewayv2 — CreatePortal/GetPortal output member EndpointConfiguration (jsonName endpointConfiguration) targets EndpointConfigurationResponse, whose PortalDefaultDomainName (jsonName portalDefaultDomainName) is @required, @length 3..256 and documented "The portal default domain name. This domain name is generated and managed by API Gateway." PublishPortal is POST /v2/portals/{PortalId}/publish code 202 and DisablePortal is DELETE /v2/portals/{PortalId}/publish code 204; AWS documents (apigateway-portals-disable-portal) that publishing takes the portal's website online at that generated domain and DisablePortal takes the website offline, not merely flipping PublishStatus. So the contract is: once GetPortal reports PublishStatus PUBLISHED, an HTTP GET of https://<portalDefaultDomainName>/ answers 200; once GetPortal reports DISABLED, that same GET stops answering 200 and keeps not answering 200 on follow-up requests. Recorded behavior only for the exact body served at that domain.
Emulator: GetPortal/CreatePortal publish portalDefaultDomainName as a host of the form p-<portalId>.apigw-portal.<region>.localhost (recorded run: 'p-z1hvlts8lq.apigw-portal.us-west-2.localhost'). That host is not one the emulator serves or can be reached on: the harness refuses to even dial it — "endpoint_url was given https://p-z1hvlts8lq.apigw-portal.us-west-2.localhost (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". The portal id, region label, host and port are per-run values; the defect is that the announced portal address is an address the emulator does not answer on, so no portal website exists at any address. Neither the published-200 leg nor the post-DisablePortal revocation leg can be reached.
Why: a client of the portal feature takes portalDefaultDomainName from CreatePortal/GetPortal, builds https://<domain>/ and serves it to end users (and points DNS at it). Against the emulator that URL answers nothing, so the whole publish/disable lifecycle silently has no effect: code that verifies a portal went live, or that access was revoked after DisablePortal, cannot distinguish a working portal from a dead one and will pass against a portal that was never taken offline.
Fix: the portal data plane plus the portal default-domain minting in the apigatewayv2 portal handlers/state — the portal must actually be served (a portal listener, or the per-resource listener the harness describes), and the domain published in every portal view (create, read, update, list) must be the host:port a client can reach that listener on, serving 200 while PublishStatus is PUBLISHED and refusing after DisablePortal. Note for the fixer: open wire issue 20261206T193822Z-apigateway-portal-getportal-and-updateportal-responses-still-publish.md requires that value be a generated DNS-shaped name rather than an <ip>:<port> authority, and open issue 20261113T182955Z-apigateway-listportals-summaries-publish-a-host-port-portal.md says the same of ListPortals; neither covers this cause (they are about the FORM of the member, not about anything being served there), and the fix must satisfy both — a name the emulator resolves/serves itself, not a name nothing answers on.
Traces: apigatewayv2.disable-portal-revokes-access-server-side (fails dialling the published domain after PublishPortal reaches PUBLISHED), apigatewayv2.e2e-portal-product-publish-flow (same refusal with a PortalProduct/ProductPage attached).

Cause 2 of 2: CreateIntegration/UpdateIntegration refuse PayloadFormatVersion 2.0 on an HTTP_PROXY integration with the unknown-version message instead of AWS's type-specific one.
Failing check: apigatewayv2.http-proxy-payload-format-version-2-rejected.
AWS: Smithy CreateIntegration (POST /v2/apis/{ApiId}/integrations, code 201) and UpdateIntegration (PATCH /v2/apis/{ApiId}/integrations/{IntegrationId}, code 200) model PayloadFormatVersion as StringWithLengthBetween1And64 with no enum and both list BadRequestException httpError 400; the model states the error class and status but not the sentence, so the text is recorded behavior only. AWS draws two different refusals: an unrecognised version value yields 'Unsupported PayloadFormatVersion: <value>', while a version that exists but is illegal for the integration's type yields 'PayloadFormatVersion <value> is not supported for integration of type <integrationType>'. For HTTP_PROXY + 2.0 the second applies: 400 BadRequestException, message 'PayloadFormatVersion 2.0 is not supported for integration of type HTTP_PROXY'. In that message the fixed text is 'PayloadFormatVersion ', ' is not supported for integration of type '; the variable parts are the payloadFormatVersion value and the integrationType, both copied from the request. The refusal must also be total: no integration is minted by the refused CreateIntegration, and the refused UpdateIntegration leaves the stored PayloadFormatVersion 1.0 and IntegrationType HTTP_PROXY untouched.
Emulator: answers 400 BadRequestException (the code matches) with message 'Unsupported PayloadFormatVersion: 2.0' — the unknown-value sentence, which drops the integration type and does not say the version is unsupported *for that type*. The emulator appears to have collapsed both AWS refusals onto the unknown-value wording.
Why: BadRequestException carries no error subtype here, so clients, CLI users and test suites classify API Gateway refusals by message. A caller that configured a legal version on the wrong integration type is told the version itself is unsupported, which points at the wrong fix, and any client matching AWS's 'not supported for integration of type' text fails to classify the refusal at all.
Fix: the payloadFormatVersion validation shared by the CreateIntegration and UpdateIntegration handlers — it must distinguish an unrecognised version value from a known version that is illegal for the requested integrationType and emit AWS's corresponding sentence with the request's values interpolated. Related but NOT covering: open issue 20261205T074553Z-apigatewayv2-updatedeployment-status-and-createintegration-payloadformatversion-refusal-diverge.md reports the OTHER branch (AWS_PROXY with an unrecognised value must read 'Unsupported PayloadFormatVersion: <v>'); closing that branch by emitting the unknown-value sentence unconditionally is what this cause is about, so both branches must coexist.
Traces: apigatewayv2.http-proxy-payload-format-version-2-rejected (assertion at check line 65: expected 'PayloadFormatVersion 2.0 is not supported for integration of type HTTP_PROXY', got 'Unsupported PayloadFormatVersion: 2.0'). The check asserts the same message on the UpdateIntegration path and the no-partial-apply invariants after it, which are unreached while the create message diverges.

## Evidence
Behavioral suite simparity-behavioral-aws-v1: 377/403 passed (93.5%), 25 mismatched, 1 errored, bootstrap_signal false.

Cause 1 — [mismatch] apigatewayv2.disable-portal-revokes-access-server-side and [mismatch] apigatewayv2.e2e-portal-product-publish-flow, both unowned (no ALREADY FILED / OWNED marker):
  context.py line 708 endpoint_route -> _published_target -> simparity.published.PublishedUrlRejected: "endpoint_url was given https://p-z1hvlts8lq.apigw-portal.us-west-2.localhost (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:34933/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener" (the second check shows the identical refusal with port 38059).
  The value under test is EndpointConfiguration.PortalDefaultDomainName returned by CreatePortal/GetPortal after PublishPortal drove PublishStatus to PUBLISHED.
  Expected: GET https://<portalDefaultDomainName>/ answers 200 while PUBLISHED; after DisablePortal (GetPortal reports DISABLED) the same GET answers non-200 and stays non-200 on three follow-up probes.
  Actual: the announced host is not served by the emulator at all, so no probe is possible — neither 200 while published nor a revocation after DisablePortal is observable. Host, port, portal id and region label are per-run values and are not requirements; the requirement is that the announced address be one the emulator serves the portal site on.

Cause 2 — [mismatch] apigatewayv2.http-proxy-payload-format-version-2-rejected, unowned:
  check_apigatewayv2_http_proxy_payload_format_version_2_rejected.py line 65: AssertionError: expected the exact HTTP_PROXY PayloadFormatVersion refusal on create, got 'Unsupported PayloadFormatVersion: 2.0'.
  Request: CreateIntegration(ApiId=<http api>, IntegrationType='HTTP_PROXY', IntegrationUri='https://example.com/backend2', IntegrationMethod='GET', PayloadFormatVersion='2.0') after the same API round-tripped an HTTP_PROXY integration with PayloadFormatVersion 1.0.
  Expected: 400, Error.Code 'BadRequestException', Error.Message 'PayloadFormatVersion 2.0 is not supported for integration of type HTTP_PROXY'.
  Actual: 400, Error.Code 'BadRequestException' (matches), Error.Message 'Unsupported PayloadFormatVersion: 2.0'.
  Fixed text of AWS's message: 'PayloadFormatVersion ' + <value from the request> + ' is not supported for integration of type ' + <integrationType from the request>.

## Steps to Reproduce
1. git_clone(), then run_behavioral_suite(). Both causes appear as unowned mismatches under the 'apigatewayv2' heading.

Cause 1 (portal website never served):
  a. CreatePortal(Authorization={'None':{}}, EndpointConfiguration={'None':{}}, PortalContent={...}) and read EndpointConfiguration.PortalDefaultDomainName.
  b. PublishPortal(PortalId=...) and poll GetPortal until PublishStatus == 'PUBLISHED'.
  c. GET https://<portalDefaultDomainName>/.
     Expected: HTTP 200 from the portal website.
     Actual: the domain is a host the emulator does not serve (recorded run: p-<portalId>.apigw-portal.<region>.localhost); nothing listens there and the harness refuses the address as not one of the emulator's own hosts.
  d. DisablePortal(PortalId=...), poll GetPortal until PublishStatus == 'DISABLED', GET the same URL again: the revocation that AWS makes observable (non-200, repeatedly) cannot be observed because step (c) never served anything.
  e. Replay apigatewayv2.disable-portal-revokes-access-server-side and apigatewayv2.e2e-portal-product-publish-flow.

Cause 2 (HTTP_PROXY PayloadFormatVersion refusal message):
  a. CreateApi(ProtocolType='HTTP'), then CreateIntegration with IntegrationType='HTTP_PROXY', IntegrationUri='https://example.com/backend', IntegrationMethod='GET', PayloadFormatVersion='1.0' (succeeds, round-trips 1.0).
  b. CreateIntegration again with the same type and PayloadFormatVersion='2.0'.
     Expected: 400 BadRequestException 'PayloadFormatVersion 2.0 is not supported for integration of type HTTP_PROXY'.
     Actual: 400 BadRequestException 'Unsupported PayloadFormatVersion: 2.0'.
  c. UpdateIntegration(ApiId, IntegrationId=<the 1.0 integration>, PayloadFormatVersion='2.0'): the same AWS message is required, and GetIntegration must still read PayloadFormatVersion '1.0' and IntegrationType 'HTTP_PROXY'.
  d. Control that must keep working: CreateIntegration with IntegrationType='AWS_PROXY' and PayloadFormatVersion='2.0' succeeds and round-trips '2.0'.
  e. Replay apigatewayv2.http-proxy-payload-format-version-2-rejected.
