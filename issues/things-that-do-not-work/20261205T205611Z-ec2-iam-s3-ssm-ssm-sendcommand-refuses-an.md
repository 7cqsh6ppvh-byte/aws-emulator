Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-withdrawn-after-disassociate-iam-instance-profile
Issue-Key: ssm|SendCommand|InvalidInstanceId
Issue-Commit: 45ef64994107fe8bbd141b24ac3c06c15c2b4775

# ec2__iam__s3__ssm: SSM SendCommand refuses an Online managed node with InvalidInstanceId once its IAM instance profile is disassociated, so the withdrawn-credentials scenario can never be probed

> _Note: this issue was identified against the code base at commit `45ef64994107fe8bbd141b24ac3c06c15c2b4775`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendCommand

## Description
REOPENS 20261107T081213Z-ec2-iam-s3-ssm-an-instance-launched-with.md: its fix left the call refused. That fixed issue carries this exact check id in its Issue-Trace-Ids and its Fix names "in-guest execution for SendCommand/GetCommandInvocation"; the node now does come Online, but the Run Command call the check needs after disassociation is refused.

One net-new root cause grounded in the failing check the suite lists under '### ec2__iam__s3__ssm'. 1 CAUSE.

Cause 1 of 1: SSM SendCommand refuses a registered managed node with InvalidInstanceId after DisassociateIamInstanceProfile has removed that instance's IAM instance profile, even though the instance is still running and the emulator's own DescribeInstanceInformation reported PingStatus 'Online' for it. Failing check: ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-withdrawn-after-disassociate-iam-instance-profile.

AWS: a node's reachability by Run Command is a property of the node's Systems Manager registration and of the instance's lifecycle state, not of whether an IAM instance profile is currently associated. Smithy (services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json) documents InvalidInstanceId for SendCommand as covering exactly four situations: no permission to access the managed node; SSM Agent not running; SSM Agent not registered with the SSM endpoint; and "The managed node isn't in a valid state. Valid states are: Running, Pending, Stopped, and Stopping. Invalid states are: Shutting-down and Terminated." Removing the instance profile is none of these — the instance stays in state 'running' (the check asserts this at the end via ec2 DescribeInstances) and the node stays registered — so AWS answers SendCommand 200 with a Command, and what changes is only what IMDS serves inside the guest: the iam/security-credentials listing and iam/info answer 404 and the guest's credential chain resolves nothing (https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/instancedata-data-categories.html). Smithy models no message text for InvalidInstanceId; AWS words this error class with the variable parts interpolated — the request's InstanceIds list and the caller's account id — i.e. "Instances [[<instance-id>, ...]] not in a valid state for account <account-id>", where "Instances [[" / "]] not in a valid state for account " is the fixed text and the id list and account id come from the request and the caller's identity.

Emulator: SendCommand answers the modeled client error InvalidInstanceId (HTTP 400, httpError defaulted) with the message "Instances not in a valid state for account". Two divergences in one call: (a) the call is refused at all — the node was Online in this same emulator a moment earlier (the check's agent wait polls DescribeInstanceInformation until PingStatus == 'Online' and converged, and the pre-disassociation probe on the same instance was accepted and returned the guest's JSON, as the sibling check ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-put-object-outside-role-policy-denied shows by reaching its IMDS assertions), and the only state change between the accepted SendCommand and the refused one is ec2 DisassociateIamInstanceProfile reaching 'disassociated'; (b) the refusal sentence carries neither variable part — no bracketed instance-id list taken from the request's InstanceIds and no account id taken from the caller — so it is a constant string that cannot say which node or which account was refused.

Why: a client that removes an instance profile loses its whole management path to a still-running instance. Operationally, Run Command is how a profile-less instance is repaired (re-associate a profile, inspect the guest, roll back), and AWS keeps that path open; here it is closed by a 400 whose documented meaning is "terminated/shutting-down or unregistered agent", so a caller branching on InvalidInstanceId will conclude the node is gone and stop retrying. Even a caller that only logs the error gets a sentence with no node id and no account id, so the refusal cannot be attributed to a resource.

Fix: the ssm crate's SendCommand handler and the managed-node validity predicate it consults (services/service-com-amazonaws-ssm-amazonssm) — node reachability must key off the SSM registration and the EC2 instance lifecycle state, not off a live IAM instance-profile association, so the two SSM views (DescribeInstanceInformation PingStatus and SendCommand's validity gate) agree; and that handler's InvalidInstanceId serializer must render the message with the request's InstanceIds and the caller's account id interpolated.

Traces: ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-withdrawn-after-disassociate-iam-instance-profile.

## Evidence
Replay of simparity-behavioral-aws-v1 against this checkout. The check is listed under '### ec2__iam__s3__ssm' and is the only failure in the whole suite not already marked OWNED/ALREADY FILED.

[error] ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-withdrawn-after-disassociate-iam-instance-profile:
  File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
  botocore.errorfactory.InvalidInstanceId: An error occurred (InvalidInstanceId) when calling the SendCommand operation: Instances not in a valid state for account

The check reaches that call only after: (1) _await_agent converged — it polls ssm DescribeInstanceInformation(Filters=[{'Key':'InstanceIds','Values':[<id>]}]) until the entry's PingStatus == 'Online'; (2) the pre-disassociation probe p1 ran through ssm SendCommand('AWS-RunShellScript') + GetCommandInvocation and its assertions passed; (3) ec2 DisassociateIamInstanceProfile returned State 'disassociating' and the association poll reached 'disassociated'. The next SendCommand, for probe p2, is the refused call.

Expected (AWS): SendCommand returns 200 with a Command for the still-'running', still-registered node; the guest's probe then reports list_http=404, info_http=404, a credential chain that finds nothing, and a failed S3 PutObject.
Actual (emulator): HTTP 400 InvalidInstanceId with the constant message "Instances not in a valid state for account" — no bracketed InstanceIds list from the request and no account id from the caller.

Cross-check inside the same suite run: the sibling check ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-put-object-outside-role-policy-denied (same launch/agent-wait/Run-Command helpers, profile still associated) is accepted by SendCommand and fails later on IMDS content, so SendCommand is only refused once the profile association is gone. Instance ids, bucket names and markers are this run's values and are not part of the requirement.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Replay simparity-behavioral-aws-v1 and re-run the check id in trace_ids.
3. By hand: iam CreateRole trusted by ec2.amazonaws.com; AttachRolePolicy arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore plus an inline s3:PutObject policy; CreateInstanceProfile + AddRoleToInstanceProfile.
4. ec2 RunInstances into a public subnet with IamInstanceProfile={'Name': <profile>} and MetadataOptions={'HttpTokens':'required','HttpEndpoint':'enabled'}; wait for state 'running'.
5. Poll ssm DescribeInstanceInformation(Filters=[{'Key':'InstanceIds','Values':[<id>]}]) until PingStatus == 'Online'.
6. ssm SendCommand(InstanceIds=[<id>], DocumentName='AWS-RunShellScript', Parameters={'commands':[...]}) — accepted, returns a Command.
7. ec2 DescribeIamInstanceProfileAssociations(Filters=[{'Name':'instance-id','Values':[<id>]}]) then ec2 DisassociateIamInstanceProfile(AssociationId=<id>); poll until no association remains in a state other than 'disassociated'.
8. Repeat step 6 verbatim. Expected: 200 with a Command (the instance is still 'running' and still a registered managed node), and inside the guest IMDS now answers 404 for the role listing and iam/info. Actual: HTTP 400 InvalidInstanceId, message "Instances not in a valid state for account" — the node is unreachable by Run Command and the message names neither the instance nor the account.
