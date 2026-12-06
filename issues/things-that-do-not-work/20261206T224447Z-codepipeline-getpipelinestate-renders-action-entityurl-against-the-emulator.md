Issue-Source: trace-sweep-divergence
Issue-Trace: codepipeline-gpn-traj-creation-run-failed-at-source-read-path
Issue-Step: task#10
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: codepipeline-gpn-traj-creation-run-failed-at-source-read-path
Issue-Shape-Id: com.amazonaws.codepipeline#CodePipeline_20150709
Issue-Key: codepipeline|GetPipelineState|2xx->2xx|$.stageStates[*].actionStates[*].entityUrl
Issue-Commit: ce7cb6d043a6e300d0f33ef6bf77ad405eb49a5a

# codepipeline GetPipelineState renders action entityUrl against the emulator's own listener instead of the AWS console base

> _Note: this issue was identified against the code base at commit `ce7cb6d043a6e300d0f33ef6bf77ad405eb49a5a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPipelineState

## Description
Cause 1 of 1: GetPipelineState returns an ActionState.entityUrl whose host is the emulator's own data listener rather than an AWS console URL, so the field is not the deep link AWS produces.

AWS: Smithy: GetPipelineState output -> PipelineState.stageStates -> StageState.actionStates -> ActionState.entityUrl, target Url, @length min 1 max 2048, documented as "A URL link for more information about the state of the action, such as a deployment group details page." AWS builds that value by expanding the action type's ActionTypeSettings.entityUrlTemplate (see ListActionTypes: the AWS/CodeCommit Source template is '{Console}/codesuite/codecommit/repositories/{Config:RepositoryName}/browse/{Config:BranchName}?region={Region}' and the AWS/Lambda Invoke/Deploy template is '{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}'). The '{Console}' placeholder expands to the AWS console base for the partition/region (console.aws.amazon.com family), '{Region}' to the request region, and '{Config:X}' to that action's configuration value. So the requirement is: entityUrl is an absolute https AWS-console URL whose host is the console base and whose path/query/fragment is the template with the config and region placeholders substituted from the pipeline's own declaration. The recorded fixture asserts this field by SHAPE, not by literal value ('<shaped-not-asserted>'), precisely because the per-run repository name, function name and region are request/state values and not part of the template.

Emulator: the path, query and fragment are expanded correctly, but '{Console}' is expanded to the emulator's local data-listener address, so the field comes back as 'https://<emulator-host>:<emulator-port>/codesuite/codecommit/repositories/<repo>/browse/main?region=us-west-2' for the Source action and 'https://<emulator-host>:<emulator-port>/lambda/home?region=us-west-2#/functions/<function>' for the Deploy action. Replay reports verdict=mismatch at HTTP 200 on $.stageStates[0].actionStates[0].entityUrl and $.stageStates[1].actionStates[0].entityUrl (value_mismatch against the shaped assertion). The loopback host and port in the recorded actual are per-run values and are NOT themselves the finding; the finding is that '{Console}' resolves to the emulator's service endpoint instead of a console base, so the value is not a console URL of any shape.

Why: a client or console integration that follows ActionState.entityUrl to show "more information about the state of the action" is sent to the CodePipeline API endpoint rather than to a console deep link, so the link is dead. Any consumer that parses entityUrl to recover the console host, or asserts that the two action states point at different consoles (CodeCommit browse vs Lambda function), reads the emulator's own endpoint for both and draws the wrong conclusion. Because the field is modeled output of a passing 200 response, the error is silent.

Fix: in the GetPipelineState handler/serializer for codepipeline, where ActionState.entityUrl (and the sibling revisionUrl) is rendered from the action type's entityUrlTemplate: resolve '{Console}' from the region's AWS console base rather than from the server's own bound host:port, keeping the existing '{Region}' and '{Config:*}' substitution. The same expansion is shared with the ListActionTypes settings templates, so fix it in the one place that expands those templates.

Traces: codepipeline-gpn-traj-creation-run-failed-at-source-read-path#task#10 (GetPipelineState, HTTP 200, two entityUrl members diverge).

Related but not covering this: open issue 20261206T191644Z-codepipeline-listactiontypes-publishes-a-built-in-action-type.md concerns the ListActionTypes catalog contents, not the entityUrl rendered into GetPipelineState responses.

## Evidence
Fixture codepipeline-gpn-traj-creation-run-failed-at-source-read-path, step task#10, operation GetPipelineState.
Expected status 200, actual status 200 (status matches).
Body divergences (verdict=mismatch):
  $.stageStates[0].actionStates[0].entityUrl: expected '<shaped-not-asserted>' (an AWS console URL built from '{Console}/codesuite/codecommit/repositories/{Config:RepositoryName}/browse/{Config:BranchName}?region={Region}'), got 'https://127.0.0.1:41451/codesuite/codecommit/repositories/sim2real-probe-gpn-rd-repo-6633aa43/browse/main?region=us-west-2'
  $.stageStates[1].actionStates[0].entityUrl: expected '<shaped-not-asserted>' (an AWS console URL built from '{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}'), got 'https://127.0.0.1:41451/lambda/home?region=us-west-2#/functions/sim2real-probe-gpn-rd-launch-dd95745c'
Fixed text of the expected value: the template's literal path/query/fragment segments ('/codesuite/codecommit/repositories/', '/browse/', '?region=', '/lambda/home?region=', '#/functions/') plus a console base host. Variable parts taken from the request/state: the repository name, the branch name, the Lambda function name and the region. The host '127.0.0.1' and port '41451' in the actual value are the emulator's own listener and are the divergence's cause, not an environment detail of the assertion.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay the wire corpus: replay_wire_corpus().
3. Fixture codepipeline-gpn-traj-creation-run-failed-at-source-read-path replays a pipeline with a CodeCommit Source stage and a Lambda Invoke Deploy stage, runs it, and at step task#10 calls GetPipelineState on that pipeline.
4. Inspect the 200 response's $.stageStates[*].actionStates[0].entityUrl: both values are rooted at the emulator's own host:port instead of an AWS console base, so the shaped assertion on those two members fails while every other member of the response passes.
