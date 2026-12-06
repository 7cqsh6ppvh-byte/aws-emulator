Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2__wafv2.associated-web-acl-blocks-the-request-before-the-alb-reaches-the-target
Issue-Key: elbv2__wafv2.associated-web-acl-blocks-the-request-before-the-alb-reaches-the-target|_http#23|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: 3042db7784c9ade8508bcd149da7bcdb2ac06a50

# elbv2__wafv2: REOPENS — the ALB's published DNSName is now a <name>-<id>.<region>.elb.localhost:<port> authority the emulator does not serve, so an associated WebACL still cannot be exercised on the data path

> _Note: this issue was identified against the code base at commit `3042db7784c9ade8508bcd149da7bcdb2ac06a50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
REOPENS 20261109T153103Z-elbv2-wafv2-the-alb-s-published-dnsname-is.md: its fix left the call refused. That issue reported DNSName being published in the real-AWS elb.amazonaws.com domain; the domain has changed to .elb.localhost with an embedded port, but the host is still not one of the emulator's own hosts, so the same probe is refused and this is not a new defect.

Cause 1 of 1: ELBv2 publishes LoadBalancer.DNSName as an address other than the one the emulator is reached on, so the single request that would prove the associated WebACL is enforced cannot be sent.
AWS: Smithy (elasticloadbalancingv2) CreateLoadBalancer -> LoadBalancers[].DNSName, "The public DNS name of the load balancer" — a bare DNS host name (no embedded port) that resolves to the load balancer nodes for an internet-facing scheme; DescribeLoadBalancers reports the same value. With a REGIONAL web ACL associated to the load balancer's ARN (wafv2 AssociateWebACL takes WebACLArn and ResourceArn), a request matched by a Block rule is answered 403 by WAF before the listener forwards to any target, and an unmatched request reaches the target normally (recorded behavior only for the data-plane statuses). The requirement is that the published address is reachable by a customer of the API; the concrete host, id digits, region label and port are per-run environment values.
Emulator: CreateLoadBalancer answers 200 with DNSName of the form "<name>-<id>.<region>.elb.localhost:<port>" — a host the emulator does not serve, carried as a host:port authority where AWS publishes a bare name. The probe is refused with "simparity.published.PublishedUrlRejected: endpoint_url was given http://<published-authority>/<path>/probe (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". Every control-plane call before it succeeds.
Why: a client cannot send the request that distinguishes an enforced web ACL from an inert one: AssociateWebACL reports success, but the blocked request is never answered 403 and the allowed request never reaches the target, because the address the API published answers nothing.
Fix: the ELBv2 load-balancer state/serializer path that mints and reports DNSName (CreateLoadBalancer / DescribeLoadBalancers must publish a bare host name the emulator is actually reached on, with the listener served on its own port), plus the listener request path that must evaluate the associated WebACL on that address before forwarding.
Traces: elbv2__wafv2.associated-web-acl-blocks-the-request-before-the-alb-reaches-the-target.

## Evidence
Replay of suite simparity-behavioral-aws-v1: elbv2__wafv2 1/2 (50%), 1 failed, not marked OWNED or ALREADY FILED.

[mismatch] elbv2__wafv2.associated-web-acl-blocks-the-request-before-the-alb-reaches-the-target
  File "context.py", line 708, in endpoint_route
    return self._published_target(url, "endpoint_url"), {}
  simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-behav-lb-2328b0c786b0-9263639537.us-west-2.elb.localhost:42315/mk72115173d1b0/probe (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:39687/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

Expected: GET http://<DNSName><path> is answered by the ALB; with the WebACL associated, the request matched by the Block rule is answered 403 by WAF without reaching the target, and the unmatched request still reaches the target.
Actual: DNSName is a "<name>-<id>.<region>.elb.localhost:<port>" authority whose host the emulator is not reached on, so the request is refused before connect. The load-balancer name, id digits, region label, path marker and ports are per-run values; the requirement is only that DNSName is a reachable bare DNS host name.

Smithy consulted: elasticloadbalancingv2 LoadBalancer.DNSName — "The public DNS name of the load balancer."

## Steps to Reproduce
1. Clone the repo and replay the behavioral suite; the check id in trace_ids reproduces.
2. Create an ALB with a listener forwarding to a target group and read LoadBalancers[0].DNSName — the emulator returns "<name>-<id>.<region>.elb.localhost:<port>".
3. wafv2 CreateWebACL with a Block rule matching a request attribute, then AssociateWebACL(ResourceArn=<alb arn>).
4. GET http://<DNSName><path>/probe with and without the blocked attribute. On AWS the blocked one is answered 403 by WAF and the other reaches the target; here the published host is not one of the emulator's own hosts and the request is refused before connect.
5. Re-replay the id in trace_ids to confirm the fix.
