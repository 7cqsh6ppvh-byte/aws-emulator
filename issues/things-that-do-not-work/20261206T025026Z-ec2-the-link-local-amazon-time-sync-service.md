Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.timesync-chrony-in-the-guest-locks-onto-the-link-local-amazon-time-sync-source ec2.timesync-guest-clock-agrees-with-the-aws-api-date-header-inside-two-seconds
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.timesync-chrony-in-the-guest-locks-onto-the-link-local-amazon-time-sync-source|_poll_until#15|Timeout|time.sleep(interval_s)
Issue-Key: ec2.timesync-guest-clock-agrees-with-the-aws-api-date-header-inside-two-seconds|_poll_until#15|Timeout|time.sleep(interval_s)
Issue-Commit: c800ab7c5239861a02dbf264414a9c433c9f8b92

# ec2: the link-local Amazon Time Sync service (169.254.169.123) is not served to guests, so both in-guest chrony checks never terminate (60s check budget exhausted, nothing graded)

> _Note: this issue was identified against the code base at commit `c800ab7c5239861a02dbf264414a9c433c9f8b92`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunInstances

## Description
One net-new root cause, grounded in the two `timesync-data-plane` checks of the `ec2` group. Both are the only two failing checks in this suite run that are neither blocked by an unimplemented scaffold stub nor carried by an open issue's replay key.

Related open issue, which does NOT cover these: 20261115T003554Z-ec2-guests-observe-nothing-in-guest-commands-exit.md names both of these check ids, but it carries them under a different failure signature (`run#22`/`run#24` AssertionError on `assert sec.get("IID") == instance_id`, i.e. IMDS serving an empty instance id). The failure has moved: the checks no longer reach that assertion at all, they now never terminate. So that issue's replay key no longer matches and this divergence is unowned.

Cause 1 of 1: a guest launched from the current Amazon Linux 2023 AMI never synchronises its clock against the link-local Amazon Time Sync service, and the in-guest chrony probe therefore blocks until the check's whole budget is gone.

AWS: recorded behavior only — EC2's Smithy model (com.amazonaws.ec2#AmazonEC2) models RunInstances/SendCommand surfaces but says nothing about guest-side NTP, so the requirement is the recorded data-plane behavior. On AWS, every instance is served the Amazon Time Sync Service on the link-local address 169.254.169.123; chronyd on an AL2023 guest reaches it, `chronyc waitsync` returns within a second or two with rc=0, `chronyc -n tracking` reports `Reference ID : A9FEA97B` (the hex form of 169.254.169.123) and a `System time` offset well under a millisecond from NTP time, `chronyc -n sources` lists 169.254.169.123 as the current-best (`^*`) source one stratum above the guest, and the guest's own clock agrees with the `Date` header of an AWS API response to within the header's one-second truncation. Both of those are readings that only the guest can take, which is why each check reads them back over an SSM Run Command invocation.

Emulator: neither check produces a graded assertion. Both end `Error: Check timed out after 60.0s` — the run is killed before any expected-vs-actual comparison is made. The in-guest script is bounded by `chronyc waitsync 60 0.1 0.0 10` followed by a 60-iteration, 2-second-sleep loop that waits for the tracking Reference ID to start with `A9FEA97B`; that is roughly 180 seconds of in-guest blocking when, and only when, chrony never locks onto the link-local peer. Hypothesis: the emulator's guest now executes commands but nothing answers NTP on 169.254.169.123, so `waitsync` burns its full timeout and the refid loop spins to its last iteration, and the 60-second check budget expires inside the invocation. An alternative reading of the same evidence is that the SSM invocation never reaches a terminal status (`Success`/`Failed`/`TimedOut`/`Cancelled`) and the check's `_poll_until` on `GetCommandInvocation` spins instead; both readings are the emulator's, and both are closed by making the guest reach a synchronised clock and the invocation reach a terminal state inside the budget.

Why: a client gets no answer at all rather than a wrong one. Nothing about guest timekeeping is verifiable — not that an instance has a time source, not that its clock is correct, not that the source is the link-local Amazon service rather than some public pool. Workloads that depend on a correct clock (SigV4 request signing from inside the guest, TLS certificate validity windows, TOTP, Kerberos, log and metric ordering, lease and token expiry) cannot be exercised, and a guest whose clock is whatever the hypervisor seeded will silently fail to sign requests once it drifts past the five-minute SigV4 skew window. Worse, the budget exhaustion is contagious: a check that hangs instead of failing spends the whole run budget and starves the rest of the suite.

Fix: the EC2 instance data plane — the guest-facing link-local service component that must answer NTP on 169.254.169.123 (alongside IMDS on 169.254.169.254) and the guest image's chronyd configuration that points at it; plus the SSM Run Command invocation reporting in the guest-execution path, which must drive an invocation to a terminal status so a stuck guest surfaces as a graded failure rather than as an expired budget.

Traces: ec2.timesync-chrony-in-the-guest-locks-onto-the-link-local-amazon-time-sync-source; ec2.timesync-guest-clock-agrees-with-the-aws-api-date-header-inside-two-seconds.

## Evidence
Check: ec2.timesync-chrony-in-the-guest-locks-onto-the-link-local-amazon-time-sync-source [mismatch]
  Expected: the SSM invocation of the guest script returns Status 'Success', ResponseCode 0 and empty stderr, and its stdout carries the sections ===IID===, ===WAITSYNC=== (with waitsync_rc=0), ===REFIDWAIT=== (with locked_after=<n>), ===TRACKING=== (with `Reference ID : A9FEA97B...` and a `System time` magnitude <= 0.05 s), ===SOURCES=== (a `^*` row for 169.254.169.123 at stratum >= 1) and ===DONE===.
  Actual: Error: Check timed out after 60.0s — no section was ever compared; the check was killed inside the invocation.

Check: ec2.timesync-guest-clock-agrees-with-the-aws-api-date-header-inside-two-seconds [mismatch]
  Expected: the guest brackets its own fetch of an AWS API response with two clock reads (bracket width <= 30 s) and its epoch agrees with the response's HTTP `Date` header to within 2 s, with the same `Reference ID : A9FEA97B` evidence that the reading came from the link-local peer.
  Actual: Error: Check timed out after 60.0s — no clock delta was ever computed.

Fixed text vs variable parts: there is no AWS error code or message to compare here, because the emulator returns no refusal — it returns nothing within the budget. The fixed, required text is chrony's own: the tracking field name `Reference ID` and the refid value `A9FEA97B` (the four octets of 169.254.169.123 in hex) are fixed and are the requirement; the `System time` magnitude, `locked_after=<n>`, the stratum, the instance id echoed from IMDS and the measured clock delta are per-run values supplied by the request and the emulator's state, not part of the requirement.

## Steps to Reproduce
1. Resolve the current AL2023 AMI via SSM GetParameter on /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64.
2. Create a VPC/subnet with egress, an instance profile whose role has only arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore, and RunInstances one t3.micro in that subnet with the profile.
3. Wait for State 'running' and for SSM DescribeInstanceInformation to report PingStatus 'Online' and PlatformType 'Linux' for that instance.
4. SendCommand AWS-RunShellScript to the instance with:
     chronyc waitsync 60 0.1 0.0 10; echo "waitsync_rc=$?"
     chronyc -n tracking
     chronyc -n sources
   and poll GetCommandInvocation until a terminal Status.
   On AWS: waitsync_rc=0 returns within seconds, tracking shows `Reference ID : A9FEA97B (169.254.169.123)` and a sub-millisecond `System time` offset, and sources shows a `^*` row for 169.254.169.123.
   On the emulator: the invocation does not produce that output within the check budget and the run is killed at 60 s.
5. Second check: in the same guest, read the clock, fetch any AWS API response, read the clock again, and compare the guest epoch with the response's HTTP `Date` header. On AWS the delta is 0-1 s; on the emulator the invocation never yields a reading inside the budget.
