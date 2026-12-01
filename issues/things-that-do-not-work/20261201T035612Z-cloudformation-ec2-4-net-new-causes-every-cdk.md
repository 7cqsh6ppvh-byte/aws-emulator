Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2.cdk-destroy-removes-every-resource-the-stack-created cloudformation__ec2.cdk-diff-sees-a-template-change-and-is-blind-to-resource-drift cloudformation__ec2.cdk-l2-vpc-max-azs-clamps-to-the-regions-availability-zone-count cloudformation__ec2.cdk-l2-vpc-max-azs-two-deploys-two-nat-gateways cloudformation__ec2.cdk-l2-vpc-nat-gateways-one-overrides-the-per-az-default cloudformation__ec2.cdk-l2-vpc-private-isolated-subnets-deploy-with-no-egress-route cloudformation__ec2.cdk-vpc-from-lookup-classifies-the-nat-egress-private-subnet-group cloudformation__ec2.cfn-ec2-securitygroup-schema-structure-defers-to-ec2-api-and-warns cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete cloudformation__ec2.deploy-cfn-ec2-transit-gateway-route-table-association-duplicate-rejected-and-rolled-back
Issue-Key: cloudformation__ec2.cdk-destroy-removes-every-resource-the-stack-created|_bootstrap#15|AssertionError|assert r.returncode == 0, (
Issue-Key: cloudformation__ec2.cdk-diff-sees-a-template-change-and-is-blind-to-resource-drift|_bootstrap#17|AssertionError|assert r.returncode == 0, (
Issue-Key: cloudformation__ec2.cdk-l2-vpc-max-azs-clamps-to-the-regions-availability-zone-count|_bootstrap#16|AssertionError|assert r.returncode == 0, (
Issue-Key: cloudformation__ec2.cdk-l2-vpc-max-azs-two-deploys-two-nat-gateways|_bootstrap#16|AssertionError|assert r.returncode == 0, (
Issue-Key: cloudformation__ec2.cdk-l2-vpc-nat-gateways-one-overrides-the-per-az-default|_bootstrap#17|AssertionError|assert r.returncode == 0, (
Issue-Key: cloudformation__ec2.cdk-l2-vpc-private-isolated-subnets-deploy-with-no-egress-route|_bootstrap#17|AssertionError|assert r.returncode == 0, (
Issue-Key: cloudformation__ec2.cdk-vpc-from-lookup-classifies-the-nat-egress-private-subnet-group|_bootstrap#19|AssertionError|assert r.returncode == 0, (
Issue-Key: cloudformation__ec2.cfn-ec2-securitygroup-schema-structure-defers-to-ec2-api-and-warns|run#30|AssertionError|assert _WARN_MISSING_IPPROTOCOL in warn_reasons, (
Issue-Key: cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete|run#12|AssertionError|assert got == [(out["Tgw"], "available", stack, {"sim2real": stack, "sim2real-tgw": stack},
Issue-Key: ec2|DescribeTransitGatewayVpcAttachments|InvalidParameterValue
Issue-Commit: b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f

# cloudformation + ec2: 4 net-new causes — every CDK VPC check is blocked by the AttachRolePolicy 404, no schema-validation WARN event is ever emitted, and transit-gateway describes do not honour tag:<key> filters

> _Note: this issue was identified against the code base at commit `b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTransitGatewayVpcAttachments

## Description
FOUR net-new root causes under this service heading. ALL FOUR must be closed before this issue is submitted.

=== Cause 1 of 4: `cdk bootstrap` exits 1 because IAM AttachRolePolicy answers 404 NoSuchEntity for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, so every CDK-based EC2/VPC check dies before its body runs ===
Failing checks: cloudformation__ec2.cdk-destroy-removes-every-resource-the-stack-created, cloudformation__ec2.cdk-diff-sees-a-template-change-and-is-blind-to-resource-drift, cloudformation__ec2.cdk-l2-vpc-max-azs-clamps-to-the-regions-availability-zone-count, cloudformation__ec2.cdk-l2-vpc-max-azs-two-deploys-two-nat-gateways, cloudformation__ec2.cdk-l2-vpc-nat-gateways-one-overrides-the-per-az-default, cloudformation__ec2.cdk-l2-vpc-private-isolated-subnets-deploy-with-no-egress-route, cloudformation__ec2.cdk-vpc-from-lookup-classifies-the-nat-egress-private-subnet-group (7 checks).
AWS: Smithy (iam, awsQuery): AttachRolePolicy input {RoleName required @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required @length 20-2048}, output Unit (HTTP 200); errors include NoSuchEntity (404). Message is recorded behavior only: `Policy <PolicyArn> does not exist or is not attachable.` (fixed text `Policy ` + ` does not exist or is not attachable.`, PolicyArn from the request), raised only for an ARN that resolves to no policy. AWSCloudFormationReadOnlyAccess is AWS-published in the `aws` namespace at the root path and is attached by the CDKToolkit template to DeploymentActionRole, so AWS answers 200 and `cdk bootstrap` exits 0.
Emulator: HTTP 404 / NoSuchEntity / `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.`; CloudFormation's AWS::IAM::Role handler reports HandlerErrorCode NotFound with reason `Resource handler returned message: "...(Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"`; the CLI reports deploymentErrorCode 'IAMRole:NotFound' and exits 1.
Why: no CDK-synthesised VPC behaviour (maxAzs clamping, natGateways override, isolated subnets, vpc-from-lookup classification, `cdk diff`, `cdk destroy`) is reachable at all, and the refusal blames a correct, AWS-published ARN.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against and the AttachRolePolicy handler consulting it. Open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md is the same catalog gap but carries NONE of these seven replay keys and the suite reports none of them owned, so it does not cover them.
Traces: the seven check ids above.

=== Cause 2 of 4: CloudFormation emits no resource-level schema-validation WARN event, so a template whose properties fail the resource schema non-fatally carries no warning reason ===
Failing check: cloudformation__ec2.cfn-ec2-securitygroup-schema-structure-defers-to-ec2-api-and-warns (1 check).
AWS: recorded behavior only (no Smithy member governs stack events' text). When a resource's properties fail its CloudFormation resource schema in a way that does not block provisioning, CloudFormation records a CREATE_IN_PROGRESS stack event for that logical resource whose ResourceStatusReason is the two-part validation warning: `Resource template validation failed for resource <LogicalId> as the template has invalid properties. Please refer to the resource documentation to fix the template.` + newline + `Properties validation failed for resource <LogicalId> with message:` + newline + the schema message (`#/SecurityGroupEgress/0: required key [IpProtocol] not found` for an egress rule missing IpProtocol; `#: extraneous key [Bogus] is not permitted` for an unsupported property). Fixed text is everything but the logical id, which comes from the template, and the schema message, which comes from the offending property path; the create then still proceeds and fails (or succeeds) at the EC2 API.
Emulator: the set of CREATE_IN_PROGRESS reasons for the logical resource is EMPTY — `expected the WARN reason among set()`. No validation warning is emitted for either the missing required nested key or the extraneous key.
Why: a client that reads stack events to learn why its template is wrong — the only place CloudFormation reports non-fatal schema problems — sees nothing, so a template with an unsupported or malformed property looks clean right up to a later, differently-worded EC2 refusal.
Fix: CloudFormation's pre-provision property-validation path and the stack-event writer that attaches its warning as the CREATE_IN_PROGRESS ResourceStatusReason.
Traces: cloudformation__ec2.cfn-ec2-securitygroup-schema-structure-defers-to-ec2-api-and-warns.

=== Cause 3 of 4: DescribeTransitGateways with a tag:<key> filter matches nothing, so a CloudFormation-created transit gateway carrying that tag is invisible ===
Failing check: cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete (1 check).
AWS: Smithy (ec2, ec2Query): DescribeTransitGateways input {TransitGatewayIds, Filters (FilterList, xmlName Filter), MaxResults @range 5-1000, NextToken, DryRun}, output {TransitGateways, NextToken}, paginated. Filter.Name is documented as "The name of the filter. Filter names are case-sensitive." and EC2's describe operations accept the generic `tag:<key>` filter, so DescribeTransitGateways(Filters=[{Name:'tag:<key>', Values:[<value>]}]) returns every transit gateway carrying that tag — here the stack's TGW, State `available`, with its template tag and the stack tag propagated.
Emulator: the call succeeds (HTTP 200) and returns an EMPTY TransitGateways list for a transit gateway the same stack just created and reported CREATE_COMPLETE for. Either the `tag:<key>` filter is not honoured on this operation or the template/stack tags never reach the transit gateway; both read to a client as "the resource does not exist".
Why: tag filters are how callers find CloudFormation-provisioned resources they did not record ids for; a silent empty answer makes inventory, cleanup and drift tooling conclude a live transit gateway is gone.
Fix: the EC2 DescribeTransitGateways filter evaluation (tag:<key> support) and the transit-gateway create path's tag propagation/state.
Traces: cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete.

=== Cause 4 of 4: DescribeTransitGatewayVpcAttachments rejects a tag:<key> filter as an invalid filter value ===
Failing check: cloudformation__ec2.deploy-cfn-ec2-transit-gateway-route-table-association-duplicate-rejected-and-rolled-back (1 check).
AWS: Smithy (ec2, ec2Query): DescribeTransitGatewayVpcAttachments input {TransitGatewayAttachmentIds, Filters (FilterList, xmlName Filter), MaxResults @range 5-1000, NextToken, DryRun}, output {TransitGatewayVpcAttachments, NextToken}; no modeled errors (EC2 reports InvalidParameterValue as a 400 ec2Query error). Filter.Name is "The name of the filter. Filter names are case-sensitive." and the generic `tag:<key>` filter is accepted on EC2 describes, so this call answers HTTP 200 with the matching attachments.
Emulator: the call is refused with `InvalidParameterValue` and message `Value (tag:sim2real) for parameter Filter is invalid.` — fixed text `Value (` + `) for parameter Filter is invalid.` with the rejected filter NAME interpolated (and note the message names the filter name under the parameter `Filter`). The emulator's filter-name allow-list for this operation has no `tag:<key>` entry.
Why: a client enumerating its own attachments by tag gets a hard 400 instead of results, so every tag-scoped lookup or cleanup path fails rather than degrading.
Fix: the EC2 DescribeTransitGatewayVpcAttachments filter-name validation and evaluation — accept `tag:<key>` (and `tag-key`) as EC2 does, and keep InvalidParameterValue for genuinely unknown filter names.
Traces: cloudformation__ec2.deploy-cfn-ec2-transit-gateway-route-table-association-duplicate-rejected-and-rolled-back.

## Evidence
One replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1492/2813 passed (53.0%), 765 mismatched, 556 errored, 0 skipped, bootstrap_signal false. cloudformation and ec2 both answer; most cloudformation__ec2 failures are already filed and only these ten checks are net-new.

CAUSE 1 — 7 [mismatch] checks, each dying in its `cdk bootstrap` step with the identical tail:
  AssertionError: cdk bootstrap failed rc=1: ... deploymentErrorCode: 'IAMRole:NotFound' / Resource updates failed: <toolkit-stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) / Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)
  Expected: AttachRolePolicy -> 200, DeploymentActionRole CREATE_COMPLETE, bootstrap exit 0. Actual: 404 NoSuchEntity, exit 1.

CAUSE 2 — [mismatch] cloudformation__ec2.cfn-ec2-securitygroup-schema-structure-defers-to-ec2-api-and-warns
  check_...py:160 — assert _WARN_MISSING_IPPROTOCOL in warn_reasons
  AssertionError: missing Egress.IpProtocol: expected the WARN reason among set()
  warn_reasons is {reason for status,reason in the SG's events if status == 'CREATE_IN_PROGRESS' and reason}.
  Expected (AWS): one CREATE_IN_PROGRESS event on logical resource SG with ResourceStatusReason
    'Resource template validation failed for resource SG as the template has invalid properties. Please refer to the resource documentation to fix the template.\nProperties validation failed for resource SG with message:\n#/SecurityGroupEgress/0: required key [IpProtocol] not found'
    (and, for the sibling case, '#: extraneous key [Bogus] is not permitted'), followed by the EC2-API refusal at CREATE_FAILED.
  Actual (emulator): no CREATE_IN_PROGRESS event carries any reason — the warn set is empty. The logical id SG comes from the template; the schema message comes from the offending property path; the rest of the text is fixed.

CAUSE 3 — [mismatch] cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete
  check_...py:245 — assert got == [(out['Tgw'], 'available', <stack>, {'sim2real': <stack>, 'sim2real-tgw': <stack>}, 'disable', 'disable')]
  AssertionError: DescribeTransitGateways by stack tag []
  The preceding assertion passed: the stack reached CREATE_COMPLETE, so the transit gateway exists and its id is in the stack outputs.
  Expected (AWS): DescribeTransitGateways(Filters=[{'Name':'tag:sim2real','Values':[<stack>]}]) -> HTTP 200 with that one transit gateway, State 'available'.
  Actual (emulator): HTTP 200 with TransitGateways = []. The tag key/value and the generated tgw id are per-run; the filter form tag:<key> and the non-empty match are the requirement.

CAUSE 4 — [error] cloudformation__ec2.deploy-cfn-ec2-transit-gateway-route-table-association-duplicate-rejected-and-rolled-back
  botocore.exceptions.ClientError: An error occurred (InvalidParameterValue) when calling the DescribeTransitGatewayVpcAttachments operation: Value (tag:sim2real) for parameter Filter is invalid.
  Expected (AWS): HTTP 200 with the attachments carrying that tag. Actual (emulator): 400 InvalidParameterValue. The tag key is from the request; the refusal itself is the defect.

Model grounding — smithy_query on services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json: DescribeTransitGateways and DescribeTransitGatewayVpcAttachments both take Filters:FilterList (xmlName Filter) with no modeled restriction on filter names, output their respective lists plus NextToken, and declare no errors; Filter.Name is documented only as case-sensitive. Managed-policy grounding is from the iam model (AttachRolePolicy -> Unit output, NoSuchEntity httpError 404).

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Cause 1: iam.AttachRolePolicy(RoleName=<any existing role>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess'). Expected HTTP 200 empty; observed HTTP 404 NoSuchEntity 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.' Then `cdk bootstrap aws://<account>/<region>`: expected exit 0, observed exit 1 with deploymentErrorCode 'IAMRole:NotFound'.
3. Cause 2: CreateStack with one AWS::EC2::SecurityGroup (logical id SG) in an existing VPC whose SecurityGroupEgress[0] omits IpProtocol, e.g. Properties={GroupDescription:'missing egress protocol', VpcId:<vpc>, SecurityGroupEgress:[{CidrIp:'10.0.0.0/32'}]}. Wait for the stack to settle, then DescribeStackEvents(StackName=<stack>).
   Expected: a CREATE_IN_PROGRESS event for SG whose ResourceStatusReason is the two-part 'Resource template validation failed for resource SG ... #/SecurityGroupEgress/0: required key [IpProtocol] not found' warning, then CREATE_FAILED with the EC2 refusal.
   Observed: no CREATE_IN_PROGRESS event carries a reason. Repeat with Properties={GroupDescription:'has an unsupported property', VpcId:<vpc>, Bogus:'x'}: expected the '#: extraneous key [Bogus] is not permitted' warning on a stack that still reaches CREATE_COMPLETE; observed no warning.
4. Cause 3: CreateStack with an AWS::EC2::TransitGateway tagged {'sim2real': <stack>} (plus a template tag), Tags=[{'Key':'sim2real','Value':<stack>}]; after CREATE_COMPLETE call ec2.DescribeTransitGateways(Filters=[{'Name':'tag:sim2real','Values':[<stack>]}]).
   Expected: HTTP 200 listing that transit gateway with State 'available' and both tags. Observed: HTTP 200 with an empty list.
5. Cause 4: with a transit-gateway VPC attachment tagged {'sim2real': <stack>}, call ec2.DescribeTransitGatewayVpcAttachments(Filters=[{'Name':'tag:sim2real','Values':[<stack>]}]).
   Expected: HTTP 200 with the attachment. Observed: HTTP 400 InvalidParameterValue 'Value (tag:sim2real) for parameter Filter is invalid.'
6. Re-replay the ten check ids in trace_ids. The seven CDK ones have never run past bootstrap, so they may then reveal further VPC assertions; those are separate findings, not this issue.
