Issue-Source: trace-sweep-divergence
Issue-Trace: route53globalresolver-access-source-validation-and-not-found
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: route53globalresolver-access-source-validation-and-not-found
Issue-Shape-Id: com.amazonaws.route53globalresolver#EC2DNSGlobalResolverCustomerAPI
Issue-Key: route53globalresolver|CreateAccessSource|4xx->4xx|$.message
Issue-Key: route53globalresolver|CreateAccessSource|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: route53globalresolver|CreateAccessSource|4xx->4xx|status
Issue-Commit: 741939d1042cb08403bb53ad36b4d1ee253f378e

# CreateAccessSource accepts a non-routable CIDR instead of refusing it with ValidationException

> _Note: this issue was identified against the code base at commit `741939d1042cb08403bb53ad36b4d1ee253f378e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAccessSource

## Description
ONE cause. CreateAccessSource does not implement the CIDR-routability rule the real service applies to its `cidr` member, so a request that AWS refuses as a bad input is instead carried forward into parent resolution and answered as a missing DNS view.

Cause 1 of 1: CreateAccessSource with a `cidr` that contains only non-routable addresses. fixture route53globalresolver-access-source-validation-and-not-found, step task#1.

AWS: Smithy CreateAccessSource (POST /access-sources) models both ValidationException (errorKind client, httpError 400) and ResourceNotFoundException (errorKind client, httpError 404); its input members are cidr (Cidr, @length 0..43, documented "The IP address or CIDR range that is allowed to send DNS queries to the Route 53 Global Resolver"), dnsViewId (ResourceId, @required, @length 1..64, pattern ^[-.a-zA-Z0-9]+$), protocol (DnsProtocol, @required), ipAddressType, name, coreNetworkEndpointId, segment, clientToken, tags. The model states no routability constraint on cidr, so for the rule itself this is recorded behavior only: the recorded response for this request is HTTP 400 with the ValidationException body message "[GR-ERR00302] Provided CIDR only includes non-routable IPs". That message is entirely fixed text for this error class — the bracketed service code GR-ERR00302 plus the sentence — with no part taken from the request, so the requirement is the sentence verbatim and the 400 status, not any value out of one run. The recording also fixes the ORDER in which the two refusals are decided: the same request's dnsViewId names a DNS view that no step of the fixture ever created (the following step task#2 of the same fixture gets the service's 404 for that very id), yet AWS still answers 400 for the CIDR. So the member-level refusal is decided BEFORE the dnsViewId is resolved against the store.

Emulator: replay reports status expected 400, got 404; $.message value_mismatch (expected '[GR-ERR00302] Provided CIDR only includes non-routable IPs', got '[GR-ERR00309] No DnsView found with the ID: <dnsViewId from the request>'); $headers.x-amzn-errortype shape_mismatch (expected <shaped-not-asserted>, got 'ResourceNotFoundException'). The request-shaped refusal built in the handler before any id is resolved (crate::state::RequestedAccessSource::of) accepts the non-routable CIDR, so control reaches the DNS-view lookup and the request is refused for the view it points at. No routability rule and no GR-ERR00302 code exist in this crate's refusal vocabulary at all (the only not-found/validation codes defined are GR-ERR00309 and GR-ERR02300), so the check is missing rather than merely mis-ordered; because the member-level refusal already runs first, adding the rule in that same place also gets the ordering right.

Why: a client gets the wrong error CLASS and the wrong HTTP status for a bad input. ValidationException (400) tells a caller to fix the request's CIDR and never retry; ResourceNotFoundException (404) tells it the DNS view is gone, which sends SDK retry/error-handling code and provisioning scripts down the create-the-parent-first path, or makes them fail with a resource error that no amount of resource creation will clear. Code that branches on the GR-ERR00302 code to surface "your CIDR is not routable" to a user never sees it, and conformance tooling asserting the 400/ValidationException pair for this input fails.

Fix: the CreateAccessSource request validation — the member-level refusal builder for an asked-for access source in this service's state module (crate::state::RequestedAccessSource::of, the step the handler runs before it resolves dnsViewId), with the GR-ERR00302 ValidationException worded there. It belongs there and not in the handler body, because that is the one place a CreateAccessSource request is refused for its own members ahead of parent resolution.

Traces: route53globalresolver-access-source-validation-and-not-found#task#1 (CreateAccessSource).

## Evidence
Replay of the simparity-wire-aws-v1 wire corpus against the emulator built from this checkout.

Step route53globalresolver-access-source-validation-and-not-found#task#1, operation CreateAccessSource:
- Expected (recorded AWS): HTTP 400, ValidationException, body message "[GR-ERR00302] Provided CIDR only includes non-routable IPs".
- Actual (emulator): HTTP 404, x-amzn-errortype: ResourceNotFoundException, body message "[GR-ERR00309] No DnsView found with the ID: rslvr-dnsview-sim2real-probe-missing-03feadb7".
- Replay detail verbatim: "status: expected 400, got 404 | $.message: value_mismatch (expected '[GR-ERR00302] Provided CIDR only includes non-routable IPs', got '[GR-ERR00309] No DnsView found with the ID: rslvr-dnsview-sim2real-probe-missing-03feadb7') | $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'ResourceNotFoundException')".

The id string rslvr-dnsview-sim2real-probe-missing-03feadb7 is this run's generated probe id and is NOT part of the requirement; it is the same id step task#2 of this fixture is answered 404 for, which is what shows the CIDR refusal is decided ahead of the DNS-view lookup.

Model evidence: smithy_query(query="operation", operation="CreateAccessSource", model_path="services/service-com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi/smithy-model/com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi.json") -> http POST /access-sources code 200; errors include ValidationException (client, 400) and ResourceNotFoundException (client, 404); input cidr Cidr @length 0..43, dnsViewId @required. No routability constraint is modelled, so the rule and its wording come from the recording.

Source evidence: services/service-com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi/src/ops/create_access_source.rs:200-224 — RequestedAccessSource::of(&input) is mapped to ValidationException first (lines 203-207) and the dns_views lookup that produces crate::state::not_found(DNS_VIEW_KIND, ...) follows at lines 219-224; the CIDR passed the first step, so the routability rule is absent from it. services/service-com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi/src/state.rs:79-95 defines only GR-ERR00309 and GR-ERR02300 as this service's bracketed refusal codes; GR-ERR00302 appears nowhere.

## Steps to Reproduce
1. git clone the repo and build the emulator from this checkout.
2. Replay the simparity-wire-aws-v1 wire corpus against it (replay_wire_corpus).
3. Inspect fixture route53globalresolver-access-source-validation-and-not-found, step task#1: POST /access-sources with a `cidr` whose range contains only non-routable addresses, a `protocol`, and a `dnsViewId` that no earlier step of the fixture created.
4. Observe the emulator answers 404 ResourceNotFoundException "[GR-ERR00309] No DnsView found with the ID: ..." where the recording is 400 ValidationException "[GR-ERR00302] Provided CIDR only includes non-routable IPs".
5. Equivalent single-call reproduction against a fresh emulator: POST /access-sources with a non-routable cidr and any dnsViewId -> 404 for the view; AWS answers 400 with the GR-ERR00302 sentence regardless of whether the view exists.
