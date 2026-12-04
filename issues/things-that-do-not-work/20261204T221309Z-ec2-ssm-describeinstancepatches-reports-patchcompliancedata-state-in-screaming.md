Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ssm.ssm-patch-baseline-scan-reports-compliance-for-a-real-instance
Issue-Key: ec2__ssm.ssm-patch-baseline-scan-reports-compliance-for-a-real-instance|run#52|AssertionError|assert by_state.get(patch_state, 0) == summary_count, (
Issue-Commit: 8abd4854e2899b258bf0f7921f3cb93540f577ed

# ec2__ssm: DescribeInstancePatches reports PatchComplianceData.State in SCREAMING_SNAKE form (INSTALLED/MISSING) instead of AWS's CamelCase wire value, so the record set can never be reconciled with the DescribeInstancePatchStates counters

> _Note: this issue was identified against the code base at commit `8abd4854e2899b258bf0f7921f3cb93540f577ed`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeInstancePatches

## Description
One net-new root cause. The only other surviving failures in this sweep are the two Session Manager checks that abort in the runner for a missing `session-manager-plugin`, which are not emulator defects.

Context: the same check previously failed for a different cause under the now-fixed issue 20261120T152132Z-ec2-ssm-a-patch-manager-scan-of-a.md (the scan inventoried nothing installed). That cause is gone — the scan now reports a non-zero InstalledCount (5 installed / 55 missing in this run) — but the check still fails, now on the per-state reconciliation. That fixed issue carried a "Note for the fixer" asserting the uppercase State value is wire-correct and must not be changed; that note is what this issue contradicts, and it is why the assertion still trips. This is NOT a refusal, so it is not a reopening: the call succeeds, the value is wrong.

Cause 1 of 1: PatchComplianceData.State is serialized as the enum's symbolic SCREAMING_SNAKE name rather than AWS's CamelCase wire value.
AWS: DescribeInstancePatches returns one PatchComplianceData per patch, and the per-state tally of those records reproduces the named counters that DescribeInstancePatchStates reports for the same scan exactly — InstalledCount, InstalledOtherCount, InstalledPendingRebootCount, InstalledRejectedCount, MissingCount, FailedCount — with NotApplicableCount bounded below by the NotApplicable records. On the wire the State member is the CamelCase spelling of the state: Installed, InstalledOther, InstalledPendingReboot, InstalledRejected, Missing, NotApplicable, Failed (the same spellings AWS documents as the sample values of the DescribeInstancePatches `State` filter key). Smithy (ssm): PatchComplianceData.State is @required and targets PatchComplianceDataState, whose symbol list in the on-disk model is INSTALLED, INSTALLED_OTHER, INSTALLED_PENDING_REBOOT, INSTALLED_REJECTED, MISSING, NOT_APPLICABLE, FAILED, AVAILABLE_SECURITY_UPDATE — the model lists symbols only and does not pin the wire spelling, so for the serialized form this is recorded behavior only: the recording this check was taken from returns the CamelCase spelling, which is why the check keys its cross-check by Installed/InstalledOther/InstalledPendingReboot/InstalledRejected/Missing/Failed. Status 200 both sides; no error code is involved.
Emulator: the same records come back with State set to the symbolic name — the record tally for a settled AL2023 scan is {'MISSING': 55, 'INSTALLED': 5} while the summary for that identical scan is {'Installed': 5, 'InstalledOther': 0, 'InstalledPendingReboot': 0, 'InstalledRejected': 0, 'Missing': 55, 'Failed': 0}. The counts themselves agree (5 and 55); only the spelling of the State value diverges, so every by-name lookup resolves to zero.
Why: a client that groups DescribeInstancePatches records by State to explain a compliance summary — which is the normal way to drill from InstalledCount/MissingCount into the individual patches — finds zero records in every bucket and concludes the summary and the detail disagree. Patch-compliance dashboards, drift reports and any remediation that selects records whose State is Missing or Failed silently select nothing, and a client that round-trips the value back into the DescribeInstancePatches `State` filter sends a value AWS does not accept.
Fix: the serializer/record construction on the SSM Patch Manager compliance path — the DescribeInstancePatches handler and the scan-result store it reads must emit PatchComplianceData.State in AWS's CamelCase wire spelling (Installed, InstalledOther, InstalledPendingReboot, InstalledRejected, Missing, NotApplicable, Failed), and the `State` filter on DescribeInstancePatches must match on that same spelling. The fixed-state counters already derive from the same records and are correct; do not change the counts.
Traces: ec2__ssm.ssm-patch-baseline-scan-reports-compliance-for-a-real-instance.

## Evidence
Check ec2__ssm.ssm-patch-baseline-scan-reports-compliance-for-a-real-instance (t3.micro, AMAZON_LINUX_2023, AWS-RunPatchBaseline Operation=Scan):
  expected: the per-state tally of DescribeInstancePatches reproduces, by state name, the named counters DescribeInstancePatchStates reports for the settled scan.
  actual:   AssertionError: "the summary reports 5 patches in state 'Installed' but DescribeInstancePatches returned 0; full record tally {'MISSING': 55, 'INSTALLED': 5} against summary {'Installed': 5, 'InstalledOther': 0, 'InstalledPendingReboot': 0, 'InstalledRejected': 0, 'Missing': 55, 'Failed': 0}"

The divergence is the State value's spelling only: the record set and the summary are the same scan and the same magnitudes. Fixed text of the requirement: State carries the CamelCase state spelling; the numbers 5 and 55, and the instance id and baseline id, are this run's values and are not part of it. All other assertions of the check up to this point passed (invocation Success with ResponseCode 0, BaselineId/PatchGroup/Operation=Scan attribution, every record carrying Title and KBId, InstalledCount > 0).

## Steps to Reproduce
1. Launch a t3.micro Amazon Linux 2023 instance with an instance profile carrying arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore and wait for it to register as an SSM managed node.
2. CreatePatchBaseline for OperatingSystem AMAZON_LINUX_2023, RegisterPatchBaselineForPatchGroup for a fresh patch group, and tag the instance into that patch group.
3. SendCommand with document AWS-RunPatchBaseline, Operation=Scan; poll GetCommandInvocation until terminal (Success).
4. Call ssm.DescribeInstancePatchStates(InstanceIds=[<id>]) and note InstalledCount / MissingCount.
5. Page ssm.DescribeInstancePatches(InstanceId=<id>) and tally the records by their State value: the tally keys come back as 'INSTALLED'/'MISSING' instead of 'Installed'/'Missing', so no bucket matches the correspondingly named counter even though the totals are equal.
6. Also call ssm.DescribeInstancePatches(InstanceId=<id>, Filters=[{'Key':'State','Values':['Missing']}]) — AWS's documented spelling of that filter value selects nothing.
