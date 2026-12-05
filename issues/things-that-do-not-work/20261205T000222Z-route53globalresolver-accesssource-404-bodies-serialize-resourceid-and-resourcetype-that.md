Issue-Source: trace-sweep-divergence
Issue-Trace: route53globalresolver-access-source-validation-and-not-found
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: route53globalresolver-access-source-validation-and-not-found
Issue-Shape-Id: com.amazonaws.route53globalresolver#EC2DNSGlobalResolverCustomerAPI
Issue-Key: route53globalresolver|CreateAccessSource|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|CreateAccessSource|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|GetAccessSource|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|GetAccessSource|4xx->4xx|$.resourceType
Issue-Commit: 741939d1042cb08403bb53ad36b4d1ee253f378e

# AccessSource 404 bodies serialize resourceId and resourceType that AWS omits

> _Note: this issue was identified against the code base at commit `741939d1042cb08403bb53ad36b4d1ee253f378e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAccessSource

## Description
2 divergent replay steps, ONE root cause, on the two access-source paths that resolve an id. Each cause below is its own divergence cluster a fixer must re-replay and close; both come from the same error builder, so one edit closes both, but both must be re-run.

SHARED FAULT

AWS: Smithy ResourceNotFoundException (com.amazonaws.route53globalresolver#ResourceNotFoundException, errorKind client, httpError 404) is a modelled error of both CreateAccessSource (POST /access-sources) and GetAccessSource (GET /access-sources/{accessSourceId}), and the shape models three members — message (@required), resourceId and resourceType (@required). What is actually put on the wire is recorded behavior only: in the recorded 404s of these two operations the response body contains ONLY the `message` member; neither `resourceId` nor `resourceType` appears as a key, not even the @required `resourceType`. The recorded status is 404, the recorded error class is ResourceNotFoundException, and the recorded message is this service's bracketed-code sentence whose fixed text is "[GR-ERR00309] No <kind> found with the ID: " and whose variable parts are the resource-kind token for the id that was looked up and the id taken verbatim from the request path or body. The emulator's message already matches on both steps; only the two extra keys diverge. Hypothesis: the live service serializes this error from a server-side model in which the locator members are not populated for an id-lookup miss, so the modelled @required on resourceType is not honoured on the wire.

Emulator: the status (404), the error class and the message are all correct, but the body additionally carries `resourceId` set to the id from the request and `resourceType` set to the resource-kind token. Replay reports this on both steps as "$.resourceId: type_mismatch (expected None, got '<id>')" and "$.resourceType: type_mismatch (expected None, got '<kind>')".

Why: a client that branches on the presence of these members gets the opposite answer from the emulator than from AWS. Code written against AWS has to parse the kind and the id out of the message sentence because AWS never sends them as fields; code written against the emulator reads resourceType/resourceId directly and then breaks against the real service with a missing-field error or a silent None. SDK error-shape assertions and conformance tooling that compare the serialized error body key-for-key fail on the two extra keys.

Fix: the ResourceNotFoundException constructor in this crate's state module — crate::state::not_found(kind, id) — which populates resource_id: Some(...) and resource_type: <kind>. It must leave both members unset so the serializer emits a body with `message` alone, with the kind and id carried only in the message text. Both access-source paths route through that one builder, so the change belongs there and not in the two handlers.

RELATED OPEN ISSUE: 20261128T202346Z-route53globalresolver-every-resourcenotfoundexception-body-carries-resourceid-and-resourcetype.md describes the same builder fault, but its replay pointer names only the DNS-view, firewall-domain-list, firewall-rule and global-resolver steps. It does NOT cover the two access-source clusters below, which replay reports as unowned, so they are filed here and must be re-replayed in their own right even if that issue is closed first.

CAUSES (both must be re-replayed)

Cause 1 of 2: CreateAccessSource, a create whose `dnsViewId` names no DNS view. fixture route53globalresolver-access-source-validation-and-not-found, step task#2. Expected a 404 body with `message` alone; the emulator also sends resourceId = the missing DNS view id from the request and resourceType = 'DnsView'. Message matches.

Cause 2 of 2: GetAccessSource, a read of an `accessSourceId` path label that names nothing. fixture route53globalresolver-access-source-validation-and-not-found, step task#3. Expected a 404 body with `message` alone; the emulator also sends resourceId = the missing access source id from the request and resourceType = 'AccessSource'. Message matches.

Traces: route53globalresolver-access-source-validation-and-not-found#task#2 (CreateAccessSource), route53globalresolver-access-source-validation-and-not-found#task#3 (GetAccessSource).

## Evidence
Replay of the simparity-wire-aws-v1 wire corpus against the emulator built from this checkout. Status agrees on both steps (expected 404, actual 404) and so does the message; the bodies differ by two extra keys.

Expected (recorded AWS) on both steps: a ResourceNotFoundException body whose only member is `message`; $.resourceId and $.resourceType are absent (replay's "expected None").

Actual (emulator), per step, replay detail verbatim:
- route53globalresolver-access-source-validation-and-not-found#task#2, CreateAccessSource, expected_status 404 / actual_status 404: "$.resourceId: type_mismatch (expected None, got 'rslvr-dnsview-sim2real-probe-missing-03feadb7') | $.resourceType: type_mismatch (expected None, got 'DnsView')".
- route53globalresolver-access-source-validation-and-not-found#task#3, GetAccessSource, expected_status 404 / actual_status 404: "$.resourceId: type_mismatch (expected None, got 'rslvr-as-sim2real-probe-missing-ba13789e') | $.resourceType: type_mismatch (expected None, got 'AccessSource')".

The id strings above are this run's generated probe ids and are NOT part of the requirement: the requirement is that neither key appears at all, whatever the id.

Model evidence: smithy_query(query="operation", operation="CreateAccessSource,GetAccessSource", model_path="services/service-com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi/smithy-model/com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi.json") -> both bind ResourceNotFoundException (errorKind client, httpError 404); GetAccessSource is GET /access-sources/{accessSourceId} with accessSourceId @required @httpLabel, CreateAccessSource is POST /access-sources with dnsViewId @required. The recordings show the live service omitting both locator members regardless of the shape's modelled members.

Source evidence: services/service-com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi/src/state.rs:841-847 — `not_found(kind, id)` sets resource_id: Some(id.to_string()) and resource_type: kind.to_string() alongside the message; the doc comment at :831-840 states the intent ("so a client branching on them does not have to read the sentence"), which is the assumption the recordings contradict. services/service-com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi/src/ops/create_access_source.rs:219-224 is the CreateAccessSource call site.

## Steps to Reproduce
1. git clone the repo and build the emulator from this checkout.
2. Replay the simparity-wire-aws-v1 wire corpus against it (replay_wire_corpus).
3. Inspect fixture route53globalresolver-access-source-validation-and-not-found, step task#2: POST /access-sources with a dnsViewId that no earlier step created. The 404 body contains three keys — message, resourceId, resourceType; the recorded AWS body contains only message.
4. Inspect step task#3 of the same fixture: GET /access-sources/<id that was never created>. Same two extra keys, with resourceType 'AccessSource'.
5. Equivalent single-call reproduction: GET /access-sources/rslvr-as-does-not-exist against a fresh emulator returns 404 with resourceId/resourceType populated; AWS returns 404 with message alone.
