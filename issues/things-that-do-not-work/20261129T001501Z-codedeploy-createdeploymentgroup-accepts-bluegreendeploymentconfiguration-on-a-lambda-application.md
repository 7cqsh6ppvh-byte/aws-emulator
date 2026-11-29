Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codedeploy.deployment-group-blue-green-config-without-blue-green-style-rejected
Issue-Shape-Id: com.amazonaws.codedeploy#CodeDeploy_20141006
Issue-Key: codedeploy.deployment-group-blue-green-config-without-blue-green-style-rejected|_error#33|AssertionError|raise AssertionError(f"expected a rejection, but the call SUCCEEDED and returned {result!r}")
Issue-Commit: 8cd7dcb3a4a933919f478dd0b8620d9cf62a2d7e

# CodeDeploy CreateDeploymentGroup accepts blueGreenDeploymentConfiguration on a Lambda application instead of raising InvalidBlueGreenDeploymentConfigurationException

> _Note: this issue was identified against the code base at commit `8cd7dcb3a4a933919f478dd0b8620d9cf62a2d7e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDeploymentGroup

## Description
Cause 1 of 1: CreateDeploymentGroup does not gate blueGreenDeploymentConfiguration on the application's compute platform, so a Lambda deployment group that carries the struct is created instead of refused.

AWS: CodeDeploy scopes blueGreenDeploymentConfiguration by COMPUTE PLATFORM, not by deploymentStyle. For an application whose computePlatform is Lambda, CreateDeploymentGroup refuses any request that carries blueGreenDeploymentConfiguration — under BOTH deploymentStyles (BLUE_GREEN/WITH_TRAFFIC_CONTROL and IN_PLACE/WITHOUT_TRAFFIC_CONTROL) — with HTTP 400, error code InvalidBlueGreenDeploymentConfigurationException and the message "For Lambda deployment group, blueGreenDeploymentConfiguration can not be specified". That message is entirely fixed text for this error class: it has no variable parts taken from the request or state (it names the platform class, not the group, application or style). Smithy (com-amazonaws-codedeploy-codedeploy-20141006): CreateDeploymentGroup input members blueGreenDeploymentConfiguration -> BlueGreenDeploymentConfiguration and deploymentStyle -> DeploymentStyle; modeled error InvalidBlueGreenDeploymentConfigurationException, errorKind client, httpError 400. The model does not encode the platform-conditional rule itself, so the status/code/message above are recorded behavior plus the modeled error shape.
Because the call is refused, the refusal has no effect on state: the group does not appear in ListDeploymentGroups for that application, and GetDeploymentGroup for its name answers DeploymentGroupDoesNotExistException with the message "No Deployment Group found for name: <deploymentGroupName>" (fixed text "No Deployment Group found for name: " plus the requested name from the request). The same application WITHOUT the struct is accepted, and GetDeploymentGroup on that accepted Lambda group returns deploymentGroupInfo with NO blueGreenDeploymentConfiguration member at all — the service never synthesises one for a Lambda group.

Emulator: the request is accepted. CreateDeploymentGroup against a Lambda-platform application with blueGreenDeploymentConfiguration = {terminateBlueInstancesOnDeploymentSuccess:{action:KEEP_ALIVE}, deploymentReadyOption:{actionOnTimeout:CONTINUE_DEPLOYMENT}, greenFleetProvisioningOption:{action:DISCOVER_EXISTING}} returned HTTP 200 with a body carrying only deploymentGroupId, so the check's helper reported "expected a rejection, but the call SUCCEEDED and returned {'deploymentGroupId': ..., 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}". No error code and no message were emitted. Related validation on the same operation DOES fire in the emulator — the BLUE_GREEN + WITHOUT_TRAFFIC_CONTROL pairing is correctly refused with InvalidDeploymentStyleException / "BLUE_GREEN deployment type not supported with WITHOUT_TRAFFIC_CONTROL option", and an over-32-character target group name is correctly refused — so what is missing is specifically the compute-platform-scoped gate on blueGreenDeploymentConfiguration, not deployment-group validation in general.

Why: a client gets a Lambda deployment group that real CodeDeploy would never let it create, holding a blue/green configuration that is meaningless for the Lambda platform. Infrastructure code and tests that assert the guardrail (expecting InvalidBlueGreenDeploymentConfigurationException and branching on it, e.g. stripping the struct for Lambda targets) take the success path instead and never exercise their error handling; CDK/CloudFormation-style templates with an invalid Lambda configuration validate clean against the emulator and then fail only against real AWS. Downstream reads are also polluted: the group is listed by ListDeploymentGroups and its stored blueGreenDeploymentConfiguration is echoed back from GetDeploymentGroup, a shape real AWS never returns for a Lambda group.

Fix: belongs in the CreateDeploymentGroup handler's input validation for the codedeploy service — the validation must look up the parent application's computePlatform and, when it is Lambda, reject any request in which blueGreenDeploymentConfiguration is present, independently of deploymentStyle, with the 400 InvalidBlueGreenDeploymentConfigurationException and its fixed message, before any state mutation (so no deployment group is inserted and nothing becomes visible to ListDeploymentGroups/GetDeploymentGroup).

Traces: codedeploy.deployment-group-blue-green-config-without-blue-green-style-rejected (the Lambda loop, which asserts the refusal under both deploymentStyles).

No existing open issue covers this: the open codedeploy issues concern Lambda deployment alias shifting, appspec-content errorInformation text, BatchGetDeploymentGroups errorMessage, and GetDeploymentGroup bakeTime/managedHookConfig — none of them is the platform gate on blueGreenDeploymentConfiguration at create time.

## Evidence
Check: codedeploy.deployment-group-blue-green-config-without-blue-green-style-rejected (mismatch)

Request (after CreateApplication with computePlatform=Lambda):
  CreateDeploymentGroup{
    applicationName=<lambda application>,
    deploymentGroupName=<unique name>,
    deploymentConfigName="CodeDeployDefault.LambdaAllAtOnce",
    serviceRoleArn=<codedeploy service role>,
    deploymentStyle={deploymentType: BLUE_GREEN, deploymentOption: WITH_TRAFFIC_CONTROL}
      and, in a second iteration, {deploymentType: IN_PLACE, deploymentOption: WITHOUT_TRAFFIC_CONTROL},
    blueGreenDeploymentConfiguration={
      terminateBlueInstancesOnDeploymentSuccess:{action: KEEP_ALIVE},
      deploymentReadyOption:{actionOnTimeout: CONTINUE_DEPLOYMENT},
      greenFleetProvisioningOption:{action: DISCOVER_EXISTING}}}

Expected (AWS): HTTP 400, Error.Code = "InvalidBlueGreenDeploymentConfigurationException",
  Error.Message = "For Lambda deployment group, blueGreenDeploymentConfiguration can not be specified"
  (fixed text in full; no request- or state-derived parts), for BOTH styles; and afterwards
  ListDeploymentGroups unchanged and GetDeploymentGroup(<name>) -> "DeploymentGroupDoesNotExistException",
  message "No Deployment Group found for name: <deploymentGroupName>".

Actual (emulator): HTTP 200 with body {"deploymentGroupId": "<uuid>"} and no error at all. Replay output:
  AssertionError: expected a rejection, but the call SUCCEEDED and returned
  {'deploymentGroupId': '1a1d8412-65ab-04d2-deb9-9fc1b6c83e6d', 'ResponseMetadata': {'HTTPStatusCode': 200,
   'HTTPHeaders': {'content-type': 'application/x-amz-json-1.1', 'content-length': '60', ...}, 'RetryAttempts': 0}}
  (the deploymentGroupId value is per-run and not part of the requirement.)

Controls in the same check that PASS, isolating the cause: Server-platform application + BLUE_GREEN/WITH_TRAFFIC_CONTROL + the same struct is accepted; Server + IN_PLACE + the same struct is accepted and stored; BLUE_GREEN + WITHOUT_TRAFFIC_CONTROL is refused with InvalidDeploymentStyleException / "BLUE_GREEN deployment type not supported with WITHOUT_TRAFFIC_CONTROL option"; a 33-character targetGroupInfoList name is refused with InvalidLoadBalancerInfoException.

Smithy citation: CreateDeploymentGroup declares error InvalidBlueGreenDeploymentConfigurationException (errorKind client, httpError 400) and input member blueGreenDeploymentConfiguration -> BlueGreenDeploymentConfiguration.

## Steps to Reproduce
1. codedeploy.CreateApplication(applicationName=<app>, computePlatform="Lambda").
2. Create an IAM role assumable by codedeploy.amazonaws.com and take its ARN as <roleArn>.
3. codedeploy.CreateDeploymentGroup(applicationName=<app>, deploymentGroupName=<dg>, deploymentConfigName="CodeDeployDefault.LambdaAllAtOnce", serviceRoleArn=<roleArn>, deploymentStyle={deploymentType:"BLUE_GREEN", deploymentOption:"WITH_TRAFFIC_CONTROL"}, blueGreenDeploymentConfiguration={terminateBlueInstancesOnDeploymentSuccess:{action:"KEEP_ALIVE"}, deploymentReadyOption:{actionOnTimeout:"CONTINUE_DEPLOYMENT"}, greenFleetProvisioningOption:{action:"DISCOVER_EXISTING"}}).
   Observe HTTP 200 with a deploymentGroupId; AWS answers HTTP 400 InvalidBlueGreenDeploymentConfigurationException with message "For Lambda deployment group, blueGreenDeploymentConfiguration can not be specified".
4. Repeat step 3 with deploymentStyle={deploymentType:"IN_PLACE", deploymentOption:"WITHOUT_TRAFFIC_CONTROL"} and a fresh deploymentGroupName: the refusal is platform-scoped, so AWS refuses this one identically.
5. codedeploy.ListDeploymentGroups(applicationName=<app>) — the emulator lists the group that should not exist; AWS lists none. codedeploy.GetDeploymentGroup(applicationName=<app>, deploymentGroupName=<dg>) — the emulator returns deploymentGroupInfo; AWS raises DeploymentGroupDoesNotExistException "No Deployment Group found for name: <dg>".
6. Control: repeat step 3 against a computePlatform="Server" application — that call IS accepted by AWS, confirming the gate is on the compute platform and not on deploymentStyle.
