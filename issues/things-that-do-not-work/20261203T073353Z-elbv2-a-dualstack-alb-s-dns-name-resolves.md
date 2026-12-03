Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2.dualstack-alb-name-answers-aaaa-with-node-ipv6-and-a-with-node-ipv4
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elbv2.dualstack-alb-name-answers-aaaa-with-node-ipv6-and-a-with-node-ipv4|_resolve#16|AssertionError|assert body["ok"], f"the relay could not exchange the query for {name!r}: {body['error']!r}"
Issue-Commit: 1a5a5b245e69f863b151a5e797d6326766546dd3

# elbv2: a dualstack ALB's DNS name resolves to nothing observable — the Lambda-hosted relay has no filesystem, so no AAAA/A answer for the load-balancer name can be exchanged

> _Note: this issue was identified against the code base at commit `1a5a5b245e69f863b151a5e797d6326766546dd3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLoadBalancer

## Description
One net-new root cause, grounded in a failing elbv2 behavioral check that the replay report marks neither ALREADY FILED nor OWNED.

=== Cause 1 of 1: a dualstack load balancer's published name cannot be resolved at all, because the emulator's Lambda sandbox exposes no filesystem and therefore no resolver configuration ===
Failing check: elbv2.dualstack-alb-name-answers-aaaa-with-node-ipv6-and-a-with-node-ipv4

AWS: Smithy — LoadBalancer$DNSName is "The public DNS name of the load balancer"; CreateLoadBalancerInput$IpAddressType documents `dualstack` as "[Application Load Balancers] ... (IPv4 and IPv6 addresses)". On real AWS, an internet-facing Application Load Balancer created with IpAddressType=dualstack across one dual-stack subnet per zone publishes a single regional DNS name that answers BOTH record types from the VPC resolver a Lambda function inherits: a AAAA query returns exactly one IPv6 address per load-balancer node (each drawn from the IPv6 CIDR of the subnet that node occupies, and only AAAA records), and an A query returns exactly the public IPv4 address of each of those same nodes (only A records). Every answer's owner name is the DNSName itself — there is no CNAME indirection in the answer set. The check observes this the only way a client can: it deploys a Lambda function whose handler reads the `nameserver` line out of /etc/resolv.conf and relays one DNS message to it over TCP/53, then compares the answers against the node network interfaces EC2 reports for the load balancer (description "ELB <lb-id>").

Emulator: the relay never issues a DNS query. The invoked function returns {"ok": false, "error": "OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach"} — that message is the emulator's own text, raised inside the sandbox when the handler opens /etc/resolv.conf — and the check fails with `AssertionError: the relay could not exchange the query for '127.0.0.1:37955': 'OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach'`. Nothing about the name's A/AAAA answer set is therefore observable. Secondarily, the name being queried is a bare host:port authority rather than a DNS name (the DNSName-as-authority defect is already open as 20261122T170634Z-ec2-elbv2-createloadbalancer-describeloadbalancers-publish-dnsname-as-a.md, which does not carry this check); fixing that alone still leaves the relay unable to ask anything, because the sandbox has no resolver to ask.

Related-but-not-covering open issues (named here so they are not re-filed and so the fixer sees the overlap): 20261202T075420Z-elbv2-2-net-new-causes-the-lambda-hosted.md carries the same errno-38 relay cause for the regional-name and per-zone-name checks (elbv2.internet-facing-alb-name-resolves-to-exactly-its-node-interface-addresses, elbv2.alb-zonal-name-answers-its-node-zone-and-unenabled-zone-rejected-with-nxdomain) but its Issue-Key list does NOT include this dualstack check, so this check's replay key is carried nowhere. The dualstack leg adds a requirement those two do not state: the SAME name must answer AAAA with one per-node IPv6 address from the node's own subnet block and A with the node public IPv4 addresses, with no record type mixing and the DNSName as the sole owner name.

Why: resolving the load balancer by name is the only supported way for a client to reach it, and an IPv6-only or happy-eyeballs client reaches a dualstack ALB solely through its AAAA answer. In the emulator no in-function resolver exists, so an application that resolves DNSName (rather than being handed a socket) cannot run at all, and the entire dualstack contract — AAAA present, per-node IPv6 inside the node's subnet, A carrying node public IPv4, no mixed record types — is silently unverifiable while the control plane happily reports IpAddressType=dualstack.

Fix: two components. (1) The Lambda invoke sandbox's filesystem view: it must present a /etc/resolv.conf naming a nameserver that the function can reach, instead of failing every filesystem open with ENOSYS. (2) The ELBv2 name-publishing/name-serving path: the published DNSName must be a DNS name that resolver answers, returning A records for the nodes' public IPv4 addresses and AAAA records for the nodes' IPv6 addresses allocated out of each node's subnet IPv6 CIDR, each answer owned by the DNSName.

Traces: failing check elbv2.dualstack-alb-name-answers-aaaa-with-node-ipv6-and-a-with-node-ipv4, under the suite's `### elbv2` heading. The assertion is in the check's _resolve helper (`assert body["ok"], ...`), reached from its _converged poll.

## Evidence
Expected (the check's own assertions, against real AWS):
  - the relay Lambda reads a nameserver from /etc/resolv.conf and exchanges one DNS message over TCP/53;
  - A(<DNSName>) answers exactly sorted(public IPv4 of each ELB node interface), all records type A (1);
  - AAAA(<DNSName>) answers exactly sorted(IPv6 addresses of those same node interfaces), all records type AAAA (28), exactly one IPv6 per node;
  - every answer's owner name == "<DNSName>.";
  - each node IPv6 address lies inside one of the load balancer's subnets' Ipv6CidrBlock ranges.

Actual (elbv2.dualstack-alb-name-answers-aaaa-with-node-ipv6-and-a-with-node-ipv4):
  AssertionError: the relay could not exchange the query for '127.0.0.1:37955': 'OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach'
  (raised at check line 222 in _resolve, from ask() at line 399)

The errno-38 text is emitted by the emulator inside the invoked function, so no DNS query ever left the sandbox and no A/AAAA verdict was reached. The queried name is also a host:port authority rather than a DNS name — the host/port values themselves are per-run and are not part of the requirement; the requirement is that DNSName be a resolvable DNS name.

## Steps to Reproduce
1. DescribeAvailabilityZones and take two available availability-zone names.
2. CreateVpc 10.80.0.0/16 with AmazonProvidedIpv6CidrBlock=true; attach an internet gateway; add 0.0.0.0/0 and ::/0 routes; CreateSubnet one dual-stack subnet per zone (IPv4 /24 + a /64 out of the VPC's IPv6 block) and associate the route table.
3. CreateSecurityGroup in that VPC.
4. CreateLoadBalancer Type=application, Scheme=internet-facing, IpAddressType=dualstack, Subnets=<the two subnets>, SecurityGroups=[<group>]; wait for the load_balancer_available waiter and note DNSName.
5. CreateFunction a python3.12 Lambda (outside any VPC) whose handler reads the `nameserver` from /etc/resolv.conf and relays one DNS message for DNSName over TCP/53; wait for function_active_v2.
6. Invoke it with an A (qtype 1) query for DNSName, then an AAAA (qtype 28) query.
   Observed: the function returns {"ok": false, "error": "OSError: [Errno 38] a Lambda function in this emulator has no host filesystem to reach"} for both.
   Expected: a DNS reply whose A answers equal the public IPv4 addresses of the interfaces DescribeNetworkInterfaces reports with description "ELB <lb-id>", and whose AAAA answers equal those interfaces' IPv6 addresses (one per node, inside the node's subnet IPv6 CIDR), with "<DNSName>." as the owner of every answer.
7. Replay check elbv2.dualstack-alb-name-answers-aaaa-with-node-ipv6-and-a-with-node-ipv4.
