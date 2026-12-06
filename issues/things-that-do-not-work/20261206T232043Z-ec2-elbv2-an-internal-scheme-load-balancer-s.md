Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__elbv2.ecsnt-internet-facing-alb-in-a-vpc-without-an-internet-gateway-rejected
Issue-Key: ec2__elbv2.ecsnt-internet-facing-alb-in-a-vpc-without-an-internet-gateway-rejected|run#14|AssertionError|assert lb["DNSName"].lower().startswith("internal-"), f"internal DNS name: {lb['DNSName']!r}"
Issue-Commit: 218b7cc94d822c7e3dcca44975848e243a26449c

# ec2__elbv2: an internal-scheme load balancer's DNSName carries no `internal-` prefix (it is published as a bare 127.0.0.1:<port> authority), so a client cannot tell an internal load balancer from an internet-facing one

> _Note: this issue was identified against the code base at commit `218b7cc94d822c7e3dcca44975848e243a26449c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
One net-new root cause, grounded in the failing behavioral check of the `ec2__elbv2` suite. NOTE: open issue 20261206T204249Z-ec2-elbv2-the-alb-publishes-dnsname-as-an.md reports that DNSName was published as an unserved `<name>-<id>.<region>.elb.localhost:<port>` authority; that is not what the emulator answers now (it answers a loopback authority it does serve) and that issue does not carry this check's replay key. The scheme-prefix rule below is a distinct, unreported cause.

Cause 1 of 1: `DNSName` does not encode the load balancer's `Scheme`.

AWS: Smithy `LoadBalancer.DNSName` — "The public DNS name of the load balancer". Elastic Load Balancing derives that name from the load balancer's name, id, region and SCHEME: an internet-facing Application Load Balancer gets `<name>-<id>.<region>.elb.amazonaws.com`, and an INTERNAL one gets the same name prefixed with the fixed literal `internal-`, i.e. `internal-<name>-<id>.<region>.elb.amazonaws.com`. The model states the reservation that makes this unambiguous: `CreateLoadBalancer.Name` "must not begin with \"internal-\"" (LoadBalancerName documentation), precisely because that prefix is reserved for the DNS name of an internal load balancer; `Scheme` (LoadBalancerSchemeEnum: internal | internet-facing) is documented as deciding whether the name resolves to the nodes' public or private addresses. The fixed text is the literal `internal-` prefix; the variable parts are the load balancer's own name, its generated id and the region.

Emulator: for a load balancer created with `Scheme=internal`, CreateLoadBalancer answers `DNSName` = `127.0.0.1:41167` — a bare host:port authority with no load-balancer name, no region, no DNS suffix and, critically, no `internal-` prefix, identical in shape to the value an internet-facing load balancer gets. The check fails at `assert lb["DNSName"].lower().startswith("internal-")` with `AssertionError: internal DNS name: '127.0.0.1:41167'`. (The handler is explicit about this: services/service-com-amazonaws-elasticloadbalancingv2-elasticloadbalancing-v10/src/ops/create_load_balancer.rs lines 646-667 publish `endpoint.published_address()` and fall back to the scheme-aware `crate::state::load_balancer_dns_name` only when no socket could be opened, so the scheme-dependent form is never the published value.) The rest of the scenario is right: the internet-facing create in a VPC with no internet gateway is correctly refused `InvalidSubnet` with the message `VPC <vpc-id> has no internet gateway`, and the internal create in the same subnets is accepted with Scheme=internal and the right VpcId.

Why: `internal-` on the DNS name is the documented, client-visible signal of reachability scope. A client that inspects DNSName to decide whether an endpoint is private (a CDN origin, a Route 53 alias target, a service-discovery record, an internal-only egress policy, a template that asserts the scheme round-trips) cannot distinguish an internal load balancer from an internet-facing one, and any code that strips or matches the prefix mis-classifies every load balancer. It also makes the reservation on `Name` meaningless.

Fix: the `DNSName` synthesis in the CreateLoadBalancer handler (and the shared `crate::state::load_balancer_dns_name` it bypasses) must keep the scheme in the published name: an internal load balancer's published name must begin with the literal `internal-`, and an internet-facing one's must not — whatever host the emulator chooses to serve it on. DescribeLoadBalancers must read back the same value.

Traces: ec2__elbv2.ecsnt-internet-facing-alb-in-a-vpc-without-an-internet-gateway-rejected.

## Evidence
Expected: for `Scheme=internal`, `DNSName` begins with the fixed literal `internal-` (AWS form `internal-<name>-<id>.<region>.elb.amazonaws.com`, the name/id/region taken from the request and the created load balancer), and for `Scheme=internet-facing` it does NOT begin with `internal-`.

Actual: `AssertionError: internal DNS name: '127.0.0.1:41167'` — the internal load balancer's DNSName is a bare loopback host:port authority with no `internal-` prefix. The particular address and port are per-run values and are not the requirement; the missing scheme prefix is.

## Steps to Reproduce
1. Create a VPC with two subnets in distinct AZs and no internet gateway, plus a security group.
2. CreateLoadBalancer(Name=<name>, Subnets=[both], Scheme=internet-facing, Type=application) — refused `InvalidSubnet` / `VPC <vpc-id> has no internet gateway` (correct today).
3. CreateLoadBalancer(Name=<name>-int, Subnets=[both], Scheme=internal, Type=application).
4. Read `LoadBalancers[0].DNSName` from the response (and from DescribeLoadBalancers): observe it does not begin with `internal-`.
