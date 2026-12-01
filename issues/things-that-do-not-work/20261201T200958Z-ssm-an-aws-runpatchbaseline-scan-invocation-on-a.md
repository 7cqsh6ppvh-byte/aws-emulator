Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.patch-group-state-server-computed-from-baseline
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.patch-group-state-server-computed-from-baseline|_scan_patches#9|TimeoutError|raise TimeoutError("AWS-RunPatchBaseline scan: the run budget ended first; not graded")
Issue-Commit: f422e20124eed00372e0e03e13da3380aa5cfb0e

# ssm: an AWS-RunPatchBaseline Scan invocation on a managed node never reaches a terminal status, so patch compliance never reaches DescribePatchGroupState

> _Note: this issue was identified against the code base at commit `f422e20124eed00372e0e03e13da3380aa5cfb0e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendCommand

## Description
Cause 1 of 1: Run Command never settles an AWS-RunPatchBaseline Operation=Scan invocation, so a patch group's state is never computed.
AWS: SendCommand(DocumentName='AWS-RunPatchBaseline', Parameters={'Operation': ['Scan']}, InstanceIds=[<node>]) is dispatched to the SSM agent and GetCommandInvocation reaches a terminal Status — Success for a healthy Amazon Linux 2 node — within the per-invocation timeout; the node then reports patch compliance, and DescribePatchGroupState(PatchGroup=<group>) counts it (Smithy com-amazonaws-ssm-amazonssm: DescribePatchGroupState output member `Instances`, integer, default 0; a never-registered group reads 0).
Emulator: GetCommandInvocation for that invocation stays non-terminal (it is polled every 2 s and never leaves Pending/InProgress) until the check's 480 s budget is consumed; the check then aborts with `TimeoutError: AWS-RunPatchBaseline scan: the run budget ended first; not graded`, so DescribePatchGroupState is never reached. Recorded behavior only for the settling itself: no status or error code is returned at all, which is the divergence — AWS always settles the invocation.
Why: a client polling GetCommandInvocation after a patch scan hangs forever rather than getting Success/Failed, and every Patch Manager flow built on it (DescribePatchGroupState, DescribeInstancePatchStates, compliance reporting) stays empty, so patching appears to have no effect.
Note: the open issue 20261127T125407Z-ssm-8-causes-run-command-never-settles-for.md and 20261120T152132Z-ec2-ssm-a-patch-manager-scan-of-a.md describe neighbouring Run Command / Patch Manager defects, but neither carries this check's replay key, so this check is filed here; if a fixer closes those first, re-replay this check before closing this one.
Fix: the SSM Run Command dispatch/state machine for the AWS-RunPatchBaseline document — the invocation must transition to a terminal status and record the scan's patch results into the patch-compliance state that DescribePatchGroupState reads.
Traces: ssm.patch-group-state-server-computed-from-baseline.

## Evidence
ssm.patch-group-state-server-computed-from-baseline [error]
  Expected: SendCommand AWS-RunPatchBaseline Operation=Scan on a managed node; GetCommandInvocation reaches Status='Success'; then DescribePatchGroupState(PatchGroup=<tagged group>) reports Instances=1 while an unregistered group reports Instances=0.
  Actual: the invocation never leaves a non-terminal status; the check's bounded poll (2 s interval, 480 s cap) exhausts and it raises `TimeoutError: AWS-RunPatchBaseline scan: the run budget ended first; not graded` at check_ssm_patch_group_state_server_computed_from_baseline.py line 89, so DescribePatchGroupState is never asserted.

## Steps to Reproduce
1. CreatePatchBaseline(OperatingSystem='AMAZON_LINUX_2', ApprovalRules=[PRODUCT=* , ApproveAfterDays=7]) and RegisterPatchBaselineForPatchGroup(BaselineId, PatchGroup=<group>).
2. Launch an SSM-managed Amazon Linux 2 instance (instance profile with AmazonSSMManagedInstanceCore) tagged 'Patch Group'=<group> and wait for PingStatus=Online.
3. SendCommand(InstanceIds=[<id>], DocumentName='AWS-RunPatchBaseline', Parameters={'Operation': ['Scan']}).
4. Poll GetCommandInvocation(CommandId, InstanceId) — it never reports Success/Failed/Cancelled/TimedOut.
5. DescribePatchGroupState(PatchGroup=<group>) never reports Instances=1.
