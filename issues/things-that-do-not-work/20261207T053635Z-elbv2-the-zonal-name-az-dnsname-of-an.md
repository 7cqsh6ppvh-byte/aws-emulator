Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain|_await_answer#20|Timeout|got = ask(name)
Issue-Commit: cf49605ab458de749af9a6c5eb0ab3f61cffef70

# elbv2: the zonal name <az>.<DNSName> of an ALB answers nothing — neither the enabled zone's node address nor NXDOMAIN for an unenabled zone — before the check budget ends

> _Note: this issue was identified against the code base at commit `cf49605ab458de749af9a6c5eb0ab3f61cffef70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
One net-new root cause in the ELBv2 emulator, grounded in the one surviving failing check of the `elbv2` suite that no open issue carries the replay key for.

NOTE: open issue 20261206T232043Z-elbv2-three-alb-data-plane-scenarios-zonal-dns lists this check name in its Issue-Trace-Ids and keys it on a timeout inside the check's `_resolve#20` frame (`Timeout|return parsed`); the check no longer fails with that key — it is now killed at the harness's per-check budget with no frame at all, so that issue does not cover today's failure. Open issues 20261206T204249Z-elbv2-3-net-new-causes-createloadbalancer-publishes-dnsname.md and 20261203T073353Z-elbv2-a-dualstack-alb-s-dns-name-resolves.md describe neighbouring DNS symptoms (a refused/unserved published authority, dualstack A/AAAA answers) and do not carry this key either.

Cause 1 of 1: an ALB's per-Availability-Zone DNS name never produces an answer of any kind, so neither the positive case (the enabled zone's name) nor the refusal case (a zone the load balancer has no node in) is observable.

AWS: Smithy `LoadBalancer.DNSName` is documented as "The public DNS name of the load balancer", and `LoadBalancer.AvailabilityZones` (member `AvailabilityZone.ZoneName` / `AvailabilityZone.SubnetId`, "You can specify one subnet per Availability Zone") fixes the set of zones the load balancer has nodes in. AWS additionally publishes a zonal name `<zone-name>.<DNSName>` for each of those zones (recorded behavior only — the Smithy model does not describe DNS). Per the recording: a query for `<enabled-az>.<DNSName>` is answered DNS RCODE 0 with A records whose values are exactly the node interface addresses in that zone and whose owner name is that zonal name; a query for `<az>.<DNSName>` naming a zone the load balancer does not use is answered RCODE 3 (NXDOMAIN) with zero answer records and an authority section carrying an SOA whose owner is the regional zone `<DNSName minus the first label>.`. The fixed part of that contract is the RCODE values, the empty answer set on NXDOMAIN and the SOA owner being the regional zone suffix; the zone labels, the node addresses and the generated load-balancer name are values taken from the request and the emulator's own state.

Emulator: the check is cut off with `Error: Check timed out after 60.0s` and no assertion is ever reached. After CreateLoadBalancer (Type=application, Scheme=internet-facing, two subnets in distinct AZs) succeeds and the `load_balancer_available` waiter is satisfied, the resolution of `<az>.<DNSName>` through the relay never settles: no RCODE 0 answer for an enabled zone and no RCODE 3 for the unenabled one is ever produced, so every poll runs to the end of the budget. Hypothesis: the emulator publishes a `DNSName` but resolves only that exact name (if any), with no per-zone label handling and no negative answer for a label it does not know, so a zonal query neither answers nor refuses.

Why: a client that relies on zonal pinning cannot do it at all, and worse, cannot distinguish "this zone has a node" from "this zone is not enabled" — the two cases AWS separates with RCODE 0 vs RCODE 3. Any caller that resolves a zonal name hangs instead of receiving either an address or an NXDOMAIN, so cross-zone/zonal routing behavior is unverifiable even though the control plane reported the load balancer active.

Fix: the load-balancer DNS resolution the ELBv2 emulator publishes alongside `DNSName` — it must resolve `<zone-name>.<DNSName>` for every zone in `LoadBalancer.AvailabilityZones` to that zone's node addresses, and answer NXDOMAIN (with an SOA for the regional zone and no answer records) for a `<zone>.<DNSName>` label that is not an enabled zone — together with the data-plane/DNS component that backs the published name.

Traces: elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain.

## Evidence
Expected (cause 1): for each zone holding a node, a query for `<zone>.<DNSName>` is answered RCODE 0 with A records equal to that zone's node interface addresses, every answer owned by that zonal name; for the zone the load balancer does not use, the same form of query is answered RCODE 3 (NXDOMAIN) with an empty answer section and an authority SOA whose owner is the regional zone `<DNSName>` minus its first label.

Actual: `Error: Check timed out after 60.0s`. No DNS reply is produced for either the enabled-zone name or the unenabled-zone name, so neither the A-record assertion nor the RCODE-3 assertion is reached. (The generated load-balancer name, the AZ labels, the node addresses and the loopback port of the opened socket are per-run values and are not part of the requirement; the requirement is that an answer is produced at all, that it is limited to the queried zone's nodes, and that an unenabled zone is answered RCODE 3 with no answers and an SOA for the regional zone.)

## Steps to Reproduce
1. CreateSecurityGroup, then CreateLoadBalancer (Name=<generated>, Type=application, Scheme=internet-facing, Subnets=[subnet in AZ-a, subnet in AZ-b], SecurityGroups=[that group]).
2. Wait for the `load_balancer_available` waiter to report the load balancer active, and read `LoadBalancers[0].DNSName`.
3. Determine the node interface addresses per zone (DescribeNetworkInterfaces for the load balancer) — they must lie in the two enabled zones.
4. Resolve `<AZ-a>.<DNSName>` over DNS: observe that no reply ever arrives (expected: RCODE 0 with exactly the AZ-a node address as an A record owned by that name).
5. Resolve `<AZ-c>.<DNSName>`, naming a third zone not enabled on the load balancer: observe that no reply ever arrives (expected: RCODE 3 / NXDOMAIN, zero answers, authority SOA owned by the regional zone).
6. The check is killed at its 60 s budget before step 4 or 5 produces anything.
