Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: network-firewall.stateful-rule-drops-matching-traffic-allows-other
Issue-Shape-Id: com.amazonaws.networkfirewall#NetworkFirewall_20201112
Issue-Key: network-firewall.stateful-rule-drops-matching-traffic-allows-other|run#71|AssertionError|assert tags.get("sim2real:port8080") == "BLOCKED", f"expected DROP rule to block tcp/8080, got {tags.get('sim2real:port8080')}"
Issue-Commit: 42a88b9788de9e63a3a62aea37af86aeae54b0e3

# network-firewall: a stateful DROP rule is never enforced on the data plane — the workload guest's in-guest port probe through the firewall endpoint yields no result

> _Note: this issue was identified against the code base at commit `42a88b9788de9e63a3a62aea37af86aeae54b0e3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRuleGroup

## Description
One root cause, filed from one failing behavioral check.

Cause 1 of 1: a STATEFUL rule group whose single rule is Action=DROP for TCP to one host's port 8080 is accepted by the control plane, referenced by a firewall policy and attached to a firewall whose endpoint the workload subnet routes through, but the drop is never enforced (and never even observable) on the data plane: the workload instance publishes its readiness tag yet publishes an EMPTY value for the port-8080 probe result. Failing check: network-firewall.stateful-rule-drops-matching-traffic-allows-other.

AWS: Smithy (networkfirewall-2020-11-12) — StatefulRule.Action is required, enum StatefulAction = [PASS, DROP, ALERT, REJECT], and its documentation states DROP "Blocks the packets from going to the intended destination and sends an alert log message, if alert logging is configured"; StatefulRule.Header is required with Protocol (StatefulRuleProtocol), Source, SourcePort, Direction (StatefulRuleDirection; FORWARD = source->destination only), Destination and DestinationPort all required, and CIDR/port semantics are documented on Header.Destination/DestinationPort (an individual port such as 8080, a range, or ANY). Beyond the model this is recorded behavior only: the recording builds one VPC with a firewall subnet, a workload subnet and a target subnet in one AZ, creates a STATEFUL rule group with exactly one rule — Action=DROP, Header {Protocol: TCP, Source: ANY, SourcePort: ANY, Direction: FORWARD, Destination: <target-ip>/32, DestinationPort: 8080}, RuleOptions [sid:<n>] — a firewall policy with StatelessDefaultActions/StatelessFragmentDefaultActions = [aws:forward_to_sfe] and that rule group as a StatefulRuleGroupReference, and a firewall whose SyncStates[<az>].Attachment.EndpointId is then used as the VpcEndpointId of more-specific routes between the workload and target subnets. The workload guest then opens a TCP connection to <target-ip>:8081 (unfiltered, used as the readiness gate) and to <target-ip>:8080, printing ALLOWED on connect and BLOCKED on any exception, and publishes both outcomes plus a readiness marker with ec2:CreateTags. On AWS, DescribeInstances/DescribeTags for that instance therefore shows the readiness tag set, the port-8081 tag = "ALLOWED" and the port-8080 tag = "BLOCKED" — the fixed text of these values is exactly "ALLOWED"/"BLOCKED"; the tag keys and the target IP/ports are values taken from the request.

Emulator: the firewall does reach READY and exposes an endpoint id, the routes are accepted and the workload instance reaches running and does publish its readiness tag (the preceding assertion on the readiness tag passes, so the guest's `aws ec2 create-tags` call landed), but the port-8080 tag arrives EMPTY: the check reports `AssertionError: expected DROP rule to block tcp/8080, got ` with nothing after "got". So the value the guest substituted into the CreateTags call was the empty string — the in-guest probe printed neither ALLOWED nor BLOCKED — and the firewall's DROP decision is unobservable in both directions. Nothing in the replay shows the stateful rule group being evaluated against a packet at all.

Why: a client relying on AWS's behavior believes the only thing a stateful DROP rule exists for — that a matching 5-tuple (TCP to <target-ip>:8080) is dropped while a non-matching one (TCP to <target-ip>:8081) passes. Against the emulator the control plane accepts the rule group, the policy and the firewall and reports READY, so every API-level signal says filtering is in place, while the data plane neither drops the matching flow nor reports any verdict. Worse than a visible failure: the instance looks healthy and silently publishes "" as the verdict, so automation that reads the result to gate a deployment reads an empty string and either treats the traffic as not blocked or crashes.

This resembles the open issue 20261201T164352Z-ec2-network-firewall-a-network-firewall-stateful-domain.md (the same empty-probe-value shape for a stateful DOMAIN rule under the ec2__network-firewall service), but that issue carries only that check's replay key and a different service, so it does not cover this one: this is the 5-tuple/port leg of stateful inspection, in the network-firewall service.

Fix: the firewall endpoint's data path and stateful inspection engine — the firewall endpoint referenced as a route target must pass flows through the attached policy's StatefulRuleGroupReferences and apply each StatefulRule's Action to flows matching its Header (protocol, source/destination CIDR, ports, direction), dropping the matching flow and passing the rest; and the EC2 guest the emulator boots must execute the heredoc-piped interpreter in its user data so the probe writes its ALLOWED/BLOCKED result instead of an empty string.

Traces: network-firewall.stateful-rule-drops-matching-traffic-allows-other.

## Evidence
Failing check: network-firewall.stateful-rule-drops-matching-traffic-allows-other [mismatch]

Replay output:
  File "check_network_firewall_stateful_rule_drops_matching_traffic_allows_other.py", line 241, in run
    assert tags.get("sim2real:port8080") == "BLOCKED", f"expected DROP rule to block tcp/8080, got {tags.get('sim2real:port8080')}"
  AssertionError: expected DROP rule to block tcp/8080, got

The preceding assertion passed (the readiness tag == "1"), so the guest ran its user data far enough to call `aws ec2 create-tags --resources <instance-id> --tags Key=sim2real:port8080,Value=$R8080 Key=sim2real:port8081,Value=$R8081 Key=sim2real:ready,Value=1`, and that CreateTags landed with the readiness value intact. The trailing value in the failure message is empty, i.e. the stored port-8080 value is "" rather than "BLOCKED" or "ALLOWED".

Expected (AWS), with the stateful rule group DROP TCP ANY:ANY -> <target-ip>/32:8080 FORWARD attached to the policy of the firewall the workload subnet routes through:
  sim2real:ready    = "1"
  sim2real:port8080 = "BLOCKED"   (matching flow dropped by the stateful rule)
  sim2real:port8081 = "ALLOWED"   (non-matching flow to the same host reaches the listener)

Actual (emulator):
  sim2real:ready    = "1"
  sim2real:port8080 = ""          (no verdict at all; neither the drop nor the pass leg is observable)

No error code or non-2xx status is involved — every network-firewall control-plane call in the check (CreateRuleGroup, CreateFirewallPolicy, CreateFirewall, DescribeFirewall reporting Status=READY and SyncStates[<az>].Attachment.EndpointId) succeeded; the divergence is that the accepted rule has no effect on traffic.

## Steps to Reproduce
1. CreateVpc 10.99.0.0/16 with EnableDnsSupport and EnableDnsHostnames; CreateSubnet a firewall subnet 10.99.0.0/24, a workload subnet 10.99.1.0/24 and a target subnet 10.99.2.0/24 in one available AZ.
2. Security groups: target allows TCP 8080-8081 from the VPC CIDR; a workload SG; an endpoint SG allowing TCP/443 from the workload SG. CreateVpcEndpoint (Interface, com.amazonaws.<region>.ec2, PrivateDnsEnabled) in the workload subnet so the guest can call ec2:CreateTags.
3. network-firewall CreateRuleGroup Type=STATEFUL Capacity=100 with RuleGroup.RulesSource.StatefulRules = [{Action: "DROP", Header: {Protocol: "TCP", Source: "ANY", SourcePort: "ANY", Direction: "FORWARD", Destination: "10.99.2.10/32", DestinationPort: "8080"}, RuleOptions: [{Keyword: "sid:1"}]}].
4. CreateFirewallPolicy with StatelessDefaultActions=[aws:forward_to_sfe], StatelessFragmentDefaultActions=[aws:forward_to_sfe] and StatefulRuleGroupReferences=[{ResourceArn: <rule group arn>}]; CreateFirewall in the VPC with SubnetMappings=[{SubnetId: <firewall subnet>}]; poll DescribeFirewall until FirewallStatus.Status == READY and read FirewallStatus.SyncStates[<az>].Attachment.EndpointId.
5. Create a route table per subnet and CreateRoute the workload subnet to the target CIDR and the target subnet to the workload CIDR, both with VpcEndpointId = that firewall endpoint id.
6. RunInstances a target instance with PrivateIpAddress 10.99.2.10 whose user data starts TCP listeners on 8080 and 8081, and a workload instance in the workload subnet with an instance profile allowing ec2:CreateTags and user data that connects to 10.99.2.10:8081 (retrying as a readiness gate) and then once to 10.99.2.10:8080, printing ALLOWED on success and BLOCKED on exception, then publishes both results plus sim2real:ready=1 with `aws ec2 create-tags`.
7. Poll DescribeInstances for the workload instance until sim2real:ready=1 appears, then read sim2real:port8080 — it is "" instead of "BLOCKED" (and no evidence the DROP rule was evaluated).

Replay: run_behavioral_suite and re-run check network-firewall.stateful-rule-drops-matching-traffic-allows-other.
