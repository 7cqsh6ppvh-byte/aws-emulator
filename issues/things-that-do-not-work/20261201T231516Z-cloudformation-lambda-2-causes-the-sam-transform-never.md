Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__lambda.deploy-sam-function-url-cors-config-round-trips-without-a-public-permission cloudformation__lambda.sam-autopublishalias-function-url-targets-only-the-alias cloudformation__lambda.snippet-macro-fragment-replaces-only-the-transform-siblings
Issue-Key: cloudformation__lambda|CreateChangeSet|ValidationError
Issue-Commit: a7302fc86f8ed40876c0c2e44018c3bfc2a7ae06

# cloudformation__lambda: 2 causes — the SAM transform never synthesizes the FunctionUrlConfig-derived AWS::Lambda::Url resource, and CreateChangeSet validates resource Types before macro expansion

> _Note: this issue was identified against the code base at commit `a7302fc86f8ed40876c0c2e44018c3bfc2a7ae06`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateChangeSet

## Description
Two independent root causes in CloudFormation's template-processing path, both of which refuse a well-formed template at CreateChangeSet so no stack is ever created. 2 causes; both must be closed.

Cause 1 of 2: the AWS::Serverless-2016-10-31 transform drops the AWS::Lambda::Url resource it must derive from FunctionUrlConfig.
  AWS:      For an AWS::Serverless::Function carrying a FunctionUrlConfig, the SAM transform expands the function into, among others, a derived AWS::Lambda::Url resource whose logical id is the function's logical id with the literal suffix `Url` (and, when AuthType is NONE, a derived AWS::Lambda::Permission `<FunctionLogicalId>UrlPublicPermissions`). A template may therefore reference `!GetAtt <FunctionLogicalId>Url.FunctionUrl`, and the change set is created. Smithy: cloudformation CreateChangeSet (errors InsufficientCapabilitiesException, AlreadyExistsException, LimitExceededException; a template fault is the service-common ValidationError, HTTP 400); lambda `com.amazonaws.lambda#FunctionUrl` @length(min 40, max 100) is the attribute the derived resource exposes. Recorded behavior: the real run accepts the template and proceeds to create the change set.
  Emulator: CreateChangeSet is refused HTTP 400, error code `ValidationError`, message `Template error: instance of Fn::GetAtt references undefined resource FnUrl`. Fixed text of that message is "Template error: instance of Fn::GetAtt references undefined resource "; the trailing token is the referenced logical id taken from the request's template — here `FnUrl`, i.e. the function's logical id `Fn` plus the transform's `Url` suffix. The function itself expands, so the transform ran; only the Url resource is missing.
  Why:      No SAM template that declares FunctionUrlConfig can be deployed at all, and nothing downstream of it (the URL's CORS round-trip, an AutoPublishAlias whose URL must target only the alias) is reachable. A client following the SAM specification sees a template error for a resource the transform itself owes it.
  Fix:      The AWS::Serverless-2016-10-31 transform's AWS::Serverless::Function expansion in the cloudformation service: the FunctionUrlConfig branch that must emit the `<LogicalId>Url` AWS::Lambda::Url resource (bound to the function, or to the AutoPublishAlias when one is declared) plus the public permission for AuthType NONE, and register its GetAtt attributes so `Fn::GetAtt <LogicalId>Url.FunctionUrl` resolves.
  Traces:   cloudformation__lambda.deploy-sam-function-url-cors-config-round-trips-without-a-public-permission, cloudformation__lambda.sam-autopublishalias-function-url-targets-only-the-alias.

Cause 2 of 2: resource `Type` values are validated before Fn::Transform macro expansion runs.
  AWS:      With CAPABILITY_AUTO_EXPAND, CreateChangeSet expands `Transform`/`Fn::Transform` macros first and validates the resulting resources afterwards, so a placeholder `Type` that a snippet macro is going to replace is never seen by resource-type validation. Recorded behavior only (the model says nothing about macro/validation ordering): the recording shows the change set being created and the macro swapping the placeholder Type for the real one while the Transform's sibling keys are preserved.
  Emulator: CreateChangeSet is refused HTTP 400, error code `ValidationError`, message `Template format error: Unrecognized resource types: [$$SLOT$$]`. Fixed text is "Template format error: Unrecognized resource types: [" ... "]"; the bracketed list is the set of unrecognised `Type` values taken from the request's template — here the placeholder the request's own macro parameters name. The macro is never invoked.
  Why:      A client cannot use a snippet macro to supply a resource type (the documented snippet-macro pattern), and the macro's contract — that the fragment it is handed replaces only the Transform's siblings — can never be observed.
  Fix:      The ordering inside CreateChangeSet in the cloudformation service: run template-level and resource-level macro expansion before resource-type validation, and validate the post-expansion template.
  Traces:   cloudformation__lambda.snippet-macro-fragment-replaces-only-the-transform-siblings.

## Evidence
Cause 1 — expected: CreateChangeSet accepts the template (the transform has created `FnUrl`). Actual: botocore.exceptions.ClientError: An error occurred (ValidationError) when calling the CreateChangeSet operation: Template error: instance of Fn::GetAtt references undefined resource FnUrl. Template under test declares `Fn: AWS::Serverless::Function` with `FunctionUrlConfig: {AuthType: AWS_IAM, Cors: {...}}` and `Outputs.FunctionUrl.Value: !GetAtt FnUrl.FunctionUrl`. Identical failure for the AutoPublishAlias twin.

Cause 2 — expected: CreateChangeSet accepts the template and the macro replaces the placeholder Type. Actual: botocore.exceptions.ClientError: An error occurred (ValidationError) when calling the CreateChangeSet operation: Template format error: Unrecognized resource types: [$$SLOT$$] — the placeholder Type the request's macro parameters (`Slot`/`Replacement`) name is rejected before the macro runs.

## Steps to Reproduce
1. Cause 1: CreateChangeSet (CAPABILITY_IAM, CAPABILITY_AUTO_EXPAND) with a `Transform: AWS::Serverless-2016-10-31` template whose single AWS::Serverless::Function `Fn` carries FunctionUrlConfig (AuthType AWS_IAM, Cors AllowOrigins/AllowMethods/MaxAge) and an Output `!GetAtt FnUrl.FunctionUrl`. Observe the ValidationError naming `FnUrl` as undefined. Repeat with AutoPublishAlias set on the same function.
2. Cause 2: CreateChangeSet (CAPABILITY_AUTO_EXPAND) with a template whose resource declares a placeholder `Type` (e.g. `$$SLOT$$`) and an `Fn::Transform` naming a registered macro with parameters Slot=$$SLOT$$ and Replacement=AWS::CloudFormation::WaitConditionHandle. Observe the "Unrecognized resource types" ValidationError instead of the macro being invoked.
3. Replay the behavioral suite checks listed in trace_ids.
