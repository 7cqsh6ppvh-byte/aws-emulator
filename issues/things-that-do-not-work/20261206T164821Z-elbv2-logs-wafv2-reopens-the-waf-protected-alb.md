Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2__logs__wafv2.log-edge-producers-waf-log-records-rule-group-blocked-and-default-allowed-requests
Issue-Key: elbv2__logs__wafv2.log-edge-producers-waf-log-records-rule-group-blocked-and-default-allowed-requests|_raw_get#41|PublishedUrlRejected|with socket.create_connection(ctx.endpoint_host(host, 80), timeout=20) as sock:
Issue-Commit: 3042db7784c9ade8508bcd149da7bcdb2ac06a50

# elbv2__logs__wafv2: REOPENS — the WAF-protected ALB's endpoint host is now published as <name>-<id>.<region>.elb.localhost:<port>, still not an address the emulator is reached on

> _Note: this issue was identified against the code base at commit `3042db7784c9ade8508bcd149da7bcdb2ac06a50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
REOPENS 20261109T143515Z-elbv2-logs-wafv2-the-waf-protected-alb-s-endpoint-host-is.md: its fix left the call refused. That issue reported the ALB's endpoint host being published as <name>.<region>.elb.amazonaws.com:80; the published host is now in the .elb.localhost domain instead, which is still not one of the emulator's own hosts, so the egress is refused exactly as before and this is not a new defect.

Cause 1 of 1: the address ELBv2 publishes for an application load balancer is not an address the emulator serves, so no request can be driven through the WebACL associated with that load balancer and no WAF log record can be produced.
AWS: Smithy (elasticloadbalancingv2) CreateLoadBalancer -> LoadBalancers[].DNSName is documented as "The public DNS name of the load balancer" — a bare DNS host name (no embedded port) that a client resolves and connects to on the listener's port in order to reach the load balancer; DescribeLoadBalancers reports the same value. Once AssociateWebACL binds a REGIONAL web ACL to the load balancer's ARN, a plain GET of that host is answered by the listener's default action and a request matched by a Block rule is answered 403 by WAF before the listener is reached, and both are written to the configured log destination (recorded behavior only for the data-plane statuses and the log records). The requirement is that the published address is one a customer of this API can actually reach; the concrete host, generated id, region label and port are per-run environment values and are never part of the requirement.
Emulator: CreateLoadBalancer/DescribeLoadBalancers answer 200 but publish DNSName as a "<name>-<id>.<region>.elb.localhost:<port>" authority — a host the emulator does not serve (and an authority with an embedded port, where AWS's DNSName is a bare host name). The harness refuses the egress rather than leaving the network: "simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-lel-<id>-<digits>.us-west-2.elb.localhost:<port> (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address". Everything up to that point is accepted (VPC/subnets/security group, load balancer, listener, rule group, web ACL, AssociateWebACL, logging configuration).
Why: a client that creates an ALB, associates a web ACL and then sends traffic to the address the API published is sent somewhere the emulator does not answer, so it never observes the allowed response, never observes WAF's 403 for a blocked request, and never sees the WAF log records those requests should produce. AssociateWebACL reporting success is indistinguishable from an entirely inert web ACL.
Fix: the ELBv2 load-balancer state/serializer path that mints and reports DNSName (CreateLoadBalancer and DescribeLoadBalancers must publish a host the emulator is actually reached on — its endpoint host or a loopback address of a per-resource listener — as a bare DNS name, with the listener served on the listener's port), plus the listener request path that must evaluate the associated WebACL on that address before forwarding and emit the WAF log records.
Traces: elbv2__logs__wafv2.log-edge-producers-waf-log-records-rule-group-blocked-and-default-allowed-requests.

## Evidence
Replay of suite simparity-behavioral-aws-v1: elbv2__logs__wafv2 0/1 (0%), 1 failed, not marked OWNED or ALREADY FILED.

[mismatch] elbv2__logs__wafv2.log-edge-producers-waf-log-records-rule-group-blocked-and-default-allowed-requests
  File "context.py", line 772, in endpoint_host
    self._published_target(f"{published_host}:{port}", "endpoint_host")
  simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-lel-a1859e1b5dd1-9549787464.us-west-2.elb.localhost:46769 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address

Expected: LoadBalancers[0].DNSName is a bare host name the emulator serves, so a raw GET to (DNSName, 80) is answered — the rule-group-matched request with 403 from WAF and the default request with the listener's fixed response — and both appear in the WAF log destination.
Actual: DNSName is published as a "<name>-<id>.<region>.elb.localhost:<port>" authority whose host the emulator is not reached on, so the connection is refused before any byte leaves. Fixed text of the requirement: DNSName is a reachable bare DNS host name; the name "sim2real-lel-a1859e1b5dd1-9549787464", the region label, the id digits and the port 46769 are per-run values.

Smithy consulted: elasticloadbalancingv2 LoadBalancer.DNSName — "The public DNS name of the load balancer."

## Steps to Reproduce
1. Clone the repo and replay the behavioral suite; the check id in trace_ids reproduces.
2. Create a VPC with two public subnets and a security group allowing TCP 80, then CreateLoadBalancer (Type=application, Scheme=internet-facing) and read LoadBalancers[0].DNSName — the emulator returns "<name>-<id>.<region>.elb.localhost:<port>".
3. CreateListener on port 80 with a fixed-response default action; wait for State.Code == "active".
4. wafv2 CreateRuleGroup with a blocking rule, CreateWebACL referencing it, PutLoggingConfiguration to a log destination, and AssociateWebACL(ResourceArn=<alb arn>).
5. Open a TCP connection to (DNSName, 80) and send a GET matched by the rule group and one that is not. On AWS the first is answered 403 by WAF and the second by the listener, and both are logged; here the published host is not one the emulator is reached on, so the connection is refused before connect.
6. Re-replay the id in trace_ids to confirm the fix.
