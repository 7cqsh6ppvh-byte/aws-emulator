Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ssm.canonical-ubuntu-ami-parameter-resolves-while-an-unpublished-release-is-not-found
Issue-Key: ssm|GetParameter|ParameterNotFound
Issue-Commit: 8ce01863317bcd010455012273e5b1cf776046d1

# ec2__ssm: SSM GetParameter does not serve the AWS-owned /aws/service public-parameter namespace, so the Canonical Ubuntu ami-id path is refused ParameterNotFound

> _Note: this issue was identified against the code base at commit `8ce01863317bcd010455012273e5b1cf776046d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetParameter

## Description
One net-new root cause.

Cause 1 of 1: GetParameter on a PUBLISHED AWS-owned public parameter under /aws/service/* is refused ParameterNotFound, so the namespace is absent entirely and a published path is indistinguishable from an unpublished one.

AWS: Smithy (com.amazonaws.ssm#AmazonSSM): GetParameter input Name is required with @length min 1 / max 2048 (target PSParameterName); output GetParameterResult.Parameter; modeled errors InternalServerError (500), InvalidKeyId (400), ParameterNotFound (httpError 400, awsQueryError code ParameterNotFound / 404) and ParameterVersionNotFound (400). Beyond the per-account parameters a caller writes, AWS serves a read-only, AWS-owned public-parameter namespace rooted at /aws/service/*; Canonical publishes Ubuntu AMI ids in it at /aws/service/canonical/ubuntu/server/<release>/stable/current/<architecture>/hvm/<root-device>/ami-id. For a path whose release IS published, GetParameter answers HTTP 200 with Parameter.Name echoing the requested path verbatim, Parameter.Type "String" and Parameter.Value the Region's AMI id (an "ami-" prefixed id) — and that id resolves through EC2 DescribeImages(ImageIds=[value]) to exactly one image with State "available", Architecture "x86_64", ImageType "machine", VirtualizationType "hvm", RootDeviceType "ebs", Public true, a Name beginning "ubuntu/images/" and a Description naming "Canonical, Ubuntu, <release>". Only a path whose release Canonical never published is refused, and that refusal is ParameterNotFound whose message is the EMPTY string: the whole message is fixed text (empty) and AWS supplies no variable part — it does not echo the requested Name. The release number, architecture, root-device token and the resolved AMI id are values taken from the request and from the Region's catalog, not literals of any one run.

Emulator: the FIRST GetParameter — on the published path /aws/service/canonical/ubuntu/server/22.04/stable/current/amd64/hvm/ebs-gp2/ami-id — raises botocore.errorfactory.ParameterNotFound: "An error occurred (ParameterNotFound) when calling the GetParameter operation:" with an empty message. No Parameter is returned, so Name/Type/Value are never served and the subsequent DescribeImages join is never reached. Because the published and the unpublished (/37.04/) path both answer ParameterNotFound, the emulator's parameter store has no /aws/service/* namespace at all rather than a catalog with a published subset.

Why: resolving an AMI id through an AWS-owned SSM public parameter is the documented, Region-portable way for clients, CloudFormation templates (ssm dynamic references / AWS::SSM::Parameter::Value<AWS::EC2::Image::Id>) and launch tooling to pin a distro image without hard-coding an id. A client relying on AWS's behavior reads a 404-class ParameterNotFound for a path AWS resolves, concludes the image does not exist in the Region, and either aborts the launch or falls back to a hard-coded id. The failure is also silent as to its cause: since the unpublished path is refused identically, a client cannot distinguish "this release is not published" from "this emulator serves no public parameters", so negative-path logic that keys on ParameterNotFound passes for the wrong reason.

Fix: the GetParameter handler's resolution of the AWS-owned /aws/service/* public-parameter namespace and the read-only catalog backing it in the ssm crate's parameter state, plus the join from that catalog to the EC2 public AMI catalog so a resolved Value names an image DescribeImages serves with the attributes above. Related but distinct: open issue 20261127T205235Z-ec2-aws-owned-ami-snapshot-and-prefix-list.md covers EC2's OWN AWS-owned catalogs (DescribeImages/DescribeSnapshots/prefix lists); it does not cover SSM's public-parameter namespace, which is this cause.

Traces: behavioral check ec2__ssm.canonical-ubuntu-ami-parameter-resolves-while-an-unpublished-release-is-not-found (verdict: error).

## Evidence
Failing check: [error] ec2__ssm.canonical-ubuntu-ami-parameter-resolves-while-an-unpublished-release-is-not-found

Replay output (tail):
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
  botocore.errorfactory.ParameterNotFound: An error occurred (ParameterNotFound) when calling the GetParameter operation:

The raise happens on the check's FIRST call, ssm.get_parameter(Name="/aws/service/canonical/ubuntu/server/22.04/stable/current/amd64/hvm/ebs-gp2/ami-id"), before any assertion runs.

Expected (AWS): HTTP 200 with Parameter.Name == the requested path, Parameter.Type == "String", Parameter.Value an "ami-"-prefixed id; then ec2.describe_images(ImageIds=[that value]) returns exactly that one image with {State: "available", Architecture: "x86_64", ImageType: "machine", VirtualizationType: "hvm", RootDeviceType: "ebs", Public: true}, Name beginning "ubuntu/images/" and Description containing "Canonical, Ubuntu, 22.04".

Actual (emulator): ParameterNotFound (error code "ParameterNotFound", message "") for that published path — the same refusal the emulator gives for the deliberately unpublished path /aws/service/canonical/ubuntu/server/37.04/stable/current/amd64/hvm/ebs-gp2/ami-id, which is the only path AWS refuses. Fixed text of that message is the empty string; it carries no request- or state-derived part.

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite (simparity-behavioral-aws-v1).
2. Run check ec2__ssm.canonical-ubuntu-ami-parameter-resolves-while-an-unpublished-release-is-not-found, or reproduce directly:
   a. ssm.get_parameter(Name="/aws/service/canonical/ubuntu/server/22.04/stable/current/amd64/hvm/ebs-gp2/ami-id")
      -> observe ParameterNotFound instead of a Parameter with Type "String" and an "ami-" Value.
   b. ec2.describe_images(ImageIds=[<the Value from step a>]) -> never reached; should return one available, public, x86_64 hvm/ebs image named "ubuntu/images/..." and described as "Canonical, Ubuntu, 22.04 ...".
   c. ssm.get_parameter(Name="/aws/service/canonical/ubuntu/server/37.04/stable/current/amd64/hvm/ebs-gp2/ami-id")
      -> this is the ONLY one of the two AWS refuses, with code ParameterNotFound and an empty message; the emulator answers it identically to (a), showing the /aws/service/* namespace is absent rather than partially published.
