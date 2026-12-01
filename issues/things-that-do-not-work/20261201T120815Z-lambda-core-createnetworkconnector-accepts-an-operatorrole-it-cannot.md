Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda-core.create-rejected-with-unusable-operator-role
Issue-Shape-Id: com.amazonaws.lambdacore#LambdaCoreApiService
Issue-Key: lambda-core.create-rejected-with-unusable-operator-role|_error#14|AssertionError|raise AssertionError("the call unexpectedly SUCCEEDED; real AWS rejects it")
Issue-Commit: 50d4a8f7f407865327219e187fffb967261fb574

# lambda-core: CreateNetworkConnector accepts an OperatorRole it cannot assume (and one with no EC2 permissions) instead of refusing with InvalidParameterValueException

> _Note: this issue was identified against the code base at commit `50d4a8f7f407865327219e187fffb967261fb574`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateNetworkConnector

## Description
One net-new root cause.

Cause 1 of 1: CreateNetworkConnector performs no usability check on the OperatorRole it is handed, so a role Lambda cannot assume — and a role it can assume but which carries no EC2 network-interface permissions — are both accepted and a connector is created. Failing check: lambda-core.create-rejected-with-unusable-operator-role.

AWS: CreateNetworkConnector (POST /2026-04-04/network-connectors, success 202) models OperatorRole as "The ARN of the IAM role that Lambda assumes to manage elastic network interfaces in your VPC. This role must have permissions for ec2:CreateNetworkInterface, ec2:DeleteNetworkInterface, and related describe operations." (Smithy: CreateNetworkConnectorRequest.OperatorRole, target NetworkConnectorRoleArn, @length 0-10000, @pattern ^arn:(aws[a-zA-Z-]*)?:iam::\d{12}:role/?[...]+$). Its modeled client errors include InvalidParameterValueException (HTTP 400, "One of the parameters in the request is not valid. Check the error message for details about which parameter failed validation."). Recorded behavior: AWS validates the role at create time and refuses before any connector exists, with HTTP 400, Error.Code "InvalidParameterValueException", and one of two fixed messages — for a role whose trust policy does not allow lambda.amazonaws.com to sts:AssumeRole: "The service is unable to assume the provided NetworkConnectorOperatorRole. Please verify the trust policy on the role."; for an assumable role that lacks the EC2 permissions: "Encountered unauthorized operation while calling EC2 due to invalid ConnectorOperatorRole permissions". Both messages are entirely fixed text — they interpolate nothing from the request or from state (no role name, ARN or id appears in them). AWS also leaves nothing behind: ListNetworkConnectors shows no connector for the refused Name. A usable role (trusts lambda.amazonaws.com and has AWSLambdaVPCAccessExecutionRole attached) is accepted and the connector is returned State=PENDING, later reaching ACTIVE.

Emulator: the create with an OperatorRole whose trust policy names only states.amazonaws.com (no lambda.amazonaws.com principal) returns success instead of an error — the check's refusal helper raised "AssertionError: the call unexpectedly SUCCEEDED; real AWS rejects it" on the first negative case, so no HTTP status or error code was produced at all where AWS produces 400 / InvalidParameterValueException. Because the first negative case short-circuits the check, the second negative class (assumable role with no EC2 permissions, expected message "Encountered unauthorized operation while calling EC2 due to invalid ConnectorOperatorRole permissions") is unverified but comes from the same absent validation: the handler never resolves the referenced IAM role, never evaluates its trust policy against the lambda.amazonaws.com service principal, and never checks its attached permissions before provisioning.

Why: a client that relies on AWS refusing a misconfigured operator role sees the opposite. Negative-path tests and IaC pre-flight checks that assert InvalidParameterValueException pass against AWS and fail against the emulator; conversely an operator-role misconfiguration is silently "deployed" here, producing a connector resource (consuming the account's connector namespace and name uniqueness, and later ACTIVE) that could never exist in AWS, so code written against the emulator ships without the role trust/permission handling AWS forces it to have.

Fix: the CreateNetworkConnector handler's input validation for the lambda-core service — add the OperatorRole usability gate that runs before any connector state is created: resolve the role ARN, reject with InvalidParameterValueException/400 and the "unable to assume ... verify the trust policy" message when its trust policy does not permit sts:AssumeRole by lambda.amazonaws.com, and reject with the same code and the "Encountered unauthorized operation while calling EC2 due to invalid ConnectorOperatorRole permissions" message when the assumable role lacks the ec2:CreateNetworkInterface / ec2:DeleteNetworkInterface / describe permissions. Neither refusal may persist a connector, so the check must precede the state insert (the check additionally asserts ListNetworkConnectors shows no connector for that Name afterwards).

Related but not covering this: open issue 20261127T173710Z-iam-lambda-lambda-createcapacityprovider-accepts-an-operator-role-without-the.md reports the analogous gap in service "lambda" for CreateCapacityProvider; it does not carry this operation or this service.

Traces: lambda-core.create-rejected-with-unusable-operator-role (verdict mismatch).

## Evidence
Check lambda-core.create-rejected-with-unusable-operator-role (verdict: mismatch).

Expected (real AWS, per the recording the check encodes):
  CreateNetworkConnector(Name=<label>, Configuration={VpcEgressConfiguration:{SubnetIds:[<subnet>],SecurityGroupIds:[<sg>],NetworkProtocol:"IPv4",AssociatedComputeResourceTypes:["MicroVm"]}}, OperatorRole=<role trusting states.amazonaws.com only>)
  -> HTTP 400, Error.Code = "InvalidParameterValueException",
     Error.Message = "The service is unable to assume the provided NetworkConnectorOperatorRole. Please verify the trust policy on the role." (fixed text; no request/state values interpolated)
  and, for an assumable role with no EC2 permissions, the same code with
     Error.Message = "Encountered unauthorized operation while calling EC2 due to invalid ConnectorOperatorRole permissions" (fixed text)
  and ListNetworkConnectors returns no connector with that Name.
  A usable role is accepted: State="PENDING", later "ACTIVE", with OperatorRole echoed back.

Actual (emulator):
  The same CreateNetworkConnector call with the unassumable OperatorRole returned a success response; no ClientError was raised, so there was no 400 and no Error.Code.
  Replay output:
    File "check_lambda_core_create_rejected_with_unusable_operator_role.py", line 230, in run
      code, message = _error(
    File "check_lambda_core_create_rejected_with_unusable_operator_role.py", line 60, in _error
      raise AssertionError("the call unexpectedly SUCCEEDED; real AWS rejects it")
    AssertionError: the call unexpectedly SUCCEEDED; real AWS rejects it

Model citations: Smithy CreateNetworkConnector errors include InvalidParameterValueException (errorKind client, httpError 400); CreateNetworkConnectorRequest.OperatorRole documentation states the role is assumed by Lambda and must have ec2:CreateNetworkInterface / ec2:DeleteNetworkInterface and related describe permissions.

## Steps to Reproduce
1. ec2: CreateVpc (10.94.0.0/16), CreateSubnet in an available availability zone (10.94.1.0/24), CreateSecurityGroup in that VPC.
2. iam: CreateRole "<label>-t" with an AssumeRolePolicyDocument whose only statement allows sts:AssumeRole for Principal Service "states.amazonaws.com" (i.e. it does NOT trust lambda.amazonaws.com); attach no policies.
3. lambda-core: CreateNetworkConnector(Name="<label>", Configuration={"VpcEgressConfiguration":{"SubnetIds":[<subnet>],"SecurityGroupIds":[<sg>],"NetworkProtocol":"IPv4","AssociatedComputeResourceTypes":["MicroVm"]}}, OperatorRole=<arn of "<label>-t">).
   Expected: HTTP 400 InvalidParameterValueException, message "The service is unable to assume the provided NetworkConnectorOperatorRole. Please verify the trust policy on the role."
   Observed: the call succeeds and a connector is created.
4. lambda-core: ListNetworkConnectors — AWS shows no connector named "<label>"; the emulator leaves the one it created behind.
5. Second negative class: iam CreateRole "<label>-p" trusting lambda.amazonaws.com with NO attached policy, then the same CreateNetworkConnector with OperatorRole=<arn of "<label>-p">.
   Expected: HTTP 400 InvalidParameterValueException, message "Encountered unauthorized operation while calling EC2 due to invalid ConnectorOperatorRole permissions".
6. Positive control: iam CreateRole "<label>-g" trusting lambda.amazonaws.com with arn:aws:iam::aws:policy/service-role/AWSLambdaVPCAccessExecutionRole attached, then the same CreateNetworkConnector — expected accepted with State "PENDING" and reaching "ACTIVE", OperatorRole echoed.

Replay: run the behavioral check lambda-core.create-rejected-with-unusable-operator-role.
