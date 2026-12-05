Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudcontrol.empty-vs-absent-property-distinguished
Issue-Shape-Id: com.amazonaws.cloudcontrol#CloudApiService
Issue-Key: cloudcontrol.empty-vs-absent-property-distinguished|run#26|AssertionError|assert "Environment" in props_empty, (
Issue-Commit: dfa394c8e4d7fd2f2bb3dee9311cb8727df5072f

# cloudcontrol GetResource drops an explicitly-configured empty Environment block from the AWS::Lambda::Function resource model, so an empty Environment is indistinguishable from an absent one

> _Note: this issue was identified against the code base at commit `dfa394c8e4d7fd2f2bb3dee9311cb8727df5072f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetResource

## Description
Cause 1 of 1: the Cloud Control resource-model projection for AWS::Lambda::Function omits the Environment property whenever its Variables map is empty, collapsing the two distinct configurations "Environment explicitly configured with an empty Variables map" and "Environment never configured" into the same reported model. Failing check id: cloudcontrol.empty-vs-absent-property-distinguished.

AWS: Lambda models the environment block as a structure independent of whether it carries any entries. Smithy (services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json): Environment is a structure with member Variables -> EnvironmentVariables (a map, @sensitive); EnvironmentResponse is a structure with members Variables -> EnvironmentVariables and Error -> EnvironmentError, documented as "The results of an operation to update or read environment variables. If the operation succeeds, the response contains the environment variables." Neither Environment nor Variables is modelled with a default, and nothing in the model licenses erasing a present-but-empty structure. For Cloud Control specifically this is recorded behavior only: GetResource serialises the resource type's read-handler model, and the recording shows that a function created through CreateResource with DesiredState containing "Environment": {"Variables": {}} reads back WITH an Environment key whose Variables is {}, while a function created with no Environment member at all reads back with no Environment key. The read succeeds in both cases (HTTP 200, no error code); the divergence is purely in the Properties document.

Emulator: the create succeeds (OperationStatus SUCCESS) for both functions, and GetResource answers 200 for both, but the Properties JSON for the function created with "Environment": {"Variables": {}} contains no Environment key at all. The observed Properties document carried FunctionName, Arn, Role, Handler, Description, Runtime, PackageType, MemorySize, Timeout, Architectures, TracingConfig, EphemeralStorage, LoggingConfig, SnapStartResponse, Tags and Code — and no Environment. Note the projection is not stripping empty values generally (it emitted Description as "" and Code as {}), so the omission is specific to the Environment structure being dropped when its Variables map has no entries. The check fails on `assert "Environment" in props_empty` with "expected an explicit empty Environment block to be reported".

Why: a client that reads a resource's current state to decide what to write back cannot tell a function that has an environment block with no variables from one that has no environment block. Drift detection and read-modify-write flows (GetResource then UpdateResource with a PatchDocument computed against the read model) therefore compute a spurious add of Environment, or silently drop a configured-but-empty Environment on the next update; an idempotency check that compares the desired state it submitted against the state Cloud Control reports sees a difference that AWS does not report. Any tooling that treats "key absent" as "not managed" and "key present" as "managed" mis-classifies the resource.

Fix: the Cloud Control resource-model projection for AWS::Lambda::Function — the code that builds the ResourceDescription.Properties document from the owning Lambda service's function configuration (crate::state::owning_api / crate::state::resource_description, reached from the GetResource handler) must emit the Environment structure whenever the owning service holds one, including when its Variables map is empty, and omit it only when no environment was ever configured. If the loss is upstream of the projection — i.e. Lambda's CreateFunction state does not record the difference between an empty Variables map and an unset Environment — the fix belongs in that state's Environment field (Option<Environment> with an inner map that may be empty, not an implicitly-empty map).

Traces: cloudcontrol.empty-vs-absent-property-distinguished. Handler entry point: services/service-com-amazonaws-cloudcontrol-cloudapiservice/src/ops/get_resource.rs lines 347-350 (the GetResourceOutput built from crate::state::resource_description(&resolved)).

## Evidence
Check: cloudcontrol.empty-vs-absent-property-distinguished (verdict: mismatch).

Setup: CreateResource TypeName=AWS::Lambda::Function with DesiredState {FunctionName, Runtime: python3.12, Handler: index.handler, Role: <role arn>, Code: {ZipFile: <zip>}, Environment: {"Variables": {}}, Tags: [...]} — reaches OperationStatus SUCCESS. A second function is created with the identical DesiredState minus the Environment member.

Expected (AWS): GetResource(TypeName=AWS::Lambda::Function, Identifier=<id of the first function>) returns ResourceDescription.Properties containing an "Environment" key whose "Variables" is {}. GetResource for the second function returns Properties with no "Environment" key. Both calls return HTTP 200 with no error code.

Actual (emulator): GetResource returns HTTP 200 for the first function, but Properties has no "Environment" key:
{'FunctionName': '<name>', 'Arn': 'arn:aws:lambda:<region>:<account>:function:<name>', 'Role': 'arn:aws:iam::<account>:role/<role>', 'Handler': 'index.handler', 'Description': '', 'Runtime': 'python3.12', 'PackageType': 'Zip', 'MemorySize': 128, 'Timeout': 3, 'Architectures': ['x86_64'], 'TracingConfig': {'Mode': 'PassThrough'}, 'EphemeralStorage': {'Size': 512}, 'LoggingConfig': {'LogFormat': 'Text', 'LogGroup': '/aws/lambda/<name>'}, 'SnapStartResponse': {'ApplyOn': 'None', 'OptimizationStatus': 'Off'}, 'Tags': [{'Key': 'sim2real:managed', 'Value': 'true'}], 'Code': {}}
(Function names, ARNs, account id and region above are per-run values, not requirements; the requirement is the presence of the Environment key with Variables == {}.)

Assertion raised, at check_cloudcontrol_empty_vs_absent_property_distinguished.py line 91:
AssertionError: expected an explicit empty Environment block to be reported, got {...}

No HTTP status or error-code divergence is involved: the status is 200 as AWS returns and no error code is emitted. The divergence is the shape of the Properties document.

## Steps to Reproduce
1. Create an IAM role with a lambda.amazonaws.com trust policy and note its Arn.
2. Call cloudcontrol CreateResource with TypeName=AWS::Lambda::Function and DesiredState = {"FunctionName": <name-A>, "Runtime": "python3.12", "Handler": "index.handler", "Role": <role arn>, "Code": {"ZipFile": <base64 zip>}, "Environment": {"Variables": {}}}. Poll GetResourceRequestStatus until OperationStatus is SUCCESS and keep the Identifier.
3. Call CreateResource again with the same DesiredState for <name-B> but with the Environment member omitted entirely. Poll to SUCCESS and keep that Identifier.
4. Call GetResource(TypeName=AWS::Lambda::Function, Identifier=<identifier of name-A>) and json-decode ResourceDescription.Properties.
5. Observe that "Environment" is absent from the decoded Properties. AWS reports "Environment": {"Variables": {}} here.
6. Call GetResource for <name-B>'s identifier and json-decode Properties: "Environment" is also absent, so the two configurations are indistinguishable.
