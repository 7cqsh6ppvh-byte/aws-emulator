Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2.deep-elbv2-2-nlbwire-proxy-protocol-v2-signature-and-address-block elbv2.deep-elbv2-2-nlbwire-security-group-unlisted-listener-port-blocked
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elbv2.deep-elbv2-2-nlbwire-proxy-protocol-v2-signature-and-address-block|_poll_until#23|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Key: elbv2.deep-elbv2-2-nlbwire-security-group-unlisted-listener-port-blocked|_poll_until#16|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Commit: 0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb

# elbv2: an internet-facing NLB's DNSName does not resolve to its node interfaces' announced public addresses, so no client can reach a node by name

> _Note: this issue was identified against the code base at commit `0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
Cause 1 of 1: the address an internet-facing Network Load Balancer's `DNSName` resolves to is not the address the emulator announces for the load balancer's node network interface, so a client that resolves the published name never lands on a node.
Failing checks: elbv2.deep-elbv2-2-nlbwire-proxy-protocol-v2-signature-and-address-block, elbv2.deep-elbv2-2-nlbwire-security-group-unlisted-listener-port-blocked.

AWS: Smithy: `LoadBalancer$DNSName` — "The public DNS name of the load balancer"; `LoadBalancer$Scheme` — "The nodes of an Internet-facing load balancer have public IP addresses. The DNS name of an Internet-facing load balancer is publicly resolvable to the public IP addresses of the nodes." An internet-facing NLB owns one elastic network interface per enabled Availability Zone (EC2 `DescribeNetworkInterfaces`, description `ELB net/<name>/<id>`), and resolving `DNSName` for A records yields exactly the set of those interfaces' `Association.PublicIp` — one address per enabled zone, and nothing else. Those same addresses accept connections on every listener port. The address values themselves are per-environment; the requirement is the EQUALITY of the two sets: what `DNSName` resolves to and what the emulator announces as the nodes' public addresses.

Emulator: the two sets disagree. `DNSName` resolves to the host of the socket the load balancer's listener was opened on, while `Association.PublicIp` on the NLB's own interface is a different address, so the poll that waits for `DNSName` to resolve to exactly the node's announced address never converges and is cut by the harness: `TimeoutError: <published DNSName authority> resolving to exactly ['<node Association.PublicIp>']: the run budget ended first; not graded` out of `_wait_dns` (both checks fail at the identical line, `_wait_dns(ctx, nlb["DNSName"], {ctx.endpoint_host(node["public_ip"], 80)[0]})`). Because the poll never ends, neither check ever reaches the wire behaviour it exists to grade (the PROXY protocol v2 header and address block; per-listener-port security-group enforcement).

Why: `DNSName` is the only handle a client has on an NLB. A client that resolves the published name connects to an address that is not a node of that load balancer, so a correct NLB deployment is unreachable by name even though the control plane reports the load balancer `active` and its interfaces carry public addresses. Equally, a client that reads the node address out of `DescribeNetworkInterfaces` (the documented way to find a zonal entry point) is pointed at an address the published name never hands out, so the two planes of the emulator contradict each other.

Fix: the ELBv2 load balancer's published-name resolution and its node-interface address must be minted from ONE value — the name must resolve to exactly the per-zone node addresses the emulator announces (and serves every listener port on), rather than to the address/port of the socket the listener happens to be bound to. This belongs in the load balancer's state and the `DNSName`/node-interface serialization that feeds `CreateLoadBalancer`/`DescribeLoadBalancers` and the EC2 `ELB net/...` interface rows, not in the checks' DNS path.

Not covered by an existing issue: open issue `20261127T000000Z-elbv2-an-instance-targets-own-server-and-an-nlb-node-address.md` (cause 2) carries these two check ids under their EARLIER symptom — the node address was then a `54.0.0.0/8` address nothing served, and the checks died with `PublishedUrlRejected` before any resolution happened. That part has moved: the node address is now in a range the harness accepts, and the failure has shifted to the name resolving to a DIFFERENT address than the announced node. The replay keys of these two checks no longer match that issue, so this divergence is filed on its own; see also `20261122T170634Z-ec2-elbv2-createloadbalancer-describeloadbalancers-publish-dnsname-as-a.md` and `20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md` for the "host:port" authority half of the same publication path.

Traces: elbv2.deep-elbv2-2-nlbwire-proxy-protocol-v2-signature-and-address-block, elbv2.deep-elbv2-2-nlbwire-security-group-unlisted-listener-port-blocked.

## Evidence
Expected: after `CreateLoadBalancer` (Type=network, Scheme=internet-facing) reaches `active` with a listener on port 80 and a healthy target, resolving the published `LoadBalancer$DNSName` for A records returns exactly the set of the load balancer's node interfaces' `Association.PublicIp` (one per enabled Availability Zone), and those addresses accept TCP on each listener port.

Actual (both checks, identical failure site `_wait_dns` -> `_poll_until`):
  `TimeoutError: 127.0.0.1:33821 resolving to exactly ['127.0.0.2']: the run budget ended first; not graded`
  `TimeoutError: 127.0.0.1:42153 resolving to exactly ['127.0.0.2']: the run budget ended first; not graded`
The published name resolves to the load balancer's listener-socket host, never to the node address the emulator announced on the NLB's own interface. (Host, port and the specific addresses are per-run values; the constant is that the two sets never become equal, so the poll is only ever ended by the clock.)

## Steps to Reproduce
1. Create a VPC with a public subnet and an internet-facing Network Load Balancer in it (`CreateLoadBalancer` Type=network), with a security group and a `TargetType=instance` target group on port 8080; register a target and wait for `DescribeTargetHealth` healthy.
2. Create listeners on ports 80 and 81 and wait for `DescribeLoadBalancers` to report `State.Code == active`.
3. EC2 `DescribeNetworkInterfaces` with `Filters Name=description Values=["ELB net/<lb-name>/<lb-id>"]` and read `Association.PublicIp` of each node interface.
4. Resolve the `DNSName` returned by `DescribeLoadBalancers` for A records.
5. Expect the resolved address set to equal the set of node `Association.PublicIp` values from step 3; observe instead the host of the load balancer's listener socket, which is not any announced node address — the equality never holds, however long it is polled.
