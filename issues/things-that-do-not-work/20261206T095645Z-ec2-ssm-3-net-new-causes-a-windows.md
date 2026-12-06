Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ssm.dwin-windows-password-data-decrypts-with-its-key-pair ec2__ssm.w22n-inventory-aggregate-counts-2022-nodes-and-drops-a-terminated-node ec2__ssm.w22n-stopped-2022-node-leaves-the-count-while-inventory-marks-it-stopped
Issue-Key: ec2__ssm.dwin-windows-password-data-decrypts-with-its-key-pair|_poll#23|Timeout|time.sleep(interval_s)
Issue-Key: ec2__ssm.w22n-inventory-aggregate-counts-2022-nodes-and-drops-a-terminated-node|_poll#19|Timeout|time.sleep(interval_s)
Issue-Key: ec2__ssm.w22n-stopped-2022-node-leaves-the-count-while-inventory-marks-it-stopped|_poll#12|TimeoutError|raise TimeoutError(f"{what or 'condition'}: the run budget ended first; not graded")
Issue-Commit: e9bdb54e29edc7be24872edbe14353da7d005b9c

# ec2__ssm: 3 net-new causes — a Windows instance never publishes encrypted password data, and SSM's inventory/managed-node views of Windows nodes never settle on terminate or stop

> _Note: this issue was identified against the code base at commit `e9bdb54e29edc7be24872edbe14353da7d005b9c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPasswordData

## Description
Three net-new root causes, all of them state transitions that the emulator never performs: each check polls a condition AWS reaches in seconds and the emulator never reaches it at all, so the check burns its entire budget with the condition still false. All three are grounded in failing checks of this suite and none is marked ALREADY FILED or OWNED.

Cause 1 of 3: GetPasswordData never publishes password data for a Windows instance.
AWS: Smithy (ec2) GetPasswordData input{InstanceId (required), DryRun} / output{InstanceId, Timestamp (DateTime), PasswordData (sensitive)}; no modeled errors. Documented behavior (API_GetPasswordData): for a Windows instance launched with a key pair, PasswordData becomes a non-empty, base64-encoded blob that is exactly one RSA block under the launch key pair's modulus and decrypts with that key pair's private key to the generated Administrator password; for a non-Windows instance it stays the empty string. Recorded behavior: the blob appears shortly after boot, InstanceId echoes the requested instance, and the blob keeps being served afterwards.
Emulator: GetPasswordData answers 200 but PasswordData stays empty for a Windows instance (image whose DescribeImages Platform is `windows`) for the whole polling window, so the check never gets past the first wait and is cut off at the harness budget.
Why: a client cannot obtain the Administrator password of a Windows instance at all — the standard `get-password-data --priv-launch-key` path returns nothing forever, and the negative control (a Linux instance must report empty) becomes unfalsifiable because every instance reports empty.
Fix: the GetPasswordData handler and the Windows-instance state it reads — the launch path must mint and store the password blob encrypted to the launch key pair (and leave it empty for non-Windows platforms), and the handler must serve it with InstanceId and Timestamp.
Failing check ids: ec2__ssm.dwin-windows-password-data-decrypts-with-its-key-pair

Cause 2 of 3: SSM GetInventory's AWS:InstanceInformation projection for Windows managed nodes never reaches the expected PlatformName aggregate, and a terminated node is never dropped from it.
AWS: recorded behavior only (the SSM model types GetInventory's Entities/Aggregators but pins no values). The recording shows, for a two-node Windows fleet, the aggregator `AWS:InstanceInformation.PlatformName` returning one row per platform with Count 1 — `Microsoft Windows Server 2022 Datacenter` and `Microsoft Windows Server 2019 Datacenter` — each node's record carrying InstanceStatus `Active`, a `BeginWith` filter on PlatformName selecting only the matching node, and, after TerminateInstances, the terminated node leaving the aggregate (measured ~21 s) while its inventory record survives with InstanceStatus `Terminated` (measured ~31 s).
Emulator: the aggregate never equals the expected PlatformName->Count map within the window, so the check never reaches the terminate leg; the condition is still false when the budget ends.
Why: every SSM inventory consumer that counts or filters managed nodes by platform (fleet reporting, patch targeting, compliance dashboards) reads wrong or empty counts, and a terminated node is never reflected as Terminated, so stale nodes keep being counted as live.
Fix: the SSM inventory projection/state for AWS:InstanceInformation — PlatformName must be derived from the node's image platform, aggregation (`Expression`) and `BeginWith`/`Equal` filters must be evaluated over it, and EC2 instance-state changes must propagate into InstanceStatus.
Failing check ids: ec2__ssm.w22n-inventory-aggregate-counts-2022-nodes-and-drops-a-terminated-node

Cause 3 of 3: a stopped Windows managed node never leaves DescribeInstanceInformation and its inventory record never flips to Stopped.
AWS: recorded behavior only. The recording shows that after StopInstances takes a registered Windows 2022 node to `stopped`, DescribeInstanceInformation drops it (2 registered nodes -> 1, the running control remaining) within ~21 s while GetInventory's AWS:InstanceInformation record for it reports InstanceStatus `Stopped`; StartInstances re-registers it Online and the record returns to `Active`.
Emulator: both nodes register (the check gets past registration), but after the instance reaches `stopped` neither view changes — DescribeInstanceInformation keeps listing the stopped node and the inventory record does not report `Stopped`; the poll runs until the run budget ends with the condition false.
Why: a client cannot tell a stopped node from a live one. Run Command and Automation targeting that filters on DescribeInstanceInformation keeps selecting a node that cannot execute, and any "how many of my nodes are up" count is permanently wrong.
Fix: the coupling between EC2 instance state and the SSM managed-node registry — the stop/start transition must deregister/re-register the node in DescribeInstanceInformation and must set the AWS:InstanceInformation InstanceStatus (Stopped/Active) in inventory.
Failing check ids: ec2__ssm.w22n-stopped-2022-node-leaves-the-count-while-inventory-marks-it-stopped

Note on neighbouring open issues: 20261206T075757Z-ec2-ssm-2-causes-aws-runpowershellscript-on-a.md covers AWS-RunPowerShellScript execution on a Windows guest, 20261115T003554Z-ec2-ssm-ssm-managed-nodes-execute-nothing-invocations-end-failed.md covers Run Command invocations ending Failed, and 20261103T200742Z-ec2-ssm-cloudformation-deployed-ec2-ssm-estates-are-unusable-instance.md covers CFN-deployed estates. None of them carries these three replay keys (GetPasswordData, the inventory PlatformName aggregate, or the stop/terminate propagation into SSM's node views); the suite left all three checks unowned.

## Evidence
Three failing checks from this suite's report, under the `### ec2__ssm` heading, neither ALREADY FILED nor OWNED:

1. [mismatch] ec2__ssm.dwin-windows-password-data-decrypts-with-its-key-pair
   Error: Check timed out after 60.0s
   The check's first wait is: _poll(lambda: ec2.get_password_data(InstanceId=windows_id), lambda r: bool(r["PasswordData"]), timeout_s=1200, interval_s=15.0, what="Windows instance <id> publishing its encrypted Administrator password").
   Expected (AWS): PasswordData non-empty; len(base64decode(PasswordData)) == (modulus.bit_length()+7)//8 for the launch key pair; RSA-decrypts to a printable, whitespace-free password of >= 12 chars; does NOT decrypt under a second key pair; a Linux instance from the same key pair in the same subnet reports PasswordData == "".
   Actual (emulator): PasswordData stays "" for the Windows instance, so no later leg is ever reached.

2. [mismatch] ec2__ssm.w22n-inventory-aggregate-counts-2022-nodes-and-drops-a-terminated-node
   Error: Check timed out after 60.0s
   Expected (AWS): GetInventory(Filters=[AWS:InstanceInformation.InstanceId Equal <fleet ids>], Aggregators=[{Expression: "AWS:InstanceInformation.PlatformName"}]) == {'Microsoft Windows Server 2022 Datacenter': 1, 'Microsoft Windows Server 2019 Datacenter': 1}; each record InstanceStatus == 'Active'; BeginWith 'Microsoft Windows Server 2022' selects only the 2022 node; after TerminateInstances the aggregate becomes {'Microsoft Windows Server 2022 Datacenter': 1} and the terminated node's record survives with InstanceStatus == 'Terminated'.
   Actual (emulator): the aggregate never equals the expected map inside the polling window (_DROP_DEADLINE_S = 300 declared), so the first assertion is never satisfied.

3. [error] ec2__ssm.w22n-stopped-2022-node-leaves-the-count-while-inventory-marks-it-stopped
   Error: File "check_ec2__ssm_w22n_stopped_2022_node_leaves_the_count_while_inventory_marks_it_stopped.py", line 48, in run / line 132, in _poll
          TimeoutError: SSM's views of stopped node i-<id>: the run budget ended first; not graded
   Expected (AWS): after StopInstances + instance_stopped, sorted(DescribeInstanceInformation over the fleet) == [the running control only] AND GetInventory's AWS:InstanceInformation record for the stopped node has InstanceStatus == 'Stopped'; StartInstances returns it to Online/'Active'.
   Actual (emulator): registration succeeded (the check passed _wait_registered), but the post-stop condition is still false when the budget ends — the stopped node does not leave DescribeInstanceInformation and its record does not report 'Stopped'.

The instance ids, key-pair names and AMI ids in these runs are per-run values filling the templates, not requirements; the requirements are the non-empty RSA-block PasswordData, the PlatformName->Count rows, and the InstanceStatus values Active/Stopped/Terminated.

## Steps to Reproduce
Cause 1 (GetPasswordData):
1. Boot the emulator from this checkout.
2. ssm:GetParameter /aws/service/ami-windows-latest/Windows_Server-2022-English-Full-Base and confirm ec2:DescribeImages reports Platform == 'windows' for it.
3. ec2:CreateKeyPair(KeyType=rsa, KeyFormat=pem) and keep the private key.
4. ec2:RunInstances that AMI as t3.large into a private subnet with that KeyName.
5. Poll ec2:GetPasswordData(InstanceId=...): PasswordData must become a non-empty base64 blob of exactly one RSA block under the key pair's modulus and must decrypt with the private key. It stays '' on the emulator.
6. Launch a Linux instance from the same key pair in the same subnet and confirm its PasswordData stays ''.

Cause 2 (inventory aggregate / terminate):
1. Launch a fleet of one Windows_Server-2022-English-Full-Base and one Windows_Server-2019-English-Full-Base node with an instance profile granting AmazonSSMManagedInstanceCore and an internet route.
2. Wait for both to register in ssm:DescribeInstanceInformation.
3. ssm:GetInventory with Filters=[AWS:InstanceInformation.InstanceId Equal <the two ids>] and Aggregators=[{Expression: 'AWS:InstanceInformation.PlatformName'}] — expect one row per platform with Count 1 and both records InstanceStatus 'Active'.
4. Repeat with an extra filter {Key: AWS:InstanceInformation.PlatformName, Values: ['Microsoft Windows Server 2022'], Type: BeginWith} — expect only the 2022 node.
5. ec2:TerminateInstances the 2019 node — expect it to leave the aggregate while its inventory record survives with InstanceStatus 'Terminated'.

Cause 3 (stop propagation):
1. Launch two Windows Server 2022 nodes (Full and Core) as above and wait for both to register.
2. ec2:StopInstances one of them and wait for state 'stopped'.
3. ssm:DescribeInstanceInformation over the fleet must drop the stopped node and keep the control; ssm:GetInventory's AWS:InstanceInformation record for the stopped node must report InstanceStatus 'Stopped'.
4. ec2:StartInstances it again: it must re-register and the record must return to 'Active'.

Re-replay these three checks to confirm the fix: ec2__ssm.dwin-windows-password-data-decrypts-with-its-key-pair, ec2__ssm.w22n-inventory-aggregate-counts-2022-nodes-and-drops-a-terminated-node, ec2__ssm.w22n-stopped-2022-node-leaves-the-count-while-inventory-marks-it-stopped.
