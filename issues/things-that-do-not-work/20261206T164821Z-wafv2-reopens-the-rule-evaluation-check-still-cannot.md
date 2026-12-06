Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: wafv2.wafv2-rule-evaluation-allows-blocks
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2.wafv2-rule-evaluation-allows-blocks|allowed_status#31|PublishedUrlRejected|target_url, route_headers = ctx.endpoint_route(url)
Issue-Commit: 3042db7784c9ade8508bcd149da7bcdb2ac06a50

# wafv2: REOPENS — the rule-evaluation check still cannot reach WAF at the edge; the associated load balancer now publishes a <name>-<id>.<region>.elb.localhost:<port> DNSName the emulator does not serve

> _Note: this issue was identified against the code base at commit `3042db7784c9ade8508bcd149da7bcdb2ac06a50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
REOPENS 20261109T195723Z-wafv2-the-rule-evaluation-check-cannot-reach-waf.md: its fix left the call refused. That issue reported the load balancer publishing an elb.amazonaws.com DNSName; the published value is now a "<name>-<id>.<region>.elb.localhost:<port>" authority, whose host is still not one of the emulator's own hosts, so the same egress is refused and this is not a new defect.

Cause 1 of 1: the address published for the load balancer a WebACL is associated with is not an address the emulator answers on, so WAFv2 rule evaluation is unobservable at the edge.
AWS: Smithy (elasticloadbalancingv2) CreateLoadBalancer -> LoadBalancers[].DNSName, "The public DNS name of the load balancer" — a bare DNS host name (no embedded port) a client resolves and connects to. After wafv2 AssociateWebACL binds a REGIONAL web ACL (DefaultAction Allow, one Priority-0 Block rule on a request header) to the load balancer's ARN, a plain GET of http://<DNSName>/ is answered 200 by the listener's fixed-response action and the same GET carrying the matched header is answered 403 by WAF before the listener is reached (Smithy: AssociateWebACL takes WebACLArn and ResourceArn, both @length 20..2048 @pattern \S; the 200/403 statuses are recorded behavior only). The requirement is that the published address is one a customer of the API can reach; host, generated id, region label and port are per-run environment values.
Emulator: the DNSName handed back is "<name>-<id>.<region>.elb.localhost:<port>" — a host the emulator does not serve, carried as a host:port authority where AWS publishes a bare name — so the harness refuses the egress: "simparity.published.PublishedUrlRejected: endpoint_url was given http://<published-authority>/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". The web ACL, load balancer, listener, active state and AssociateWebACL are all accepted.
Why: a client that associates a web ACL and then sends traffic to the address WAF's protected resource published never observes the 200 for an allowed request nor the 403 for a blocked one, so it cannot verify that any of its rules take effect — an associated web ACL is indistinguishable from none at all.
Fix: the address-publishing path for the load-balancer resource (the DNSName the CreateLoadBalancer/DescribeLoadBalancers handler stores and serializes must be a bare host name the emulator serves, with the listener on its own port), plus the WAF data-plane evaluation on that address so the associated WebACL's decision is applied before the listener's default action.
Traces: wafv2.wafv2-rule-evaluation-allows-blocks.

## Evidence
Replay of suite simparity-behavioral-aws-v1: wafv2 188/194 (97%), 6 failed; five of those are marked OWNED/ALREADY FILED, this one is not.

[mismatch] wafv2.wafv2-rule-evaluation-allows-blocks
  File "context.py", line 708, in endpoint_route
    return self._published_target(url, "endpoint_url"), {}
  simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-wafalb-92bdf3cb-1150632279.us-west-2.elb.localhost:36481/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:38701/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

Expected: CreateLoadBalancer publishes a DNSName the emulator serves; GET http://<DNSName>/ returns 200 from the listener's fixed-response action, the same GET with the header matched by the WebACL's Block rule returns 403, and the allowed request still returns 200 afterwards.
Actual: the published DNSName is an unserved "<name>-<id>.<region>.elb.localhost:<port>" authority, so no request is ever sent and no allow/block verdict is observed. The load-balancer name, generated id, region label and both ports are per-run values and are not part of the requirement.

Smithy consulted: elasticloadbalancingv2 LoadBalancer.DNSName — "The public DNS name of the load balancer."

## Steps to Reproduce
1. Clone the repo and replay the behavioral suite; the check id in trace_ids reproduces.
2. CreateWebACL (Scope REGIONAL, DefaultAction Allow) with one Priority-0 Block rule matching a request header.
3. CreateLoadBalancer for an internet-facing application load balancer and note LoadBalancers[0].DNSName; CreateListener on port 80 with a fixed-response 200 default action; poll DescribeLoadBalancers until State.Code == "active".
4. AssociateWebACL with the web ACL's ARN and the load balancer's ARN (accepted).
5. GET http://<DNSName>/ — the published DNSName is "<name>-<id>.<region>.elb.localhost:<port>", a host the emulator does not serve, so the request cannot be delivered; AWS answers 200 here and 403 for the same GET carrying the blocked header.
6. Re-replay the id in trace_ids to confirm the fix.
