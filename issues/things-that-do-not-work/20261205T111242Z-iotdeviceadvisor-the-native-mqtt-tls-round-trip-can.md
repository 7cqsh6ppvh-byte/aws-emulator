Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iotdeviceadvisor.mqtt-connect-native-protocol-round-trip
Issue-Shape-Id: com.amazonaws.iotdeviceadvisor#IotSenateService
Issue-Key: iam|AttachRolePolicy|NoSuchEntity
Issue-Commit: c90768fce1eab1dd28134ae256d7de797eeb70ba

# iotdeviceadvisor: the native MQTT/TLS round-trip can never start — AttachRolePolicy answers 404 NoSuchEntity for the published AWS-managed policy arn:aws:iam::aws:policy/AWSIoTFullAccess

> _Note: this issue was identified against the code base at commit `c90768fce1eab1dd28134ae256d7de797eeb70ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause.

Cause 1 of 1: the IAM AWS-managed-policy catalog the emulator serves does not contain AWSIoTFullAccess, so the Device Advisor suite-run role can never be granted the IoT permissions the run needs, and the native MQTT/TLS data-plane check is cut off at its very first setup call. Failing check id: iotdeviceadvisor.mqtt-connect-native-protocol-round-trip.

AWS: AttachRolePolicy(RoleName, PolicyArn) attaches a managed policy to a role. Smithy (com-amazonaws-iam-awsidentitymanagementv20100508): AttachRolePolicy input RoleName @required (roleNameType, @length 1..64, @pattern ^[\w+=,.@-]+$) and PolicyArn @required (arnType, @length 20..2048); output is Unit (an empty 200 body under the awsQuery protocol); modeled errors are InvalidInput (400), LimitExceeded (409), NoSuchEntity (404), PolicyNotAttachable (400), UnmodifiableEntity (400), ServiceFailure (500). NoSuchEntity is reserved for an entity that does not exist. arn:aws:iam::aws:policy/AWSIoTFullAccess is an AWS-published, AWS-managed, attachable policy that exists in every account and partition, so on real AWS this call answers 200 with an empty AttachRolePolicyResult and the policy appears in ListAttachedRolePolicies for that role. AWS never answers NoSuchEntity for it, and the attachability refusal it does model (PolicyNotAttachable, 400) does not apply to a customer-attachable AWS-managed policy either.

Emulator: the call is refused with HTTP 404 / error code NoSuchEntity and the message 'Policy arn:aws:iam::aws:policy/AWSIoTFullAccess does not exist or is not attachable.' (botocore raises NoSuchEntityException: 'An error occurred (NoSuchEntity) when calling the AttachRolePolicy operation: Policy arn:aws:iam::aws:policy/AWSIoTFullAccess does not exist or is not attachable.'). In that message the fixed text is 'Policy ' + <PolicyArn> + ' does not exist or is not attachable.' — the only variable part is the PolicyArn copied from the request; it is the emulator's own not-found wording for an ARN its managed-policy catalog does not know, and no AWS response for this ARN carries it. Because the refusal lands during setup, the check never reaches GetEndpoint / StartSuiteRun / the MQTT CONNECT at all, so the whole Device Advisor native data plane is unobservable.

Why: a client that provisions a Device Advisor (or any IoT) role the documented way — create the role, attach the published AWS-managed policy by ARN, then use it — fails at the attach with a 404 that AWS never returns. Every IoT/Device Advisor setup script, CloudFormation AWS::IAM::Role with ManagedPolicyArns, Terraform aws_iam_role_policy_attachment or CDK role.addManagedPolicy that names AWSIoTFullAccess is dead on arrival, and the failure reads as 'the policy does not exist', pointing the user at a nonexistent account problem instead of at a missing catalog entry.

Fix: the IAM managed-policy catalog/state that backs the attach path (the AWS-managed-policy seed data consulted by the AttachRolePolicy handler and its sibling AttachUserPolicy/AttachGroupPolicy and the CloudFormation AWS::IAM::Role ManagedPolicyArns path). AWSIoTFullAccess must be present as an attachable AWS-managed policy so the attach answers 200 and the attachment is then visible to ListAttachedRolePolicies/ListEntitiesForPolicy. Related open issues report the SAME catalog gap for different published ARNs and do NOT cover this one: 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md and 20261130T131047Z-cloudformation-customer-profiles-ecs-iot-iam-attachrolepolicy-answers-404-nosuchentity-for-the-published.md (AWSCloudFormationReadOnlyAccess), 20261130T123411Z-iam-3-causes-attachuserpolicy-refuses-the-published-iamuserchangepassword.md (IAMUserChangePassword), 20261130T123441Z-backup-kms-s3-the-cloudformation-backup-estate-rolls.md (Backup policies), 20261130T194213Z-sagemaker-4-net-new-causes-cloudformation-deployed-sagemaker.md (AmazonSageMakerFullAccess). The durable fix is for the catalog to carry the published AWS-managed policy set rather than ARN-by-ARN additions.

Traces: iotdeviceadvisor.mqtt-connect-native-protocol-round-trip (errored on the AttachRolePolicy setup call).

## Evidence
Check: iotdeviceadvisor.mqtt-connect-native-protocol-round-trip — verdict [error].

Replay output (tail):
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
  botocore.errorfactory.NoSuchEntityException: An error occurred (NoSuchEntity) when calling the AttachRolePolicy operation: Policy arn:aws:iam::aws:policy/AWSIoTFullAccess does not exist or is not attachable.

Expected (AWS): HTTP 200, empty AttachRolePolicyResult, no error; arn:aws:iam::aws:policy/AWSIoTFullAccess subsequently listed by ListAttachedRolePolicies for the role.
Actual (emulator): HTTP 404, Error.Code 'NoSuchEntity', Error.Message 'Policy arn:aws:iam::aws:policy/AWSIoTFullAccess does not exist or is not attachable.' (fixed text 'Policy <PolicyArn> does not exist or is not attachable.'; the ARN is the request's PolicyArn).

Consequence: the check aborts in setup, so GetEndpoint, StartSuiteRun and the MQTT/TLS CONNECT with the device certificate are never exercised and the MQTT_Connect PASS verdict is never observable.

Smithy citation: AttachRolePolicy output Unit; errors NoSuchEntity (404) / PolicyNotAttachable (400) — neither applies to a published, customer-attachable AWS-managed policy.

## Steps to Reproduce
1. Boot the emulator.
2. iam.create_role(RoleName=<any valid role name>, AssumeRolePolicyDocument=<trust policy for iotdeviceadvisor.amazonaws.com>) -> 200.
3. iam.attach_role_policy(RoleName=<that role>, PolicyArn='arn:aws:iam::aws:policy/AWSIoTFullAccess').
   Expected: HTTP 200, empty result; then iam.list_attached_role_policies(RoleName=<that role>) includes AWSIoTFullAccess.
   Actual: HTTP 404 NoSuchEntity 'Policy arn:aws:iam::aws:policy/AWSIoTFullAccess does not exist or is not attachable.'
4. Re-replay the behavioral check iotdeviceadvisor.mqtt-connect-native-protocol-round-trip to confirm the fix: it must get past setup and reach the GetEndpoint / StartSuiteRun / MQTT CONNECT phase.
