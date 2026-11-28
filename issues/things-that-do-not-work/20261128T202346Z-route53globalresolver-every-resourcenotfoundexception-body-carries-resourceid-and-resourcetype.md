Issue-Source: trace-sweep-divergence
Issue-Trace: route53globalresolver-dns-view-not-found
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: route53globalresolver-dns-view-not-found route53globalresolver-firewall-domain-list-not-found route53globalresolver-firewall-rule-sibling-surface-not-found route53globalresolver-global-resolver-not-found-and-validation
Issue-Shape-Id: com.amazonaws.route53globalresolver#EC2DNSGlobalResolverCustomerAPI
Issue-Key: route53globalresolver|CreateDNSView|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|CreateDNSView|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|GetDNSView|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|GetDNSView|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|ListDNSViews|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|ListDNSViews|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|CreateFirewallDomainList|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|CreateFirewallDomainList|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|GetFirewallDomainList|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|GetFirewallDomainList|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|DeleteFirewallDomainList|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|DeleteFirewallDomainList|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|GetFirewallRule|4xx->4xx|$.message
Issue-Key: route53globalresolver|GetFirewallRule|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|GetFirewallRule|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|GetGlobalResolver|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|GetGlobalResolver|4xx->4xx|$.resourceType
Issue-Key: route53globalresolver|DeleteGlobalResolver|4xx->4xx|$.resourceId
Issue-Key: route53globalresolver|DeleteGlobalResolver|4xx->4xx|$.resourceType
Issue-Commit: 567ea7428bfe79e886b1b0d1e4df394ca2acb900

# route53globalresolver: every ResourceNotFoundException body carries resourceId and resourceType that AWS does not serialize

> _Note: this issue was identified against the code base at commit `567ea7428bfe79e886b1b0d1e4df394ca2acb900`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDNSView

## Description
9 divergent replay steps, ONE root cause, reached from nine different operations. Each cause below is a separate divergence cluster a fixer must re-replay and close; they all come from the same pair of error builders, so a single edit closes all nine, but all nine must be re-run.

SHARED FAULT

AWS: Smithy ResourceNotFoundException (com.amazonaws.route53globalresolver#ResourceNotFoundException, httpError 404) models three members — message (@required, String), resourceId (String, "The unique ID of the resource referenced in the failed request") and resourceType (@required, String, "The resource type of the resource referenced in the failed request"). Recorded behavior only for what is actually put on the wire: in every recorded 404 of this service the response body contains ONLY the `message` member. Neither `resourceId` nor `resourceType` is present as a key — not even the @required `resourceType`. The recorded status is 404 and the recorded error class is ResourceNotFoundException, and the recorded `message` is the service's own bracketed-code sentence (e.g. "[GR-ERR00309] No DnsView found with the ID: <id>"), whose fixed text is "[GR-ERR<nnnnn>] No <kind> found with the ID: " and whose variable parts are the resource kind token and the id taken verbatim from the request. Hypothesis: the live service serializes this shape from a server-side model in which the two locator members are not populated for an id-lookup miss, so the modelled @required on resourceType is not honoured on the wire.

Emulator: the emulator answers the correct status (404), the correct error class and — except for the FirewallRule read path, which is a separate issue — the correct message, but it additionally serializes both locator members: `resourceId` set to the id string from the request and `resourceType` set to the resource-kind token. Replay reports this on every one of the nine steps as `$.resourceId: type_mismatch (expected None, got '<id>')` and `$.resourceType: type_mismatch (expected None, got '<kind>')`.

Why: a client that branches on the presence of these members gets the opposite answer from the emulator than from AWS. Code written against AWS must parse the kind and the id out of the message sentence, because AWS never sends them as fields; code written against the emulator can read resourceType/resourceId directly and will then break against the real service with a missing-field error or a silent None. Conformance tooling and SDK error-shape assertions that compare the serialized error body key-for-key fail on the two extra keys.

Fix: the ResourceNotFoundException constructors in this crate's state module — `not_found(kind, id)` and `listed_global_resolver_not_found(id)` — populate `resource_id: Some(...)` and `resource_type: <kind>`. They must leave both members unset so the serializer emits a body with `message` alone; the resource kind and id stay only in the message text, which is where AWS puts them. Every not-found path in src/ops/ goes through these two builders, so the change belongs there and not in the nine handlers. If any other builder in the crate constructs a ResourceNotFoundException directly, it needs the same treatment.

CAUSES (all nine must be re-replayed)

Cause 1 of 9: CreateDNSView, a create whose globalResolverId path label names no resolver. fixture route53globalresolver-dns-view-not-found, step task#1. Expected 404 body with message only; got resourceId='<missing resolver id>', resourceType='GlobalResolver' as well.

Cause 2 of 9: GetDNSView, a read of a dnsViewId that names nothing. fixture route53globalresolver-dns-view-not-found, step task#2. Extra resourceId='<missing dns view id>', resourceType='DnsView'.

Cause 3 of 9: ListDNSViews, a page whose parent globalResolverId names no resolver. fixture route53globalresolver-dns-view-not-found, step task#6. The message itself matches AWS here (the list path's own [GR-ERR02300] "No GlobalResolver found with ID <id>" wording is correct), so this cause is purely the two extra keys: resourceId='<missing resolver id>', resourceType='GlobalResolver'. This is the `listed_global_resolver_not_found` builder rather than `not_found`.

Cause 4 of 9: CreateFirewallDomainList, a create whose globalResolverId names no resolver. fixture route53globalresolver-firewall-domain-list-not-found, step task#1. Extra resourceId='<missing resolver id>', resourceType='GlobalResolver'.

Cause 5 of 9: GetFirewallDomainList, a read of a firewallDomainListId that names nothing. fixture route53globalresolver-firewall-domain-list-not-found, step task#2. Extra resourceId='<missing domain list id>', resourceType='FirewallDomainList'.

Cause 6 of 9: DeleteFirewallDomainList, a delete of a firewallDomainListId that names nothing. fixture route53globalresolver-firewall-domain-list-not-found, step task#3. Extra resourceId='<missing domain list id>', resourceType='FirewallDomainList'.

Cause 7 of 9: GetFirewallRule, a read of a firewallRuleId that names nothing. fixture route53globalresolver-firewall-rule-sibling-surface-not-found, step task#1. Extra resourceId='<missing firewall rule id>', resourceType='FirewallRule'. This step ALSO diverges on the message code and wording; that is a distinct root cause filed separately and is not in scope here.

Cause 8 of 9: GetGlobalResolver, a read of a globalResolverId that names nothing. fixture route53globalresolver-global-resolver-not-found-and-validation, step task#1. Extra resourceId='<missing resolver id>', resourceType='GlobalResolver'.

Cause 9 of 9: DeleteGlobalResolver, a delete of a globalResolverId that names nothing. fixture route53globalresolver-global-resolver-not-found-and-validation, step task#4. Extra resourceId='<missing resolver id>', resourceType='GlobalResolver'.

No existing open issue covers this service; a search of the open-issue list for "route53globalresolver" returns nothing.

## Evidence
Replay of the simparity-wire-aws-v1 corpus against the emulator built from this checkout. Status agrees on all nine steps (expected 404, actual 404); the bodies do not.

Expected (recorded AWS), for every one of the nine steps — ResourceNotFoundException body with `message` as its only member; `$.resourceId` and `$.resourceType` are absent (replay's "expected None").

Actual (emulator), per step, as reported by replay:
- route53globalresolver-dns-view-not-found#task#1 CreateDNSView: $.resourceId: type_mismatch (expected None, got 'rslvr-sim2real-probe-missing-a5c0900a'); $.resourceType: type_mismatch (expected None, got 'GlobalResolver')
- route53globalresolver-dns-view-not-found#task#2 GetDNSView: $.resourceId got 'rslvr-dnsview-sim2real-probe-missing-ed0a979a'; $.resourceType got 'DnsView'
- route53globalresolver-dns-view-not-found#task#6 ListDNSViews: $.resourceId got 'rslvr-sim2real-probe-missing-a5c0900a'; $.resourceType got 'GlobalResolver'
- route53globalresolver-firewall-domain-list-not-found#task#1 CreateFirewallDomainList: $.resourceId got 'rslvr-sim2real-probe-missing-3a67a9e8'; $.resourceType got 'GlobalResolver'
- route53globalresolver-firewall-domain-list-not-found#task#2 GetFirewallDomainList: $.resourceId got 'rslvr-fdl-sim2real-probe-missing-4df6187a'; $.resourceType got 'FirewallDomainList'
- route53globalresolver-firewall-domain-list-not-found#task#3 DeleteFirewallDomainList: $.resourceId got 'rslvr-fdl-sim2real-probe-missing-4df6187a'; $.resourceType got 'FirewallDomainList'
- route53globalresolver-firewall-rule-sibling-surface-not-found#task#1 GetFirewallRule: $.resourceId got 'rslvr-fr-sim2real-probe-missing-912ca929'; $.resourceType got 'FirewallRule'
- route53globalresolver-global-resolver-not-found-and-validation#task#1 GetGlobalResolver: $.resourceId got 'rslvr-sim2real-probe-missing-7d051da5'; $.resourceType got 'GlobalResolver'
- route53globalresolver-global-resolver-not-found-and-validation#task#4 DeleteGlobalResolver: $.resourceId got 'rslvr-sim2real-probe-missing-7d051da5'; $.resourceType got 'GlobalResolver'

The id strings above are this run's generated probe ids and are NOT part of the requirement: the requirement is that neither key appears at all, whatever the id.

Model evidence: smithy_query(query="shape", shape="ResourceNotFoundException") on services/service-com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi/smithy-model/com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi.json -> members {message @required, resourceId, resourceType @required}, errorKind client, httpError 404. The recordings show the live service omitting both locator members regardless.

Source evidence: services/service-com-amazonaws-route53globalresolver-ec2dnsglobalresolvercustomerapi/src/state.rs:829-835 (`not_found` sets resource_id: Some(id.to_string()), resource_type: kind.to_string()) and :850-858 (`listed_global_resolver_not_found` does the same). The doc comment at :824-828 states the intent explicitly — "so a client branching on them does not have to read the sentence" — which is the assumption the recordings contradict.

## Steps to Reproduce
1. git clone the repo and build the emulator from this checkout.
2. Replay the simparity-wire-aws-v1 wire corpus against it (replay_wire_corpus).
3. Inspect fixture route53globalresolver-dns-view-not-found, step task#1: POST /dns-views/{globalResolverId} with a globalResolverId that no CreateGlobalResolver in the fixture created.
4. Observe the 404 ResourceNotFoundException body. The emulator's JSON contains three keys — message, resourceId, resourceType. The recorded AWS body contains only message.
5. Repeat for the other eight steps listed in Evidence: GetDNSView / ListDNSViews on a missing id or missing parent, CreateFirewallDomainList / GetFirewallDomainList / DeleteFirewallDomainList, GetFirewallRule, GetGlobalResolver / DeleteGlobalResolver. Every one emits the same two extra keys.
6. Equivalent single-call reproduction: GET /global-resolver/rslvr-does-not-exist against a fresh emulator returns 404 with resourceId/resourceType populated; AWS returns 404 with message alone.
