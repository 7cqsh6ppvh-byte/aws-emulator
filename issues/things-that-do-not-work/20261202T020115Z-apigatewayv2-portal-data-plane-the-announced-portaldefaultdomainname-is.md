Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2.disable-portal-revokes-access-server-side apigatewayv2.e2e-portal-product-publish-flow
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigatewayv2.disable-portal-revokes-access-server-side|run#7|PublishedUrlRejected|url = f"{ctx.endpoint_url(domain)}/"
Issue-Key: apigatewayv2.e2e-portal-product-publish-flow|_fetch_status#15|PublishedUrlRejected|req = urllib.request.Request(f"{ctx.endpoint_url(host)}{path}", method="GET")
Issue-Commit: 929198105259aedecc9dc126a54f647e5f2abf10

# apigatewayv2 portal data plane: the announced PortalDefaultDomainName is still not a host the emulator serves, so a PUBLISHED portal site is unreachable (1 cause)

> _Note: this issue was identified against the code base at commit `929198105259aedecc9dc126a54f647e5f2abf10`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePortal

## Description
REOPENS 20261126T210550Z-apigatewayv2-portal-data-plane-the-portaldefaultdomainname-announced-for.md: its fix left the call refused. That issue was resolved carrying exactly these two replay keys (apigatewayv2.disable-portal-revokes-access-server-side, apigatewayv2.e2e-portal-product-publish-flow), and both still fail on the same cause, in the same place, with the same refusal shape — the address the emulator publishes for a portal is not an address the emulator is reached on, so the probe is refused before any request is sent. (The same cause is also reported from the WIRE corpus by the resolved 20261119T122508Z-apigateway-createportal-announces-a-portal-default-domain-the.md; a resolved issue covers nothing, so this is filed here.)

Cause 1 of 1: the portal default domain the emulator announces in endpointConfiguration.portalDefaultDomainName is an AWS-shaped hostname that no emulator listener claims, so the portal's website cannot be addressed at all and neither the publish-makes-it-serve nor the disable-revokes-access-server-side behaviour is observable. Failing checks: apigatewayv2.disable-portal-revokes-access-server-side, apigatewayv2.e2e-portal-product-publish-flow.

AWS: Smithy (com.amazonaws.apigatewayv2#ApiGatewayV2) CreatePortal POST /v2/portals (201) and GetPortal GET /v2/portals/{PortalId} (200) both return EndpointConfiguration (jsonName endpointConfiguration) whose member PortalDefaultDomainName (jsonName portalDefaultDomainName, @required, @length min 3 max 256) is documented "The portal default domain name. This domain name is generated and managed by API Gateway." API Gateway does not merely generate that name, it serves the portal on it: after PublishPortal (POST /v2/portals/{PortalId}/publish, 202) drives PublishStatus (enum PublishStatus: PUBLISHED, PUBLISH_IN_PROGRESS, PUBLISH_FAILED, DISABLE_IN_PROGRESS, DISABLE_FAILED, DISABLED) to PUBLISHED, GET / on that host answers HTTP 200 with the portal site; after DisablePortal (DELETE /v2/portals/{PortalId}/publish, 204) drives it to DISABLED, GET / on the same host stops answering 200 and keeps not answering 200. The portal id, the Region label and the host suffix of any one run are per-run values and are not the requirement; that the announced host is one the service answers the portal on IS.

Emulator: the portal representation hands out a host the emulator does not claim. Replaying either check, the harness reads endpointConfiguration.portalDefaultDomainName verbatim out of the emulator's own CreatePortal/GetPortal body and is refused before issuing anything: "simparity.published.PublishedUrlRejected: endpoint_url was given https://p-<portalId>.apigw-portal.<region>.localhost (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". Nothing registers the minted default domain with a listener/host matcher, so the single address the response advertises is served by nobody; the publish/disable transition is observable only in the PublishStatus field, never on the data plane.

Why: a client reads this member to build https://<portalDefaultDomainName>/ for the portal's consumers and to point a CNAME/Route 53 alias at the portal. Against AWS that address serves the portal while PUBLISHED and stops serving it after DisablePortal. Against the emulator a portal that was created and published successfully is unreachable by the only address its own response gives out, so a consumer cannot tell a published portal from a disabled one from the data plane and the portal data plane is effectively absent.

Fix: the portal host-claim registration that must pair with the portal representation — the CreatePortal handler and the portal state that mints the default domain, plus the portal data-plane host matcher that must serve that host with the portal's content only while PublishStatus is PUBLISHED and stop serving it once DisablePortal has driven the status to DISABLED.

Traces: apigatewayv2.disable-portal-revokes-access-server-side (publish-200 / disable-non-200 probe on the announced domain), apigatewayv2.e2e-portal-product-publish-flow (portal product + product page attached, then publish/disable).

## Evidence
Behavioral suite replay against the emulator built from this checkout (330/403 passed; bootstrap_signal false, the emulator is serving — 191/222 apigatewayv2 checks pass).

Both checks abort identically, before any HTTP request reaches the announced host:

  #### [mismatch] apigatewayv2.disable-portal-revokes-access-server-side
  Error: File "context.py", line 708, in endpoint_route
    return self._published_target(url, "endpoint_url"), {}
  File "context.py", line 724, in _published_target
    raise PublishedUrlRejected(f"{message}: {problem[1]}", problem[0], value_class(value))
  simparity.published.PublishedUrlRejected: endpoint_url was given https://p-z1hvlts8lq.apigw-portal.us-west-2.localhost (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:46109/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

  #### [mismatch] apigatewayv2.e2e-portal-product-publish-flow
  Error: the same PublishedUrlRejected on endpoint_url https://p-z1hvlts8lq.apigw-portal.us-west-2.localhost (emulator port 43345 in that run)

The rejected value is read straight from the emulator's response: portal["EndpointConfiguration"]["PortalDefaultDomainName"].

Expected (AWS): endpointConfiguration.portalDefaultDomainName names a host the service serves the portal on; GET https://<that host>/ answers 200 while GetPortal reports PublishStatus PUBLISHED, and answers non-200 on every probe once DisablePortal has driven PublishStatus to DISABLED.
Actual (emulator): the member names a host no listener claims, so the probe cannot be addressed to the emulator at all and no publish/disable effect is observable on the announced domain.

Per-run values here — the portal id 'z1hvlts8lq', the Region label 'us-west-2', the '.apigw-portal.<region>.localhost' suffix and the emulator ports 46109/43345 — are not part of the requirement; the requirement is that the announced domain be a host the emulator owns and serves the portal on, gated on PublishStatus.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral suite (simparity-behavioral-aws-v1).
2. Replay apigatewayv2.e2e-portal-product-publish-flow: CreatePortalProduct, create its product page, then CreatePortal with Authorization={'None':{}}, EndpointConfiguration={'None':{}}, PortalContent={...} and IncludedPortalProductArns=[the product ARN].
3. Read EndpointConfiguration.PortalDefaultDomainName from the 201 body (and from GetPortal): it is 'p-<portalId>.apigw-portal.<region>.localhost'.
4. PublishPortal(PortalId=...) and poll GetPortal until PublishStatus == PUBLISHED.
5. Issue GET / against the announced domain. No emulator listener claims that host, so the request cannot be addressed to the emulator (the harness refuses it as host_not_own). Expected: HTTP 200 serving the portal site.
6. DisablePortal(PortalId=...), poll until PublishStatus == DISABLED, then GET / against the same domain repeatedly. Expected: every probe non-200, and the revocation holds.
7. Replay apigatewayv2.disable-portal-revokes-access-server-side for the same failure without the portal-product setup.
