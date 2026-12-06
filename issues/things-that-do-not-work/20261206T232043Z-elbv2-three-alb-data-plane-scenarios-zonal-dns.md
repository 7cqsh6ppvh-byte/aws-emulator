Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain elbv2.deploy-elbv2-1-rule-update-tg-replace-deletion-protection elbv2.elbv2attr-deep-elbv2-1-server-header-removed-and-hsts-injected
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain|_resolve#20|Timeout|return parsed
Issue-Key: elbv2.deploy-elbv2-1-rule-update-tg-replace-deletion-protection|_wait_stack#39|Timeout|time.sleep(interval_s)
Issue-Key: elbv2.elbv2attr-deep-elbv2-1-server-header-removed-and-hsts-injected|_poll_until#27|Timeout|time.sleep(interval_s)
Issue-Commit: 218b7cc94d822c7e3dcca44975848e243a26449c

# elbv2: three ALB data-plane scenarios (zonal DNS, CFN rule-update/TG-replace, listener Server/HSTS rewriting) reach no verdict — each is killed at its 60 s check budget with nothing observed

> _Note: this issue was identified against the code base at commit `218b7cc94d822c7e3dcca44975848e243a26449c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
One net-new root cause in the ELBv2 emulator, grounded in three failing behavioral checks of the `elbv2` suite. NOTE: open issue 20261206T204249Z-elbv2-3-net-new-causes-createloadbalancer-publishes-dnsname.md lists these three check names, but it describes a DIFFERENT, now-changed symptom (a `PublishedUrlRejected` refusal of an unserved `<name>-<id>.<region>.elb.localhost:<port>` DNSName) and does not carry the replay keys these three checks fail with today; the published address is now a served `127.0.0.1:<port>` authority (see the sibling issue filed for ec2__elbv2 in this sweep) and the failure has moved from an immediate refusal to no observable progress at all. Open issues 20261116T083232Z-elbv2-2-net-new-causes-the-alb-data.md, 20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md and 20261203T073353Z-elbv2-a-dualstack-alb-s-dns-name-resolves.md describe neighbouring symptoms and do not carry these keys either.

Cause 1 of 1: after CreateLoadBalancer/CreateListener succeed, the load balancer's data plane and its DNS surface never reach the state the control plane reports, so a client that polls for the promised behavior observes nothing until its budget ends.

AWS: Smithy `LoadBalancer.DNSName` is documented as "The public DNS name of the load balancer" — a resolvable name whose listener answers once the load balancer reports `State.Code = active`. Concretely, for the three scenarios: (a) an ALB publishes a per-zone name `<az>.<DNSName>` ONLY for the Availability Zones enabled on it, so a query for an enabled zone's name answers A records limited to that zone's node addresses while a query for a zone the load balancer has no node in is answered NXDOMAIN (DNS RCODE 3) with no answer records (recorded behavior only — the model does not describe DNS); (b) a listener rule added, re-prioritized or re-pointed at a replacement target group (here through CloudFormation) converges on the data plane, so a `GET` on the published name returns the new rule's fixed-response body, and `deletion_protection.enabled` gates DeleteLoadBalancer; (c) the listener attributes `routing.http.response.server.enabled=false` and `routing.http.response.strict_transport_security.header_value=<value>` (Smithy: ModifyListenerAttributes / DescribeListenerAttributes, ListenerAttribute Key/Value) take effect on the wire — the load-balancer-generated `Server` header is suppressed, a target's own `Server` header is passed through, and exactly one `Strict-Transport-Security` header with the configured value is added to every response.

Emulator: all three checks are cut off by the harness with `Error: Check timed out after 60.0s` and no assertion is ever reached. Nothing is observed on the published address or in the DNS answers within the budget: no zonal answer (neither the enabled zone's A records nor an NXDOMAIN for the unenabled one), no converged rule body after the stack update, and no response snapshot on the HTTPS listener for the three paths. Hypothesis: the ALB data-plane socket the emulator opens for the load balancer accepts but never answers for these configurations (fixed-response rules, HTTPS listener with a Lambda/target backend), and the zonal/`<az>.<DNSName>` resolution path never settles, so every poll loop runs to the end of the run.

Why: a client cannot use any behavior that is only observable behind a listener. Zonal pinning cannot distinguish an enabled zone from one with no node; a deploy pipeline that updates a listener rule or replaces a target group can never verify the new routing and can never confirm deletion protection; and a client relying on the load balancer's response-header rewriting (Server suppression, HSTS injection) sees no headers at all. Every one of these is an operation the control plane reported as successful, so the emulator promises behavior it never delivers.

Fix: the ELBv2 data-plane listener/serving component and the load-balancer DNS (including zonal `<az>.<DNSName>`) resolution it publishes, plus the listener-attribute response-rewriting path that applies `routing.http.response.server.enabled` and `routing.http.response.strict_transport_security.header_value` to served responses. The control-plane handlers already answer; what is missing is a listener that actually serves and a zonal name resolution that answers (and refuses an unenabled zone).

Traces: elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain, elbv2.deploy-elbv2-1-rule-update-tg-replace-deletion-protection, elbv2.elbv2attr-deep-elbv2-1-server-header-removed-and-hsts-injected.

## Evidence
Expected (cause 1): within the budget each check observes a concrete answer — (a) RCODE 0 with A records equal to the enabled zone's node addresses for `<enabled-az>.<DNSName>` and RCODE 3 (NXDOMAIN) with no answer records for `<other-az>.<DNSName>`; (b) HTTP 200 with the updated rule's fixed-response body at the published name after the stack update, and a DeleteLoadBalancer refusal while `deletion_protection.enabled=true`; (c) HTTP 200 on all three probed paths with no `Server` header from the load balancer, the target's own `Server` header passed through unchanged, and exactly one `Strict-Transport-Security: <configured value>` header.

Actual: all three checks end with `Error: Check timed out after 60.0s` — no DNS answer, no HTTP response and no header snapshot is ever produced, so no assertion in any of the three checks is reached. (Generated load-balancer names, the loopback port of the opened socket and the AZ labels differ per run and are not part of the requirement; the requirement is that an answer is produced at all, and that the unenabled zone's answer is RCODE 3.)

Supporting code: services/service-com-amazonaws-elasticloadbalancingv2-elasticloadbalancing-v10/src/ops/create_load_balancer.rs lines 646-699 publish `DNSName` as the `host:port` of a socket opened via `crate::state::open_load_balancer_endpoint`, so the address is reachable — the divergence is that the socket never serves these scenarios' responses.

## Steps to Reproduce
1. CreateLoadBalancer (Type=application, two subnets in distinct AZs), CreateTargetGroup, CreateListener; wait for State.Code=active.
2. Resolve `<enabled-az>.<DNSName>` and `<non-enabled-az>.<DNSName>`: observe neither an A-record answer for the enabled zone nor RCODE 3 for the other — nothing is answered before the check budget ends.
3. Deploy/update a CloudFormation stack that changes a listener rule's priority and replaces its target group with a fixed-response action, then GET the published DNSName: no HTTP response with the new body is ever served.
4. ModifyListenerAttributes on an HTTPS listener with routing.http.response.server.enabled=false and routing.http.response.strict_transport_security.header_value=<value>, then issue HTTPS requests to the listener: no response (and therefore no header set) is observed.
