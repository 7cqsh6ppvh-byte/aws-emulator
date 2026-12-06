Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2.internet-facing-alb-name-resolves-to-exactly-its-node-interface-addresses elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain elbv2.elbv2attr-deep-elbv2-1-server-header-removed-and-hsts-injected
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elbv2.internet-facing-alb-name-resolves-to-exactly-its-node-interface-addresses|_resolve#15|AssertionError|assert body["ok"], f"the relay could not exchange the query for {name!r}: {body['error']!r}"
Issue-Key: elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain|_resolve#20|AssertionError|assert body["ok"], f"the relay could not exchange the query for {name!r}: {body['error']!r}"
Issue-Key: elbv2.elbv2attr-deep-elbv2-1-server-header-removed-and-hsts-injected|_poll_until#27|Timeout|time.sleep(interval_s)
Issue-Commit: 576b7533b0d18a75f0743451295611907703a047

# elbv2: 2 net-new causes — the Lambda-hosted DNS relay cannot read /etc/resolv.conf so no load-balancer name resolution is observable, and the HTTPS listener's response-header attributes never reach the data plane

> _Note: this issue was identified against the code base at commit `576b7533b0d18a75f0743451295611907703a047`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeLoadBalancers

## Description
Two net-new root causes, both grounded in failing elbv2 behavioral checks. Neither is marked ALREADY FILED or OWNED in the replay report.

=== Cause 1 of 2: a Lambda-hosted DNS relay has no filesystem, so NOTHING about a load balancer's published name can be resolved ===
Failing checks: elbv2.internet-facing-alb-name-resolves-to-exactly-its-node-interface-addresses, elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain

AWS: Smithy — LoadBalancer$DNSName, "The public DNS name of the load balancer" (CreateLoadBalancer / DescribeLoadBalancers). On real AWS the regional name of an internet-facing Application Load Balancer resolves, via the VPC resolver a Lambda function inherits, to exactly the set of addresses its load-balancer nodes' network interfaces announce, and the per-zone name <zone>.<regional-name> resolves to that one zone's node address only, while a name naming a zone the load balancer has not enabled is answered NXDOMAIN. Both checks observe this the only way a client can: they deploy a Lambda function whose handler reads the nameserver out of /etc/resolv.conf and relays one DNS message to it over TCP/53. On real AWS a Lambda sandbox has a filesystem and /etc/resolv.conf names the resolver for the function's network.

Emulator: the relay never gets as far as a DNS query. Both checks fail in the relay's own error channel with `OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach` — the emulator's Lambda invoke sandbox exposes no filesystem at all, so /etc/resolv.conf cannot be opened and the function returns {"ok": false, "error": ...}. The checks then assert: `AssertionError: the relay could not exchange the query for '127.0.0.1:35741': 'OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach'` and `... for 'us-west-2a.127.0.0.1:38103': ...`. (The names being queried are also the symptom of an already-open defect — DNSName is published as a bare host:port authority rather than a DNS name, filed as 20261122T170634Z-ec2-elbv2-createloadbalancer-describeloadbalancers-publish-dnsname-as-a.md. That issue does not carry either of these two checks, and fixing it alone still leaves the relay unable to ask anything. The same sandbox cause was seen from a different service in 20261127T105847Z-amplify-2-net-new-causes-a-lambda-hosted.md and in the lambda sandbox-filesystem issue 20261119T000000Z-lambda-7-of-the-parent-reports-10-causes-remain...; neither carries an elbv2 check.)

Why: a client resolving a load balancer by name is the only supported way to reach it. With no resolvable name and no in-function resolver, every zonal/regional DNS contract of ELBv2 — the node-address answer set, the per-zone name, and the NXDOMAIN refusal for a zone that is not enabled — is unobservable, and application code that resolves the DNSName (rather than being handed a socket) cannot run against the emulator at all.

Fix: the Lambda invoke sandbox (its filesystem view and the resolver it must publish at /etc/resolv.conf) must present a nameserver that serves the load-balancer zone, and the ELBv2 name-publishing/name-serving path must answer A/AAAA for the regional and per-zone names with the node interfaces' addresses and NXDOMAIN for an unenabled zone.

=== Cause 2 of 2: listener response-header attributes are stored but never applied to a served response ===
Failing check: elbv2.elbv2attr-deep-elbv2-1-server-header-removed-and-hsts-injected

AWS: Smithy — ListenerAttribute$Key documents, for Application Load Balancers, `routing.http.response.server.enabled` ("Enables you to allow or remove the HTTP response server header") and `routing.http.response.strict_transport_security.header_value` ("Informs browsers that the site should only be accessed using HTTPS..."), set through ModifyListenerAttributes and read back through DescribeListenerAttributes. Recorded behavior: a new HTTPS listener defaults to server.enabled="true" and an empty HSTS value; with server.enabled=false the load balancer stops adding its own `Server: awselb/2.0` while a target's own Server header passes through unchanged, and the configured HSTS value is added to every response exactly once, beside any HSTS header the target sets itself; restoring both attributes restores the defaults.

Emulator: the check never reaches any of those verdicts — it is cut off with `Check timed out after 60.0s`. The control plane stores and echoes the keys (services/service-com-amazonaws-elasticloadbalancingv2-elasticloadbalancing-v10/src/ops/modify_listener_attributes.rs writes them into the listener's attribute map and answers the whole collection), so the divergence is on the serving side: no response served through the HTTPS listener is rewritten according to these attributes, and the scenario never converges inside its budget.

Why: a client that relies on the load balancer stripping its Server header, or on the ALB injecting a fixed Strict-Transport-Security value for every response, gets neither — security headers a deployment believes the load balancer guarantees are simply absent, and the attribute appears effective because DescribeListenerAttributes reports it.

Fix: the ALB data-plane response path for a listener (the response-header rewriting step), which must consult the listener's stored attributes; the control-plane handler already stores them.

Traces: the three failing check ids listed in trace_ids, under the suite's `### elbv2` heading. Cause 2's control-plane storage is at services/service-com-amazonaws-elasticloadbalancingv2-elasticloadbalancing-v10/src/ops/modify_listener_attributes.rs lines 181-232.

## Evidence
Cause 1 — expected: the relay Lambda reads a nameserver from /etc/resolv.conf, exchanges one DNS message, and the check compares the answer set to the load balancer's node interface addresses (regional name) / to the single node of the named zone, with NXDOMAIN for a zone that is not enabled.
Actual (elbv2.internet-facing-alb-name-resolves-to-exactly-its-node-interface-addresses):
  AssertionError: the relay could not exchange the query for '127.0.0.1:35741': 'OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach'
Actual (elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain):
  AssertionError: the relay could not exchange the query for 'us-west-2a.127.0.0.1:38103': 'OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach'
The errno-38 message is the emulator's own text, raised inside the invoked function, so no DNS query left the sandbox. The queried names are also host:port authorities rather than DNS names.

Cause 2 — expected (per the check's own assertions): DescribeListenerAttributes on a fresh HTTPS listener reports routing.http.response.server.enabled='true' and routing.http.response.strict_transport_security.header_value=''; after setting server.enabled=false and an HSTS value, every served response carries no load-balancer-added Server header (a target's own Server header still passes through) and carries the configured HSTS value exactly once; restoring the two attributes restores the defaults.
Actual: Check timed out after 60.0s — no leg of the scenario is ever served, so none of the three legs (defaults / configured / restored) reaches a verdict.

## Steps to Reproduce
Cause 1:
1. CreateLoadBalancer an internet-facing Application Load Balancer across two subnets; wait for State.Code == 'active' and note DNSName.
2. CreateFunction a Lambda function whose handler opens /etc/resolv.conf, takes the `nameserver` address, and relays one DNS query for DNSName over TCP/53.
3. Invoke it. The function returns {"ok": false, "error": "OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach"} instead of a DNS reply.
4. Repeat for '<az-name>.<DNSName>' and for a zone the load balancer has not enabled (which must be NXDOMAIN). Replay checks elbv2.internet-facing-alb-name-resolves-to-exactly-its-node-interface-addresses and elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain.

Cause 2:
1. Create an ALB with an HTTPS listener (ACM cert) in front of a target that serves /bare (no Server header), /own (its own Server and HSTS headers) and a plain path.
2. DescribeListenerAttributes — expect routing.http.response.server.enabled='true' and routing.http.response.strict_transport_security.header_value=''.
3. ModifyListenerAttributes with routing.http.response.server.enabled='false' and routing.http.response.strict_transport_security.header_value='<hsts value>'.
4. Request each path over TLS: no ALB-added Server header anywhere, the target's own Server header untouched on /own, and the configured HSTS value present exactly once on every response.
5. Restore both attributes and re-probe: the defaults return. Replay check elbv2.elbv2attr-deep-elbv2-1-server-header-removed-and-hsts-injected.
