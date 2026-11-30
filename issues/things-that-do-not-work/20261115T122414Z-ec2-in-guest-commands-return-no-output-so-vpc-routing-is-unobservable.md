Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides ec2.droute-longest-prefix-match-decides-between-overlapping-route-targets
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides|_json_line#5|AssertionError|assert lines, (
Issue-Key: ec2.droute-longest-prefix-match-decides-between-overlapping-route-targets|_json_line#5|AssertionError|assert lines, (
Issue-Commit: 015bd153266295538afd2721c5b6fd3d37297a70

# ec2: a command run inside a launched guest produces no output, so the VPC data plane (peering and longest-prefix routing) cannot be observed

> _Note: this is cause 1 of 3 of `20261115T122414Z-ec2-3-net-new-causes-in-guest-commands.md`, re-filed on its own with its own two replay keys and trace ids. The other two causes of that bundle (ModifyVpcPeeringConnectionOptions answering 501, and the `InvalidStateTransition` message for accepting a deleted peering connection) are fixed and that report now lives under `issues/things-that-now-work/`. All three were identified against commit `015bd153266295538afd2721c5b6fd3d37297a70`, so trace this back to the current code base._

## Operation
SendCommand / GetCommandInvocation (AWS-RunShellScript, in the guest of a launched EC2 instance)

## Description
A command run inside a launched guest produces no output, so the VPC router's forwarding behaviour cannot be observed.

Failing checks (2): ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides, ec2.droute-longest-prefix-match-decides-between-overlapping-route-targets.

AWS: a launched instance that is an Online SSM managed node runs an AWS-RunShellScript document and the invocation returns the script's stdout; these scenarios use that stdout (a one-line JSON record, plus curl(1) exit statuses — 28 for a dropped packet, 7 for a refused connection) to decide whether a packet crossed a peering connection or followed the longest-prefix route. (Recorded behavior only: the EC2 model says nothing about guest execution.)

Emulator: the invocation ends in status `Failed` with an EMPTY stdout, so the scenario fails on its first read of the guest: "the guest reported no stdout: 'Failed' …". The probe's program is `python3` in the guest and its second line enters `subprocess`, which raises — the replay's stderr is a traceback through `node_guest_python.py` into `subprocess`. Nothing about the peering/route data plane is exercised.

Why: every client contract that depends on packets actually following VPC routes — bidirectional peering requiring a route on both sides, and a /24 beating a /16 for the same destination — is unverifiable; a wrong route table produces the same observation as a correct one.

Fix: the guest execution/data-plane side of the launched instance (the component that runs a managed node's shell document and returns its stdout), plus the VPC routing that those scripts probe.

### What blocks this today (read before picking it up)
Two capabilities are missing, and neither is a wording:

1. A program running INSIDE the guest cannot run the guest's own programs. The guest interpreter is the one contained Python engine this workspace embeds, reached from `services/service-com-amazonaws-ssm-amazonssm/src/state/guest_python.rs` through `python::run_against_rooted`. That engine's child-process seam is bound, at `services/service-com-amazonaws-lambda-awsgirapiservice/src/state/execution/python.rs` (the `"child"` function registered on the host module), to `guest_child_process::answered`, whose program set lists `curl` under `PROGRAMS_WITHOUT_AN_ENGINE` (`services/service-com-amazonaws-lambda-awsgirapiservice/src/state/execution/guest_child_process.rs`) — so `subprocess.run(["curl", …])` in a guest program reports a program this emulator has no engine for instead of running the guest's own client. Serving these checks needs a child-program seam on that engine that the CALLER supplies, plus a way for the machine's own program catalog to serve it: `EnvironmentPrograms` (`services/common/src/posix_shell_session.rs`) carries no "perform another program" entry point today, and the catalog an instance's guest runs with is built under the EC2 store's guard in `ComAmazonawsEc2Amazonec2State::prepare_instance_guest_run` (`services/service-com-amazonaws-ec2-amazonec2/src/state/guest_commands.rs`), which is given up before the script runs.

2. The in-guest HTTP client reaches nothing but its own machine. `services/service-com-amazonaws-ec2-amazonec2/src/state/guest_http_client.rs` compares the address only against the loopback interface of the machine the program runs on (`is_own_machine`), and an address of any other host is answered by the transfer program's own "could not resolve" path (`state/guest_agents.rs`). Reaching another instance's private address has to resolve the SOURCE subnet's route table by longest prefix, require the matched target to be available (an `active` peering connection, with a route back on the OTHER side for the reply), and answer the client's dropped-versus-refused statuses from that verdict and from what the destination guest is listening on (`state/guest_services.rs` already serves a guest's own HTTP out of its files, which is the destination half).

Nothing short of that is a fix: a JSON line nothing computed, or a curl exit status for a packet nothing forwarded, would report an outcome no engine produced.

Related open issues: this is the same CLASS as the open "guests observe nothing in guest commands" family (`20261115T003554Z-ec2-guests-observe-nothing-in-guest-commands-exit.md`, `20261115T034057Z-ec2-2-of-the-6-causes-remain-open-guests-observe-nothing.md`, `20261121T113443Z-ec2-guest-data-plane-aws-runshellscript-stdout-is.md`), but none of those carries these two checks' replay keys, so none of them covers them.

## Evidence
Expected: the AWS-RunShellScript invocation inside the launched guest returns its stdout (a JSON line; curl exit 28 for a dropped packet, 7 for a refused connection). Actual: AssertionError "the guest reported no stdout: 'Failed' stderr='Traceback (most recent call last): … File \"node_guest_python.py\" … File \"<stdin>\", line 2, in <module> … File \"subprocess…'" from ec2.droute-longest-prefix-match-decides-between-overlapping-route-targets, and `Check timed out after 60.0s` from ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides, which never gets past the signal it polls for.

## Steps to Reproduce
Create two VPCs with a peering connection (and, for the route check, a /16 and a /24 covering the same destination with different targets), launch t3.micro guests with an instance profile carrying AmazonSSMManagedInstanceCore, then run AWS-RunShellScript in a guest and read StandardOutputContent — the invocation ends `Failed` with no stdout instead of returning the probe's JSON line.
