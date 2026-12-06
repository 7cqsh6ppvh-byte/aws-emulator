Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-asgeni-traj-run-instances-ni-device-index-and-placement
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-asgeni-traj-run-instances-ni-device-index-and-placement ec2-asgeni-traj-run-instances-ni-param-conflicts ec2-run-instances-placement-zone-subnet-zone-mismatch ec2-run-instances-rejects-burstable-type-in-cluster-placement-group ec2-trajwire-deb-deb-instance-type-casing-and-absent-ami ec2-trajwire-deb-deb-security-group-name-passed-with-subnet ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|RunInstances|4xx->4xx|status
Issue-Key: ec2|DescribeLaunchTemplates|4xx->2xx|$.Response
Issue-Key: ec2|DescribeLaunchTemplates|4xx->2xx|status
Issue-Related: 20261103T071133Z-ec2-invalid-enum-and-attribute-values-are-refused.md
Issue-Related: 20261123T135115Z-ec2-launch-path-dryrun-precedence-and-network-interface.md
Issue-Commit: 8bf7c153ac51c318416926f03e1110d6adb8cdd6

# ec2 launch-path requests that AWS refuses are answered successfully instead

> _Note: this issue was identified against the code base at commit `8bf7c153ac51c318416926f03e1110d6adb8cdd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunInstances

## Description
Two net-new causes on the EC2 launch/launch-template path share one root fault: a request AWS refuses is answered with a non-refusal (a DryRun short-circuit, or a plain 200), so the modeled error never reaches the client.

Cause 1 of 2: RunInstances evaluates DryRun BEFORE validating the request, so every invalid dry-run launch is answered 412 DryRunOperation instead of the parameter/not-found refusal.
  AWS: RunInstances with DryRun=true is documented to check permissions "without actually making the request"; the DryRunOperation response is the "Request would have succeeded, but DryRun flag is set." answer, i.e. AWS only answers it when the request is otherwise valid. Request validation runs first, so a dry run that names a security group that is not in the launch VPC is refused HTTP 400, error code InvalidGroup.NotFound, message "The security group '<group-id>' does not exist in VPC '<vpc-id>'" — fixed text "The security group '" ... "' does not exist in VPC '" ... "'", with the group id taken from the request's SecurityGroupIds/NetworkInterface groups and the VPC id taken from the VPC resolved for the launch (subnet's VPC, or the default VPC). Smithy: RunInstances declares no modeled errors (EC2 query protocol carries its error codes out of band), so the code/message above are recorded behavior only, reproduced from the recorded response. The same precedence governs the other refusals the cluster's members exercise (placement AvailabilityZone vs subnet zone mismatch, a burstable type in a cluster placement group, instance-type casing, an absent AMI id, a security-group NAME passed together with a subnet): each is a 400 request-validation refusal under AWS, not a 412.
  Emulator: answers HTTP 412 with Code 'DryRunOperation' and message 'Request would have succeeded, but DryRun flag is set.' for all six recorded dry-run launches, including the ones whose parameters cannot succeed.
  Why: a client that uses DryRun as a pre-flight validator (the documented use) is told every malformed launch "would have succeeded". Terraform/CloudFormation-style plan-then-apply flows and CLI --dry-run checks therefore pass on launches that fail for real, and the caller never sees which parameter is wrong.
  Fix: the RunInstances handler's ordering — run input/state validation before the DryRun short-circuit, and only answer DryRunOperation when validation produced no refusal.
  Traces: ec2-asgeni-traj-run-instances-ni-device-index-and-placement#task#10 (representative), plus ec2-asgeni-traj-run-instances-ni-param-conflicts#task#7, ec2-run-instances-placement-zone-subnet-zone-mismatch#task#3, ec2-run-instances-rejects-burstable-type-in-cluster-placement-group#task#4, ec2-trajwire-deb-deb-instance-type-casing-and-absent-ami#task#4, ec2-trajwire-deb-deb-security-group-name-passed-with-subnet#task#5.

Cause 2 of 2: DescribeLaunchTemplates answers 200 for a launch-template NAME that does not exist instead of refusing it.
  AWS: DescribeLaunchTemplates filtered by LaunchTemplateNames refuses an unknown name — HTTP 400, error code InvalidLaunchTemplateName.NotFoundException, message "At least one of the launch templates specified in the request does not exist." That message is entirely fixed text with no variable parts. Smithy: DescribeLaunchTemplates input has LaunchTemplateNames (LaunchTemplateNameStringList) and declares no modeled errors, so the code and message are recorded behavior only, taken from the recorded response.
  Emulator: answers HTTP 200 and serves a result instead of the refusal; the whole $.Response error envelope is absent.
  Why: a caller probing for a template's existence by name (the usual "does my template exist yet" step before CreateLaunchTemplateVersion or RunInstances) reads a success and concludes the template exists, then fails later with an unrelated error. Error-handling branches keyed on InvalidLaunchTemplateName.NotFoundException are dead code against the emulator.
  Fix: DescribeLaunchTemplates' validation/lookup step — resolve every requested name against state and refuse with the not-found error when any one is unknown, rather than filtering it out of the result set.
  Traces: ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override#task#9.

Neither cause is carried by an open issue's replay key (both clusters came back with an empty owned_by). The nearest open issues are 20261123T135115Z-ec2-launch-path-dryrun-precedence-and-network-interface.md (RunInstances network-interface message text, a different divergence key) and 20261204T211750Z-ec2-createlaunchtemplate-refuses-a-valid-launch-template-create.md (the create path); neither describes the DryRun-before-validation ordering or the DescribeLaunchTemplates name lookup.

## Evidence
Cause 1 — fixture ec2-asgeni-traj-run-instances-ni-device-index-and-placement, step task#10, RunInstances:
  expected: HTTP 400, $.Response.Errors.Error.Code = 'InvalidGroup.NotFound', $.Response.Errors.Error.Message = "The security group 'sg-01eeee4696a5c0ace' does not exist in VPC 'vpc-00000000000000083'"
  actual:   HTTP 412, $.Response.Errors.Error.Code = 'DryRunOperation', $.Response.Errors.Error.Message = 'Request would have succeeded, but DryRun flag is set.'
  (cluster divergence_key service=ec2|RunInstances|status=400->412; 6 affected steps, each exercising a different parameter refusal and all answered 412 DryRunOperation)

Cause 2 — fixture ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override, step task#9, DescribeLaunchTemplates:
  expected: HTTP 400, $.Response = {'Errors': {'Error': {'Code': 'InvalidLaunchTemplateName.NotFoundException', 'Message': 'At least one of the launch templates specified in the request does not exist.'}}, 'RequestID': <not asserted>}
  actual:   HTTP 200, $.Response missing entirely
  (cluster divergence_key service=ec2|DescribeLaunchTemplates|status=400->200)

## Steps to Reproduce
1. git clone the repo and boot the emulator from that checkout.
2. Replay the wire corpus simparity-wire-aws-v1.
3. Cause 1: replay fixture ec2-asgeni-traj-run-instances-ni-device-index-and-placement step task#10 — a RunInstances with DryRun=true naming a security group that is not in the launch VPC. Observe 412/DryRunOperation where AWS answers 400/InvalidGroup.NotFound. The other five steps listed under Traces reproduce the same ordering fault with different invalid parameters.
4. Cause 2: replay fixture ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override step task#9 — DescribeLaunchTemplates with a LaunchTemplateNames entry that was never created. Observe HTTP 200 instead of 400 InvalidLaunchTemplateName.NotFoundException.
