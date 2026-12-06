Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ssm.dwin-windows-guest-runs-powershell-and-reads-imds ec2__ssm.dwin-windows-guest-ebs-drive-letter-reads-blocked-after-detach ec2__ssm.w22n-instance-properties-join-ec2-name-type-and-profile-onto-the-2022-node
Issue-Key: ec2__ssm.dwin-windows-guest-runs-powershell-and-reads-imds|_powershell#25|AssertionError|assert inv["Status"] == "Success", (
Issue-Key: ec2__ssm.dwin-windows-guest-ebs-drive-letter-reads-blocked-after-detach|_powershell#29|AssertionError|assert inv["Status"] == "Success", (
Issue-Key: ec2__ssm.w22n-instance-properties-join-ec2-name-type-and-profile-onto-the-2022-node|run#17|AssertionError|assert p.get("InstanceState") == d["State"]["Name"] == "running", (
Issue-Commit: 62d7461fd2beffab3da5d8c09892672005f30cb9

# ec2+ssm: 2 causes — AWS-RunPowerShellScript on a Windows managed node is executed by a POSIX shell ('sh: syntax error'), and DescribeInstanceProperties.InstanceState reports the agent status instead of the EC2 instance state

> _Note: this issue was identified against the code base at commit `62d7461fd2beffab3da5d8c09892672005f30cb9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendCommand

## Description
Two net-new root causes in the SSM managed-node surface for Windows instances. Both were replayed against a stood-up emulator (the ec2__ssm suite answers 53/82 checks), so these are fidelity defects, not bootstrap gaps.

Cause 1 of 2: a Run Command invocation of AWS-RunPowerShellScript on a Windows managed node is run through a POSIX shell, so every PowerShell script fails.
AWS: AWS-RunPowerShellScript is the Windows-platform Run Command document; the strings in its `commands` parameter are executed by Windows PowerShell on the node. A script that runs cleanly yields a CommandInvocation with Status=Success, ResponseCode=0, StandardErrorContent="" and StandardOutputContent holding the script's own output (Smithy: SendCommand -> Command; GetCommandInvocation/CommandInvocation members Status (enum: Pending|InProgress|Delayed|Success|Cancelled|TimedOut|Failed|Cancelling), ResponseCode, StandardOutputContent, StandardErrorContent, DocumentName). The companion rule in the same recordings: AWS-RunShellScript (a Linux-only document) sent to a Windows node is refused with error code UnsupportedPlatformType and the message "Cannot perform operation for instance id with unsupported platform type." — that message is fixed text, with no variable part — and leaves no invocation on the node.
Emulator: SendCommand is accepted, but the invocation settles Status='Failed' with StandardOutputContent='' and StandardErrorContent='sh: syntax error\n'. The PowerShell source lines (e.g. Get-CimInstance / Test-Path / string-concatenation expressions, and the drive-letter and Get-FileHash commands of the EBS check) are handed to a POSIX `sh`, which cannot parse them. No PowerShell interpreter is selected from the document's platform.
Why: every client that drives a Windows fleet with Run Command — bootstrap scripts, EC2Launch inspection, in-guest IMDSv2 reads, disk/volume preparation — sees a Failed invocation with a shell parse error instead of its output. Nothing a Windows node is asked to do can succeed, and the StandardErrorContent a caller logs is a POSIX shell diagnostic that cannot occur on Windows.
Fix: the Run Command execution path of the SSM service — the per-invocation guest command runner and the document-to-interpreter dispatch — must choose the interpreter from the document's platform (PowerShell for AWS-RunPowerShellScript on a node whose PlatformType is Windows) rather than always invoking a POSIX shell, and must keep the matching platform-compatibility refusal for Linux-only documents sent to a Windows node.
Traces: ec2__ssm.dwin-windows-guest-runs-powershell-and-reads-imds, ec2__ssm.dwin-windows-guest-ebs-drive-letter-reads-blocked-after-detach.

Cause 2 of 2: DescribeInstanceProperties returns the agent registration status in InstanceState instead of the node's EC2 instance state.
AWS: InstanceProperty.InstanceState is documented as "The current state of the node" (Smithy: com.amazonaws.ssm#InstanceProperty$InstanceState, target InstanceState, a free-form string with @length 0..120 — not an enum), and AWS populates it with the EC2 instance state name, so it equals DescribeInstances' Instances[].State.Name for the same node ('running' for a running node, 'stopped' for a stopped one). The SSM agent's own connection state is a separate member, PingStatus (enum Online|ConnectionLost|Inactive), and the node's registration/activity state is carried elsewhere (DescribeInstanceInformation / inventory InstanceStatus), never in InstanceState.
Emulator: for a running Windows Server 2022 node, DescribeInstanceProperties reports InstanceState='Active' while EC2 DescribeInstances reports State.Name='running' for the same instance id. 'Active' is not an EC2 instance state name at all; the emulator is surfacing the managed-node/agent status under InstanceState.
Why: a client joining SSM's managed-node view onto EC2 (selecting running nodes, filtering out stopped ones, reconciling the two inventories) matches on InstanceState and finds a value that never appears in EC2's lifecycle vocabulary, so every such join drops or misclassifies the node.
Fix: the DescribeInstanceProperties handler/projection in the SSM service — populate InstanceState from the EC2 instance's lifecycle state name held in EC2 state, and leave agent/registration status to PingStatus.
Traces: ec2__ssm.w22n-instance-properties-join-ec2-name-type-and-profile-onto-the-2022-node (assertion: p.get("InstanceState") == d["State"]["Name"] == "running" failed with ('windows-2022-full', 'Active')).

## Evidence
Cause 1 — expected: the AWS-RunPowerShellScript invocation completes Status='Success', ResponseCode=0, StandardErrorContent='', StandardOutputContent carrying the PowerShell output (the check then parses KEY=VALUE lines from it). Actual (both dwin checks): AssertionError "the PowerShell invocation was 'Failed': 'Failed' stdout='' stderr='sh: syntax error\n'" raised from the checks' _powershell helper after SendCommand(DocumentName='AWS-RunPowerShellScript', Parameters={'commands': [...]}) settled.

Cause 2 — expected: DescribeInstanceProperties(InstancePropertyFilterList=[{'key':'InstanceIds',...}]) returns InstanceProperties[].InstanceState equal to the EC2 state name, i.e. 'running', with PingStatus='Online' carrying the agent status. Actual: InstanceState='Active' while ec2.describe_instances reports State.Name='running'; AssertionError tuple ('windows-2022-full', 'Active') at check line 70.

## Steps to Reproduce
Cause 1: resolve /aws/service/ami-windows-latest/Windows_Server-2022-English-Full-Base via ssm:GetParameter, RunInstances that AMI (t3.large) in a subnet with an internet route and an instance profile carrying AmazonSSMManagedInstanceCore, wait for the node to appear in DescribeInstanceInformation, then ssm:SendCommand(InstanceIds=[id], DocumentName='AWS-RunPowerShellScript', Parameters={'commands': ["'CAPTION=' + (Get-CimInstance Win32_OperatingSystem).Caption"]}) and GetCommandInvocation until terminal. Observe Status='Failed' with StandardErrorContent='sh: syntax error\n' instead of Success with the PowerShell output. Repeat with drive-letter/Get-FileHash commands for the EBS variant.

Cause 2: launch the same Windows Server 2022 node (plus any second node), wait for registration, then call ssm:DescribeInstanceProperties(InstancePropertyFilterList=[{'key':'InstanceIds','valueSet':[id]}]) and ec2:DescribeInstances(InstanceIds=[id]). Compare InstanceProperties[0].InstanceState ('Active') with Instances[0].State.Name ('running').
