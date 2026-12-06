Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control__cloudformation.deploy-evaluator-cfn-behaves bedrock-agentcore-control__cloudformation.deploy-evaluator-invalid-placeholder-rejected
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-evaluator-cfn-behaves|run#9|AssertionError|assert _evaluators(control, name) == [(evaluator_id, out["EvaluatorArn"])], (
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-evaluator-invalid-placeholder-rejected|run#9|AssertionError|assert _evaluators(control, good_name) == [(out["EvaluatorId"], out["EvaluatorArn"])], (
Issue-Commit: b258bdb0e16b6177ba9a138fe69d16c468c16da4

# bedrock-agentcore-control + cloudformation: Ref and Fn::GetAtt EvaluatorId of AWS::BedrockAgentCore::Evaluator do not name the evaluator AgentCore reports

> _Note: this issue was identified against the code base at commit `b258bdb0e16b6177ba9a138fe69d16c468c16da4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One net-new root cause, grounded in the two failing behavioral checks the suite lists under the heading `bedrock-agentcore-control__cloudformation`. The closest open issue is 20261202T054241Z-bedrock-agentcore-control-cloudformation-7-net-new-causes.md, whose Cause 1 is the same class of defect for AWS::BedrockAgentCore::Dataset and whose Cause 4 is the same class for AWS::BedrockAgentCore::RuntimeEndpoint; neither that issue nor any other open issue carries the Evaluator resource type or either of the check ids below, so this is a distinct resource provider and a distinct cause.

Cause 1 of 1: the physical identity a CloudFormation-provisioned AWS::BedrockAgentCore::Evaluator publishes (its Ref and its read-only EvaluatorId attribute) is not the identity AgentCore itself reports for that evaluator.

AWS: recorded behavior only for the CFN resource schema. Smithy (services/service-com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol) CreateEvaluator output: `evaluatorArn` @required @pattern ^arn:aws[a-zA-Z-]*:bedrock-agentcore:[a-z0-9-]+:[0-9]{12}:evaluator\/[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10}$ and `evaluatorId` @required @pattern ^(Builtin\.…|ThirdParty\.…|[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10})$; GetEvaluator and the ListEvaluators summaries report the same `evaluatorId`/`evaluatorArn` pair. The recording deploys a stack whose only resource is an AWS::BedrockAgentCore::Evaluator (EvaluatorName, Level TRACE, EvaluatorConfig.LlmAsAJudge with Instructions, a Numerical RatingScale and a BedrockEvaluatorModelConfig.ModelId) and whose Outputs are EvaluatorArn = {"Ref": "Evaluator"} and EvaluatorId = {"Fn::GetAtt": ["Evaluator", "EvaluatorId"]}; in the recording the pair (ListEvaluators evaluatorId, ListEvaluators evaluatorArn) for that EvaluatorName equals (GetAtt EvaluatorId, Ref) — i.e. the resource's Ref/physical id is the evaluator ARN and its EvaluatorId attribute is the evaluator id.

Emulator: the stack reaches CREATE_COMPLETE and AgentCore does hold exactly one evaluator with the templated name, whose (evaluatorId, evaluatorArn) pair has the general form (<EvaluatorName>-<10-char suffix>, arn:<partition>:bedrock-agentcore:<region>:<account>:evaluator/<EvaluatorName>-<10-char suffix>) and matches the modelled patterns — but that pair is not equal to the stack's (GetAtt EvaluatorId, Ref), so the comparison fails. The same assertion fails on the positive control of the rejection check, which deploys the identical template with valid Instructions.

Why: a template that wires {"Ref": "Evaluator"} (or GetAtt EvaluatorId) into another resource, into a stack Output consumed by a client, or into a GetEvaluator/UpdateEvaluator/online-evaluation call hands out an identifier AgentCore does not know. Every downstream reference is refused (or silently addresses nothing) even though CloudFormation reported the stack as successfully created.

Fix: the AWS::BedrockAgentCore::Evaluator resource provider in the CloudFormation service's resource registry — its primary identifier (Ref) must be the `evaluatorArn` returned by CreateEvaluator and its read-only EvaluatorId attribute must be that response's `evaluatorId`, rather than a provider-internal physical id or the templated EvaluatorName.

Traces: bedrock-agentcore-control__cloudformation.deploy-evaluator-cfn-behaves, bedrock-agentcore-control__cloudformation.deploy-evaluator-invalid-placeholder-rejected.

## Evidence
Cause 1, happy-path check (bedrock-agentcore-control__cloudformation.deploy-evaluator-cfn-behaves):
AssertionError: evaluators named 'sim2realCfnEvaluator<suffix>': [('sim2realCfnEvaluator<suffix>-<10-char id>', 'arn:aws:bedrock-agentcore:us-west-2:<account>:evaluator/sim2realCfnEvaluator<suffix>-<10-char id>')]
raised by `assert _evaluators(control, name) == [(evaluator_id, out["EvaluatorArn"])]`, where `evaluator_id = out["EvaluatorId"]` (Fn::GetAtt Evaluator.EvaluatorId) and `out["EvaluatorArn"]` is {"Ref": "Evaluator"} from DescribeStacks Outputs. The printed list is the ACTUAL pair ListEvaluators reports for that EvaluatorName; the EXPECTED pair is the stack's own two outputs, so the emulator's Ref/GetAtt values differ from the service's evaluatorArn/evaluatorId.

Cause 1, rejection check positive control (bedrock-agentcore-control__cloudformation.deploy-evaluator-invalid-placeholder-rejected):
AssertionError: control evaluators [('sim2realCfnGoodEval<suffix>-<10-char id>', 'arn:aws:bedrock-agentcore:us-west-2:<account>:evaluator/sim2realCfnGoodEval<suffix>-<10-char id>')]
raised by `assert _evaluators(control, good_name) == [(out["EvaluatorId"], out["EvaluatorArn"])]` — the same comparison, same divergence.

The generated 10-character id suffix, the account id, the region and the run-unique evaluator names above are per-run values and are not part of the requirement; the requirement is that the stack's Ref equals the service's evaluatorArn and the stack's EvaluatorId attribute equals the service's evaluatorId.

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite; the failing checks are the two ids in trace_ids, listed under '### bedrock-agentcore-control__cloudformation'.
2. CreateStack with a template whose single resource is Type AWS::BedrockAgentCore::Evaluator with Properties {EvaluatorName: <run-unique alnum name>, Level: "TRACE", EvaluatorConfig: {LlmAsAJudge: {Instructions: "Rate the helpfulness of this response: {assistant_turn}", RatingScale: {Numerical: [{Value: 1.0, Label: "poor", Definition: "..."}, {Value: 5.0, Label: "excellent", Definition: "..."}]}, ModelConfig: {BedrockEvaluatorModelConfig: {ModelId: "amazon.nova-lite-v1:0"}}}}} and Outputs {EvaluatorArn: {Ref: Evaluator}, EvaluatorId: {Fn::GetAtt: [Evaluator, EvaluatorId]}}.
3. Poll DescribeStacks by StackId until CREATE_COMPLETE, then read the two Outputs values.
4. Call bedrock-agentcore-control ListEvaluators (paging all pages) and select the summary whose evaluatorName is the templated EvaluatorName.
5. Compare (summary.evaluatorId, summary.evaluatorArn) with (Outputs.EvaluatorId, Outputs.EvaluatorArn): they must be equal. In the emulator they are not.
6. Cross-check with GetEvaluator(evaluatorId=<Outputs.EvaluatorId>): under AWS this resolves the same evaluator and returns the same evaluatorArn as the stack's Ref.
