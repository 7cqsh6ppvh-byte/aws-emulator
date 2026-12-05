Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cloudformation__dynamodb__lambda__s3__ssm__stepfunctions.cdk-reference-estate-deploys-serves-and-destroys
Issue-Key: apigateway__cloudformation__dynamodb__lambda__s3__ssm__stepfunctions.cdk-reference-estate-deploys-serves-and-destroys|_run_cli#13|AssertionError|assert result.returncode == 0, (
Issue-Commit: 792acd2963c842c794e6473c84820c45ba27f671

# apigateway__cloudformation__dynamodb__lambda__s3__ssm__stepfunctions: the CDK reference estate cannot deploy — CloudFormation refuses AWS::Route53Resolver::* with "Template format error: Unrecognized resource types"

> _Note: this issue was identified against the code base at commit `792acd2963c842c794e6473c84820c45ba27f671`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: CloudFormation's template validator does not know the AWS::Route53Resolver::* resource types, so a CDK app whose synthesized estate contains them is refused at template validation and `cdk deploy --all` aborts with a non-zero exit before any stack of the estate settles.
AWS: a CreateStack (or the ChangeSet the CDK toolkit creates) whose template declares AWS::Route53Resolver::ResolverQueryLoggingConfig, and the other AWS::Route53Resolver::* types a Resolver/DNS-firewall estate uses, is accepted: the resource types are registered in every commercial region, the stack transitions CREATE_IN_PROGRESS -> CREATE_COMPLETE and the resolver resources are created. CloudFormation only answers 400 ValidationError with "Template format error: Unrecognized resource types: [<types>]" for a type that genuinely is not a registered resource type; the fixed text is "Template format error: Unrecognized resource types: [" ... "]" and the variable part is the list of offending type names taken from the submitted template. (Smithy: cloudformation CreateStack/CreateChangeSet model no per-resource-type errors — the registered type set is service behavior, not a modeled constraint; recorded behavior only for the accept.)
Emulator: the deploy of the reference estate fails with `cdk deploy --all` exiting 1 and the toolkit surfacing "Template format error: Unrecognized resource types: [AWS::Route53Resolver::ResolverQueryLoggingConfig, AWS::Route53Resolv…" (the tail of the list is cut by the harness's output tail). Every stack of the estate therefore goes undeployed and the whole serve/destroy scenario reaches no verdict.
Why: a client cannot deploy any CDK/CloudFormation estate that touches Route 53 Resolver query logging or the other Resolver types — the deploy is refused outright rather than creating the resources, and the refusal looks to the operator like a malformed template of their own making. A multi-stack app is blocked in full by one unregistered type.
Fix: the CloudFormation template validator's registry of supported resource types and the resource providers behind the AWS::Route53Resolver::* types (the CreateStack/CreateChangeSet validation path plus the Route53Resolver resource handlers it dispatches to). Nearest open issue: 20261109T161636Z-cloudformation-route53resolver-no-aws-route53resolver-resource-type-is.md records the same unregistered-type family for Resolver/DNS-Firewall templates, but it does not carry this check, which fails through the CDK toolkit on the multi-service reference estate.
Traces: apigateway__cloudformation__dynamodb__lambda__s3__ssm__stepfunctions.cdk-reference-estate-deploys-serves-and-destroys.

## Evidence
Expected: `cdk deploy --all` of the reference estate exits 0 and every stack reaches CREATE_COMPLETE, then the estate serves and is destroyed.
Actual: AssertionError: `cdk deploy --all` exited 1, expected 0; output tail ends with: "Template format error: Unrecognized resource types: [AWS::Route53Resolver::ResolverQueryLoggingConfig, AWS::Route53Resolv…".
The same refusal class is observable directly on CreateStack elsewhere in this run, e.g. ValidationError "Template format error: Unrecognized resource types: [AWS::SSMQuickSetup::LifecycleAutomation]" — i.e. the validator rejects any type absent from its registry.

## Steps to Reproduce
1. Synthesize a CDK app that includes a Route 53 Resolver query-logging construct (AWS::Route53Resolver::ResolverQueryLoggingConfig and its association) alongside the rest of the reference estate.
2. Run `cdk deploy --all` against the emulator endpoint.
3. The toolkit aborts with exit code 1 and the CloudFormation refusal "Template format error: Unrecognized resource types: [AWS::Route53Resolver::ResolverQueryLoggingConfig, …]"; no stack of the estate is created.
4. Equivalently: call CreateStack directly with a template whose only resource is of type AWS::Route53Resolver::ResolverQueryLoggingConfig and observe the 400 ValidationError instead of CREATE_IN_PROGRESS.
