Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control__cloudformation.deploy-dataset-cfn-behaves bedrock-agentcore-control__cloudformation.deploy-dataset-missing-turns-field-rejected bedrock-agentcore-control__cloudformation.deploy-oauth2-credential-provider-cfn-provisions-and-tombstones bedrock-agentcore-control__cloudformation.deploy-runtime-endpoint-cfn-behaves bedrock-agentcore-control__cloudformation.deploy-consent-portal-cfn-provisions-and-tombstones bedrock-agentcore-control__cloudformation.deploy-online-evaluation-config-cfn-behaves bedrock-agentcore-control__cloudformation.deploy-gateway-rate-limit-rule-and-resource-policy-cfn-provisions-and-tombstones
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-dataset-cfn-behaves|run#9|AssertionError|assert _datasets(control, name) == [(dataset_id, out["DatasetArn"])], (
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-dataset-missing-turns-field-rejected|run#9|AssertionError|assert _datasets(control, good_name) == [(out["DatasetId"], out["DatasetArn"])], (
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-oauth2-credential-provider-cfn-provisions-and-tombstones|run#10|AssertionError|assert listed == [out["ProviderArn"]], (
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-runtime-endpoint-cfn-behaves|run#26|AssertionError|assert got == want, f"endpoint reads {got!r}, expected {want!r}"
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-consent-portal-cfn-provisions-and-tombstones|run#8|AssertionError|assert status == "CREATE_COMPLETE", (
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-online-evaluation-config-cfn-behaves|run#9|AssertionError|assert status == "CREATE_COMPLETE", (
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-gateway-rate-limit-rule-and-resource-policy-cfn-provisions-and-tombstones|stack_outputs#8|KeyError|return {o["OutputKey"]: o["OutputValue"] for o in stack.get("Outputs", [])}
Issue-Commit: 44f7ffa109b2305cc9c7f7b6dc3f3e98b6a0a525

# bedrock-agentcore-control + cloudformation: 7 net-new causes — AgentCore CFN resource types publish the wrong Ref/GetAtt physical identity (Dataset, OAuth2CredentialProvider, RuntimeEndpoint), ConsentPortal and OnlineEvaluationConfig roll their stacks back, an Outputs entry carries no OutputValue, and the OAuth2 provider ARN uses the wrong service namespace

> _Note: this issue was identified against the code base at commit `44f7ffa109b2305cc9c7f7b6dc3f3e98b6a0a525`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Seven distinct defects in the CloudFormation provisioning of AWS::BedrockAgentCore::* resource types. All seven are grounded in failing behavioral checks listed by the suite under '### bedrock-agentcore-control__cloudformation'. No open issue carries any of them; the closest open issues are 20261129T203045Z-cloudformation-ec2-5-net-new-causes-createstack-refuses (which bundles an 'Outputs omit OutputValue' cause for AWS::EC2::* only) and 20261202T020054Z-cloudformation-describestacks-omits-the-stack-outputs-member-entirely-for (which is about the whole Outputs member being absent, not an entry without a value) — neither covers Cause 6 below, and neither names AgentCore.

Cause 1 of 7: Ref / Fn::GetAtt DatasetId of AWS::BedrockAgentCore::Dataset do not name the dataset AgentCore itself reports.
AWS: recorded behavior only for the CFN resource schema. Smithy (bedrock-agentcore-control) CreateDataset output: datasetArn @pattern ^arn:aws(-[a-z]+)*:bedrock-agentcore:[a-z0-9-]+:[0-9]{12}:dataset/[a-zA-Z0-9_-]{1,110}$ and datasetId @pattern ^[a-zA-Z0-9_-]{1,110}$; ListDatasets reports the same pair. The recording shows a stack whose outputs are DatasetArn = {"Ref": "Dataset"} and DatasetId = {"Fn::GetAtt": ["Dataset","DatasetId"]}, and the recorded run has (ListDatasets datasetId, ListDatasets datasetArn) == (GetAtt DatasetId, Ref) — i.e. the resource's Ref/physical id is the dataset ARN and the DatasetId attribute is the dataset id.
Emulator: for a CREATE_COMPLETE dataset stack, the (datasetId, datasetArn) pair ListDatasets reports for the templated DatasetName — of the general form (<name>-<10-char suffix>, arn:<partition>:bedrock-agentcore:<region>:<account>:dataset/<name>-<10-char suffix>) — is not equal to (GetAtt DatasetId, Ref), so the assertion comparing them fails on both the happy-path check and the positive control of the rejection check.
Why: a client that wires {"Ref": "Dataset"} (or the DatasetId attribute) into another resource or into a GetDataset/ListDatasetExamples call addresses a dataset identifier AgentCore does not know, so every downstream reference breaks even though the stack reports success.
Fix: the AWS::BedrockAgentCore::Dataset resource provider in the CloudFormation service's resource registry — its primary-identifier (Ref) and its DatasetId read-only attribute must be taken from the CreateDataset response (datasetArn and datasetId respectively).
Traces: bedrock-agentcore-control__cloudformation.deploy-dataset-cfn-behaves, bedrock-agentcore-control__cloudformation.deploy-dataset-missing-turns-field-rejected.

Cause 2 of 7: Ref of AWS::BedrockAgentCore::OAuth2CredentialProvider resolves to the provider NAME instead of its credentialProviderArn.
AWS: recorded behavior only for the CFN schema; the recording's stack declares ProviderArn = {"Ref": "Oauth2Provider"} and ProviderArnAtt = GetAtt CredentialProviderArn and expects ListOauth2CredentialProviders' credentialProviderArn, GetOauth2CredentialProvider's credentialProviderArn, the Ref and the GetAtt all to be the same ARN. Smithy: CreateOauth2CredentialProvider output credentialProviderArn is @required and is the resource's identity.
Emulator: the Ref resolves to the bare provider name (recorded run: Ref '<providerName>') while ListOauth2CredentialProviders returns the provider's ARN, so Ref != credentialProviderArn.
Why: any template that passes {"Ref": "<provider>"} where an ARN is required (for example an AgentCore IdpConfig.CredentialProviderArn, or an IAM policy Resource) receives a name, and the consuming call is refused or silently mis-targeted.
Fix: the AWS::BedrockAgentCore::OAuth2CredentialProvider resource provider in the CloudFormation service's resource registry — publish credentialProviderArn as the resource's physical id / Ref.
Traces: bedrock-agentcore-control__cloudformation.deploy-oauth2-credential-provider-cfn-provisions-and-tombstones.

Cause 3 of 7: the minted OAuth2 credential-provider ARN uses the bedrock-agentcore service namespace instead of acps.
AWS: Smithy: CreateOauth2CredentialProvider.credentialProviderArn @pattern ^arn:(aws|aws-us-gov):acps:[A-Za-z0-9-]{1,64}:[0-9]{12}:token-vault/[a-zA-Z0-9-.]+/oauth2credentialprovider/[a-zA-Z0-9-.]+$ — the service namespace of the ARN is 'acps'.
Emulator: ListOauth2CredentialProviders returns ARNs of the form arn:<partition>:bedrock-agentcore:<region>:<account>:token-vault/default/oauth2credentialprovider/<name>, which cannot match the modelled pattern.
Why: a client that parses the ARN (or re-uses it in an IAM policy or an ARN-validating API) sees the wrong service namespace, so ARN-based routing and authorization checks built on the documented shape fail.
Fix: the ARN minting for the credential-provider resource in the bedrock-agentcore-control CreateOauth2CredentialProvider handler/state (the same value is echoed by Get/ListOauth2CredentialProviders).
Traces: bedrock-agentcore-control__cloudformation.deploy-oauth2-credential-provider-cfn-provisions-and-tombstones.

Cause 4 of 7: Ref and Fn::GetAtt Id of AWS::BedrockAgentCore::RuntimeEndpoint are a composite '<runtimeId>|<endpointName>' instead of the endpoint ARN and endpoint id.
AWS: recorded behavior only for the CFN schema; the recording's stack declares EndpointArn = {"Ref": "Endpoint"} and EndpointId = GetAtt Id and expects them to equal GetAgentRuntimeEndpoint's agentRuntimeEndpointArn and id respectively.
Emulator: GetAgentRuntimeEndpoint reports (name, agentRuntimeEndpointArn = arn:<partition>:bedrock-agentcore:<region>:<account>:runtime/<runtimeId>/runtime-endpoint/<endpointName>, id = <endpointName>-<10-char suffix>), while both stack outputs carry the single composite string '<runtimeId>|<endpointName>' — so neither the ARN output nor the Id output names anything AgentCore returns.
Why: a template that exports the endpoint ARN for an invoking client, or feeds GetAtt Id into another resource, hands out a CloudFormation-internal composite key; every AgentCore call made with it is refused.
Fix: the AWS::BedrockAgentCore::RuntimeEndpoint resource provider in the CloudFormation service's resource registry — Ref must be the endpoint ARN and the Id attribute the endpoint id from the create/read response, not the internal composite physical id.
Traces: bedrock-agentcore-control__cloudformation.deploy-runtime-endpoint-cfn-behaves.

Cause 5 of 7: AWS::BedrockAgentCore::ConsentPortal always ends CREATE_FAILED, rolling the whole stack back.
AWS: recorded behavior only — the recorded stack (Cognito user pool + client, two IAM roles, a Gateway, an OAuth2CredentialProvider, then a ConsentPortal whose IdpConfig.CredentialProviderArn is !Ref Oauth2Provider and whose Sources name !Ref Gateway) reaches CREATE_COMPLETE and the portal reads back through AgentCore.
Emulator: every other resource reaches CREATE_COMPLETE and the ConsentPortal row goes CREATE_FAILED, after which the stack settles ROLLBACK_COMPLETE (recorded event sequence ends ('ConsentPortal','CREATE_FAILED'), ('ConsentPortal','DELETE_COMPLETE'), … , stack 'ROLLBACK_COMPLETE').
Why: the whole consent-portal estate is undeployable — a client gets a rolled-back stack and no portal, for a template AWS accepts.
Fix: the AWS::BedrockAgentCore::ConsentPortal resource provider in the CloudFormation service's resource registry (create path). Hypothesis: the failure is downstream of Cause 2 — IdpConfig.CredentialProviderArn receives the provider NAME from !Ref and the create is refused for a malformed ARN; the CREATE_FAILED row's ResourceStatusReason should be inspected first, and this cause closed only once the portal reaches CREATE_COMPLETE.
Traces: bedrock-agentcore-control__cloudformation.deploy-consent-portal-cfn-provisions-and-tombstones.

Cause 6 of 7: AWS::BedrockAgentCore::OnlineEvaluationConfig always ends CREATE_FAILED, rolling the whole stack back.
AWS: recorded behavior only — the recorded stack (a CloudWatch log group, an execution role, then an OnlineEvaluationConfig with DataSourceConfig.CloudWatchLogs, Rule.SamplingConfig.SamplingPercentage and one Builtin evaluator) reaches CREATE_COMPLETE, and the config reads back ACTIVE through GetOnlineEvaluationConfig.
Emulator: ('LogGroup','CREATE_COMPLETE'), ('ExecRole','CREATE_COMPLETE'), ('Config','CREATE_FAILED'), then rollback to stack 'ROLLBACK_COMPLETE'.
Why: online-evaluation configurations cannot be provisioned by CloudFormation at all; the client's stack is destroyed instead of created.
Fix: the AWS::BedrockAgentCore::OnlineEvaluationConfig resource provider in the CloudFormation service's resource registry (create path, including the DataSourceConfig/Rule/Evaluators property mapping onto CreateOnlineEvaluationConfig).
Traces: bedrock-agentcore-control__cloudformation.deploy-online-evaluation-config-cfn-behaves.

Cause 7 of 7: DescribeStacks returns an Outputs entry with no OutputValue member for a settled CREATE_COMPLETE stack.
AWS: an Output of a stack that has reached CREATE_COMPLETE is always reported as a complete entry — OutputKey together with its resolved OutputValue; a declared output never appears valueless. (Smithy cloudformation: Output.OutputKey/OutputValue; the recording resolves every declared output of this stack.)
Emulator: for the gateway + rate-limit + rule + resource-policy stack (outputs include Ref of AWS::BedrockAgentCore::GatewayRateLimit, GetAtt Status, Ref/GetAtt RuleId/GetAtt GatewayArn of AWS::BedrockAgentCore::GatewayRule and Ref of AWS::BedrockAgentCore::ResourcePolicy), at least one Outputs entry carries only OutputKey, so building {OutputKey: OutputValue} raises KeyError: 'OutputValue'.
Why: every SDK/CLI consumer of DescribeStacks indexes an output by key and reads its value; a valueless entry makes the stack's contract unreadable and crashes ordinary client code rather than returning the identifier.
Fix: the CloudFormation output-resolution path (stack output materialization/serializer) — an output whose Ref/GetAtt cannot be resolved must not be emitted as a partial entry; resolve the AgentCore children's Ref/GetAtt values so the output carries a value.
Traces: bedrock-agentcore-control__cloudformation.deploy-gateway-rate-limit-rule-and-resource-policy-cfn-provisions-and-tombstones.

## Evidence
Cause 1: AssertionError: datasets named 'sim2realCfnDataset<suffix>': [('sim2realCfnDataset<suffix>-<id>', 'arn:aws:bedrock-agentcore:us-west-2:<account>:dataset/sim2realCfnDataset<suffix>-<id>')] — expected that pair to equal (GetAtt DatasetId, Ref). Same assertion on the positive control of the rejection check: AssertionError: control datasets [('sim2realCfnGoodDataset<suffix>-<id>', 'arn:...:dataset/sim2realCfnGoodDataset<suffix>-<id>')].
Cause 2: AssertionError: ListOauth2CredentialProviders by name '<provider>': ['arn:aws:bedrock-agentcore:us-west-2:<account>:token-vault/default/oauth2credentialprovider/<provider>']; Ref '<provider>' — expected Ref == credentialProviderArn.
Cause 3: same output — the ARN's service namespace is 'bedrock-agentcore'; Smithy requires ^arn:(aws|aws-us-gov):acps:...:token-vault/<vault>/oauth2credentialprovider/<name>$.
Cause 4: AssertionError: endpoint reads ('<endpointName>', 'arn:aws:bedrock-agentcore:us-west-2:<account>:runtime/<runtimeId>/runtime-endpoint/<endpointName>', '<endpointName>-<suffix>', 'arn:...:runtime/<runtimeId>'), expected ('<endpointName>', '<runtimeId>|<endpointName>', '<runtimeId>|<endpointName>', 'arn:...:runtime/<runtimeId>') — the expected 2nd/3rd elements are the stack's own EndpointArn/EndpointId outputs, i.e. the emulator published the composite there.
Cause 5: AssertionError: stack ended 'ROLLBACK_COMPLETE': [('UserPool','CREATE_COMPLETE'), ('ExecRole','CREATE_COMPLETE'), ('GatewayRole','CREATE_COMPLETE'), ('UserPoolClient','CREATE_COMPLETE'), ('Oauth2Provider','CREATE_COMPLETE'), ('Gateway','CREATE_COMPLETE'), ('ConsentPortal','CREATE_FAILED'), ('ConsentPortal','DELETE_COMPLETE'), …, ('<stack>','ROLLBACK_COMPLETE')]; expected CREATE_COMPLETE.
Cause 6: AssertionError: stack ended 'ROLLBACK_COMPLETE': [('LogGroup','CREATE_COMPLETE'), ('ExecRole','CREATE_COMPLETE'), ('Config','CREATE_FAILED'), ('Config','DELETE_COMPLETE'), ('ExecRole','DELETE_COMPLETE'), ('LogGroup','DELETE_COMPLETE'), ('<stack>','ROLLBACK_COMPLETE')]; expected CREATE_COMPLETE.
Cause 7: KeyError: 'OutputValue' raised by {o["OutputKey"]: o["OutputValue"] for o in stack.get("Outputs", [])} over DescribeStacks(StackName=<stackId>)["Stacks"][0], on a stack the same check had already observed as CREATE_COMPLETE.

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite; the seven causes are the failing checks listed in trace_ids under '### bedrock-agentcore-control__cloudformation'.
2. Cause 1: CreateStack with one AWS::BedrockAgentCore::Dataset (DatasetName, SchemaType AGENTCORE_EVALUATION_PREDEFINED_V1, Source.InlineExamples with one example carrying turns) and Outputs {Ref Dataset, GetAtt Dataset.DatasetId}; wait CREATE_COMPLETE, then compare DescribeStacks outputs with the (datasetId, datasetArn) ListDatasets reports for that DatasetName.
3. Cause 2/3: CreateStack with AWS::BedrockAgentCore::OAuth2CredentialProvider (CredentialProviderVendor CustomOauth2) and Outputs {Ref, GetAtt CredentialProviderArn}; compare both with ListOauth2CredentialProviders/GetOauth2CredentialProvider credentialProviderArn, and check that ARN against the modelled acps pattern.
4. Cause 4: CreateStack with AWS::BedrockAgentCore::Runtime + AWS::BedrockAgentCore::RuntimeEndpoint and Outputs {Ref Endpoint, GetAtt Endpoint.Id}; poll GetAgentRuntimeEndpoint until READY and compare agentRuntimeEndpointArn/id with those outputs.
5. Cause 5: CreateStack the consent-portal estate (Cognito user pool + client, exec and gateway roles, Gateway with CUSTOM_JWT authorizer, OAuth2CredentialProvider, ConsentPortal with IdpConfig.CredentialProviderArn !Ref Oauth2Provider and Sources [{Type: agentcore-gateway, Identifier: !Ref Gateway}]) and read DescribeStackEvents.
6. Cause 6: CreateStack a log group + execution role + AWS::BedrockAgentCore::OnlineEvaluationConfig (CloudWatchLogs data source, SamplingPercentage 100, Evaluators [Builtin.Helpfulness]) with CAPABILITY_IAM and read DescribeStackEvents.
7. Cause 7: CreateStack the gateway + GatewayTarget + GatewayRateLimit + GatewayRule + ResourcePolicy template with Outputs Ref/GetAtt over those children; after CREATE_COMPLETE call DescribeStacks and read each Outputs entry's OutputValue.
