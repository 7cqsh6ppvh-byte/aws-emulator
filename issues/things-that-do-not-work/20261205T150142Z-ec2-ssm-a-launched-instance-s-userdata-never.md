Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ssm.guest-user-data-output-read-back-through-run-command
Issue-Key: ec2__ssm.guest-user-data-output-read-back-through-run-command|run#29|AssertionError|assert _marker(out, "GUEST-UD-DIGEST") == expected_user_data_digest, (
Issue-Commit: 753fbcf9f4cb709f90022f1e87501ddd33a93e42

# ec2__ssm: a launched instance's UserData never reaches the guest — /var/lib/cloud/instance/user-data.txt is empty, so the digest read back through Run Command does not match the bytes handed to RunInstances

> _Note: this issue was identified against the code base at commit `753fbcf9f4cb709f90022f1e87501ddd33a93e42`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunInstances

## Description
Cause 1 of 1: the UserData blob accepted by RunInstances is never materialised inside the guest.

AWS: RunInstances accepts a base64-encoded UserData blob (Smithy: com.amazonaws.ec2#RunInstances, input member UserData, a sensitive String the SDK base64-encodes). cloud-init on the launched instance writes the decoded bytes verbatim to /var/lib/cloud/instance/user-data.txt, so a guest-side read of that file (here through ssm:SendCommand / AWS-RunShellScript, whose stdout is read back with GetCommandInvocation) hashes to exactly the SHA-256 of the bytes the caller handed to RunInstances. The model states nothing about the guest filesystem path; that part is recorded behavior only, and the recording shows the two digests equal. Both DescribeInstanceAttribute(Attribute=userData) and the guest copy must agree with what was submitted.

Emulator: the guest-side read produces nothing — the marker the check extracts from the command output (GUEST-UD-DIGEST) is the empty string, while the submitted bytes hash to a 64-hex digest. The command invocation itself returns output (the marker framing is present), so the script ran; the user-data file is absent or zero-length in the guest. That means UserData is stored only in the control-plane record and is never handed to the guest's first-boot provisioning.

Why: every bootstrap pattern that depends on user data silently does nothing — ECS/EKS node registration, agent installation, config injection, cloud-init write_files/runcmd. A client observes a successfully launched, SSM-managed, Online instance whose configuration was never applied, and gets no error anywhere to tell it so: RunInstances returns 200 and the Run Command invocation returns Success. Anything that then reads back the instance's own bootstrap artefacts sees an unprovisioned machine.

Fix: the EC2 guest/data-plane boot path — the component that provisions a launched instance's first-boot state must decode RunInstances' UserData and write it to the guest's cloud-init user-data location before the guest is reported Online, and run it as cloud-init does. The control-plane storage of the attribute is already correct; the delivery to the guest is the missing piece. Note the open issue 20261113T123420Z-ec2-data-plane-a-launched-guest-never-runs.md covers the ec2-only data-plane symptom; it did not carry this check's replay key, so this check is filed here against the ec2__ssm path that reads the payload back through Run Command.

Traces: ec2__ssm.guest-user-data-output-read-back-through-run-command.

## Evidence
AssertionError: the bytes cloud-init found in /var/lib/cloud/instance/user-data.txt hashed to '', but the bytes handed to RunInstances hash to '<sha256 of the submitted UserData>' — the guest did not receive what the control plane was given

Expected: the digest computed in the guest equals the SHA-256 of the UserData bytes passed to RunInstances (the recording shows the two equal).
Actual: the guest-side digest marker is empty — the user-data file in the guest is absent or empty, while the submitted blob is non-empty.
(The 64-hex value above is this run's payload digest and is not part of the requirement; the requirement is that the two digests are equal for whatever payload was submitted.)

## Steps to Reproduce
1. ssm GetParameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 for an AMI id.
2. ec2 RunInstances (t3.micro) with an IAM instance profile carrying arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore and a non-empty UserData shell payload; record sha256 of the raw (pre-base64) payload bytes.
3. Wait for the instance to appear in ssm DescribeInstanceInformation as Online.
4. ssm SendCommand with AWS-RunShellScript on that instance, running a script that reads /var/lib/cloud/instance/user-data.txt and prints its sha256 between markers.
5. ssm GetCommandInvocation and compare the printed digest with the digest from step 2 — the emulator prints an empty digest.
