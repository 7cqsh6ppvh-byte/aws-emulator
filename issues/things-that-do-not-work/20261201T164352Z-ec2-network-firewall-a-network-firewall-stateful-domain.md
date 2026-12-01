Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__network-firewall.nfwr-stateful-domain-rule-blocks-host-header-allows-other
Issue-Key: ec2__network-firewall.nfwr-stateful-domain-rule-blocks-host-header-allows-other|run#71|AssertionError|assert tags_seen.get("sim2real:blocked_host") == "BLOCKED", (
Issue-Commit: 1712ffcdfcc152e3d068b5c7770be0f07bbb0cde

# ec2__network-firewall: a Network Firewall stateful domain rule is never exercised — the workload guest's in-guest Host-header probe yields no result

> _Note: this issue was identified against the code base at commit `1712ffcdfcc152e3d068b5c7770be0f07bbb0cde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateTags

## Description
One root cause, filed from one failing behavioral check.

Cause 1 of 1: the workload instance routed through a Network Firewall endpoint reports its readiness tag but reports NO result for the Host-header probe its user data runs, so the stateful domain rule's drop/pass decision is never observable. Failing check: ec2__network-firewall.nfwr-stateful-domain-rule-blocks-host-header-allows-other.

AWS: recorded behavior only (the divergence is in the guest's execution of its own user data and in the tag values that reach EC2, not in a modelled shape). The scenario puts a firewall subnet, a workload subnet and a target subnet in one VPC, routes the workload subnet's traffic to the firewall endpoint, and attaches a Network Firewall policy with a stateful rule group matching the HTTP Host header. The workload's user data opens a raw TCP connection to the target on port 80, sends "GET / HTTP/1.1\r\nHost: <host>\r\nConnection: close\r\n\r\n", and prints "ALLOWED" when the response contains "200 OK" and "BLOCKED" otherwise or on any exception; it then publishes the two outcomes with ec2:CreateTags as sim2real:allowed_host and sim2real:blocked_host alongside sim2real:ready=1. On AWS DescribeTags/DescribeInstances for that instance therefore shows sim2real:ready=1, sim2real:allowed_host="ALLOWED" for the unrelated domain and sim2real:blocked_host="BLOCKED" for the domain the stateful rule names — the firewall filtering on domain content, not merely on the 5-tuple.

Emulator: the instance reaches running and the readiness tag does arrive (sim2real:ready == "1"), but the tag sim2real:blocked_host comes back empty — the check reports 'expected the domain rule to drop a request naming blocked.sim2real.internal, got ' with nothing after it. So the CreateTags call the guest makes lands, and the shell variable it was given was empty: the in-guest probe produced no output at all for either outcome rather than printing ALLOWED or BLOCKED. The firewall's domain decision is therefore unobservable in both directions — there is no evidence either leg of the rule was ever evaluated. Hypothesis: the guest image the emulator boots does not provide the interpreter the probe body is piped into (the user data drives the socket check through `python3 - <<PYEOF`), so the command substitution yields an empty string while the surrounding shell and the AWS CLI call still run; this matches the guest-tooling gaps other checks in this suite hit.

Why: a client cannot verify the only thing a stateful domain rule is for — that identical 5-tuples are treated differently according to the HTTP Host header. The instance looks healthy (it reports ready) while the values that carry the firewall's verdict are blank, which is worse than a failure: a user-data-driven probe silently publishes an empty result, so any automation that reads the tag to decide whether egress filtering is in place reads "" and either treats it as not-blocked or crashes. More broadly, any scenario that depends on the guest running a piped interpreter in its user data gets no output.

Fix: the EC2 guest the emulator boots for a launched instance and its user-data execution — a guest must execute the user data's heredoc-piped interpreter (python3) so the probe writes its ALLOWED/BLOCKED result, and the Network Firewall endpoint in the workload subnet's route must then actually evaluate the stateful rule group's Host-header match so the blocked domain is dropped and the unrelated domain passes.

Traces: ec2__network-firewall.nfwr-stateful-domain-rule-blocks-host-header-allows-other.

## Evidence
Failing check: ec2__network-firewall.nfwr-stateful-domain-rule-blocks-host-header-allows-other [mismatch]

Replay output:
  File "check_ec2__network_firewall_nfwr_stateful_domain_rule_blocks_host_header_allows_other.py", line 246, in run
    assert tags_seen.get("sim2real:blocked_host") == "BLOCKED", (...)
  AssertionError: expected the domain rule to drop a request naming 'blocked.sim2real.internal', got

The preceding assertion passed — tags_seen.get("sim2real:ready") == "1" — so the instance ran its user data far enough to call `aws ec2 create-tags --resources <instance> --tags Key=sim2real:allowed_host,Value=$RALLOWED Key=sim2real:blocked_host,Value=$RBLOCKED Key=sim2real:ready,Value=1`, and that CreateTags landed. The failure message's trailing value is empty, i.e. the stored sim2real:blocked_host value is "" rather than "BLOCKED" or "ALLOWED".

Expected (AWS): after the workload instance is running behind the firewall endpoint route, DescribeTags for it shows
  sim2real:ready        = "1"
  sim2real:blocked_host = "BLOCKED"   (TCP/80 request carrying Host: blocked.sim2real.internal dropped by the stateful rule)
  sim2real:allowed_host = "ALLOWED"   (identical request carrying Host: allowed.sim2real.internal answered 200 OK)

Actual (emulator): sim2real:ready = "1", sim2real:blocked_host = "" — the in-guest probe emitted nothing, so neither the drop nor the pass leg of the domain rule is observable.

## Steps to Reproduce
1. CreateVpc 10.96.0.0/16 with DNS support and hostnames enabled; CreateSubnet a firewall subnet 10.96.0.0/24, a workload subnet 10.96.1.0/24 and a target subnet 10.96.2.0/24 in one AZ.
2. Create security groups: the target allows TCP/80 from 10.96.0.0/16; create a Network Firewall rule group with a stateful rule matching the HTTP Host header for blocked.sim2real.internal, a firewall policy referencing it, and a firewall with its endpoint in the firewall subnet; route the workload subnet's traffic to that endpoint.
3. RunInstances a target instance at 10.96.2.10 serving HTTP/80, and a workload instance in the workload subnet with an instance profile allowing ec2:CreateTags and user data that, for each of blocked.sim2real.internal and allowed.sim2real.internal, opens a TCP connection to 10.96.2.10:80 through `python3 - "$host" "$ip" <<PYEOF`, sends a GET with that Host header, prints ALLOWED when the reply contains "200 OK" and BLOCKED otherwise, then publishes the two results plus sim2real:ready=1 with `aws ec2 create-tags`.
4. Poll DescribeTags/DescribeInstances for the workload instance until sim2real:ready=1 appears, then read sim2real:blocked_host and sim2real:allowed_host — blocked_host is empty instead of "BLOCKED" (and allowed_host does not carry "ALLOWED").

Replay: run_behavioral_suite and re-run check ec2__network-firewall.nfwr-stateful-domain-rule-blocks-host-header-allows-other.
