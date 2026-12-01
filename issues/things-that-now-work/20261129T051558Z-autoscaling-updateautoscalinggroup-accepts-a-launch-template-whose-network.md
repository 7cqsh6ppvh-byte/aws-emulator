Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override
Issue-Step: task#13
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: autoscaling|UpdateAutoScalingGroup|4xx->2xx|$.ErrorResponse
Issue-Key: autoscaling|UpdateAutoScalingGroup|4xx->2xx|status
Issue-Commit: 0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb

# autoscaling UpdateAutoScalingGroup accepts a launch template whose network interface omits DeviceIndex

> _Note: this issue was identified against the code base at commit `0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateAutoScalingGroup

## Description
1 cause. UpdateAutoScalingGroup does not validate the launch template it is pointed at, so a template that Auto Scaling must reject is accepted and the group is updated.

AWS: recorded behavior only — the autoscaling service is a Query-protocol service whose UpdateAutoScalingGroup does not model this refusal as a named error shape; it is returned through the standard Query ErrorResponse envelope. Auto Scaling resolves and validates the referenced launch template (and version) at UpdateAutoScalingGroup time. A launch template whose NetworkInterfaces specification sets interface-level options (here AssociatePublicIpAddress) without a DeviceIndex cannot be used by Auto Scaling, and the call is refused with HTTP 400 and body ErrorResponse/Error with Type 'Sender', Code 'InvalidQueryParameter' and Message 'Incompatible launch template: Each network interface requires a device index.' That message is entirely fixed text — it has no variable part taken from the request or from state — so it must be reproduced verbatim.
Emulator: HTTP 200 with no ErrorResponse body at all; the update is applied and the group ends up referencing a launch template Auto Scaling cannot launch from.
Why: the refusal is the only signal a client gets that its template is unusable. Accepting the update moves the failure from a deterministic, attributable 400 at configuration time to an unexplained inability to launch instances later — a scale-out that silently produces no capacity. Infrastructure tooling that asserts on the 400 (or on the group remaining unchanged) sees the opposite outcome, and a client relying on the error Code to distinguish a malformed-request class from a quota or dependency failure gets no code at all.
Fix: the request validation in front of the UpdateAutoScalingGroup handler in the autoscaling crate — resolve the referenced launch template version and reject an interface specification that carries interface options without a DeviceIndex, emitting the Sender/InvalidQueryParameter refusal through the Query error serializer. The same gate belongs on CreateAutoScalingGroup, which takes the same LaunchTemplate reference.
Traces: ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override#task#13.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout.

ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override#task#13, UpdateAutoScalingGroup:
  status: expected 400, got 200
  $.ErrorResponse: missing — expected {'Error': {'Type': 'Sender', 'Code': 'InvalidQueryParameter', 'Message': 'Incompatible launch template: Each network interface requires a device index.'}, 'RequestId': <shaped-not-asserted>}, got None

The RequestId is a per-run value and is not part of the requirement; the status (400), the Type/Code pair (Sender / InvalidQueryParameter) and the message text are.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Fixture ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override, step task#13: point UpdateAutoScalingGroup at a launch template version whose NetworkInterfaces entry sets AssociatePublicIpAddress but no DeviceIndex.
4. Observe HTTP 200 and an applied update; expect HTTP 400 with ErrorResponse/Error Type 'Sender', Code 'InvalidQueryParameter', Message 'Incompatible launch template: Each network interface requires a device index.'
5. Re-replay that step after fixing.
