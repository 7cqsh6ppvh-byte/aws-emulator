Issue-Source: trace-sweep-divergence
Issue-Trace: codepipeline-catalog-list-action-types
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: codepipeline-catalog-list-action-types codepipeline-gpn-traj-creation-run-failed-at-source-read-path
Issue-Shape-Id: com.amazonaws.codepipeline#CodePipeline_20150709
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*]
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*].settings.entityUrlTemplate
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*].settings.executionUrlTemplate
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*].settings.revisionUrlTemplate
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*].settings.thirdPartyConfigurationUrl
Issue-Key: codepipeline|GetPipelineState|2xx->2xx|$.stageStates[*].actionStates[*].entityUrl
Issue-Commit: 588bdd263ec28cb545ede40f876f5879ae131af6

# CodePipeline read paths return wrong action-type catalog metadata and non-local action entityUrls (3 causes)

> _Note: this issue was identified against the code base at commit `588bdd263ec28cb545ede40f876f5879ae131af6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListActionTypes

## Description
Three distinct defects in CodePipeline read paths that serve derived/catalog metadata rather than caller-supplied state: the built-in ListActionTypes action-type catalog is incomplete and mis-flagged, and GetPipelineState synthesizes action entityUrl values that do not belong to the emulator. All three return HTTP 200 with a structurally valid body, so clients accept the wrong data silently.

Cause 1 of 3 - ListActionTypes (owner-filtered AWS/first-party catalog) returns a truncated catalog and drops ActionTypeSettings members.
AWS: Smithy ListActionTypes -> ListActionTypesOutput.actionTypes (ActionTypeList, @required); each ActionType carries id (ActionTypeId, @required), inputArtifactDetails/outputArtifactDetails (@required), actionConfigurationProperties (ActionConfigurationPropertyList, @length 0..10) and settings (ActionTypeSettings with thirdPartyConfigurationUrl / entityUrlTemplate / executionUrlTemplate / revisionUrlTemplate, each UrlTemplate @length 1..2048). The recorded AWS response for this call enumerates the full first-party catalog - 28 ActionType entries at indices 0..27 - and, for the AWS/Lambda/Invoke/1 entry, carries BOTH settings.entityUrlTemplate and settings.executionUrlTemplate (the Lambda console deep link and the CloudWatch log-group link).
Emulator: the response body is a short catalog; every array position from actionTypes[1] through actionTypes[27] diverges (reported 'missing' against the recorded entry), and the entries it does serve omit modeled settings members - the AWS/Lambda/Invoke/1 entry is served with settings containing only entityUrlTemplate and no executionUrlTemplate - while actionTypes[0].settings.entityUrlTemplate and the entityUrlTemplate of indices 1,3,8,10,12,13,14,18,19,21,22,23 (plus executionUrlTemplate on 3 and 22) hold values other than the recorded ones.
Why: a client that enumerates ListActionTypes to discover which provider/category/version triples are usable, or that reads settings.executionUrlTemplate/entityUrlTemplate to build links, sees a catalog that is missing most first-party action types. Validating a pipeline declaration against the catalog before CreatePipeline rejects provider/version combinations AWS accepts, and link construction gets an absent template.
Fix: the ListActionTypes handler's built-in action-type catalog table (the static first-party catalog data it serves) plus the ActionType/ActionTypeSettings serializer that drops unset settings members - the catalog must enumerate the full first-party set and populate every settings member AWS reports for each entry.
Traces: codepipeline-catalog-list-action-types#task#1.

Cause 2 of 3 - ListActionTypes third-party catalog hardcodes actionConfigurationProperties.key = true and is likewise truncated.
AWS: Smithy ActionConfigurationProperty.key is a Boolean with @default false and is @required - it is a per-property attribute of the action type's definition, not a constant; AWS reports key=false for the third-party entries in this recording (for Test/ThirdParty/GhostInspector/1 the properties ClientId, ClientToken, TestId and ExtraParams are all key=false, with required true/true/true/false and secret false/true/false/false). The recorded response also carries five entries at indices 0..4 for this filter, and for actionTypes[1] carries settings.revisionUrlTemplate and settings.thirdPartyConfigurationUrl.
Emulator: every actionConfigurationProperties element it serves is emitted with key=true regardless of the action type (the GhostInspector ClientId/ClientToken/TestId/ExtraParams properties all come back key=true), and the catalog diverges at all of actionTypes[0..4], with actionTypes[1].settings.revisionUrlTemplate and actionTypes[1].settings.thirdPartyConfigurationUrl diverging as well.
Why: key identifies which configuration properties participate in the action's identity/polling key. A client (or the console flow) that drives PollForJobs or builds an action configuration form from this metadata treats non-key properties as key properties, and third-party integrations that branch on key get the wrong shape for every property of every action type.
Fix: the third-party branch of the same ListActionTypes catalog table and the ActionConfigurationProperty serializer - key (and secret/required/queryable) must come from the catalog entry for that property instead of a constant.
Traces: codepipeline-catalog-list-action-types#task#2.

Cause 3 of 3 - GetPipelineState emits ActionState.entityUrl pointing at a host the emulator does not serve.
AWS: Smithy GetPipelineState -> stageStates[].actionStates[] (ActionState) with entityUrl (Url, @length 1..2048), documented as 'A URL link for more information about the state of the action'. Recorded behavior only for the concrete value: the fixture asserts the field's shape, not a literal URL, and requires that the announced host be an address the responder actually serves.
Emulator: for the CodeCommit source action it answers entityUrl = https://console.aws.amazon.com/codesuite/codecommit/repositories/<repo>/browse/<branch>?region=<region> (verdict value_mismatch) and for the Lambda invoke action entityUrl = https://console.aws.amazon.com/lambda/home?region=<region>#/functions/<function> (verdict host_not_own) - i.e. it hardcodes the real AWS console host instead of deriving the link base from the endpoint it is reached on. The repo/function/branch/region segments are substituted from pipeline state; only the host and console path layout are fixed text.
Why: the emulator announces an address other than the one it is reached on, so a client or test that follows entityUrl leaves the emulated environment entirely (egress to the real console host) instead of reaching the emulator, and any assertion that returned links stay inside the emulated deployment fails.
Fix: the GetPipelineState handler's ActionState projection (the entityUrl/revisionUrl construction) - build these from the emulator's own serving endpoint/console base, keeping the per-action path segments taken from pipeline state.
Traces: codepipeline-gpn-traj-creation-run-failed-at-source-read-path#task#10.

Note: the fourth divergence in this corpus (CreatePipeline answering 400 on a well-formed V2 CodeCommit/Lambda declaration, codepipeline-pipeline-source-and-deploy-configuration-round-trips#task#7) is already owned by open issue 20261119T210011Z-codepipeline-createpipeline-refuses-a-well-formed-v2-codecommit.md and is not re-filed here. The open issues 20261022T172625Z-... / 20261130T144759Z-... concern pipeline execution lifecycle and action outcomes, not action-type catalog data or entityUrl synthesis, so they do not cover these three causes.

## Evidence
Replay of trace set simparity-wire-aws-v1 (score 97.1%, 10 mismatched steps, 4 divergence clusters).

Cause 1 - fixture codepipeline-catalog-list-action-types step task#1, ListActionTypes, expected 200 / actual 200:
  $.actionTypes[1]: missing - expected the AWS/Lambda/Invoke/1 entry with settings {entityUrlTemplate: 'https://console.aws.amazon.com/lambda/home?region=us-west-2#/functions/{Config:FunctionName}', executionUrlTemplate: 'https://console.aws.amazon.com/cloudwatch/home?region=us-west-2#logStream:group=%252Faws%252Flambda%252F{Config:FunctionName}'}; got the same id with settings = {entityUrlTemplate: ...} only (executionUrlTemplate absent).
  $.actionTypes[2]: missing - expected the AWS Lambda-alias-update entry (actionConfigurationProperties FunctionName, FunctionAlias, ...).
  Diverging keys for the cluster: $.actionTypes[0].settings.entityUrlTemplate and $.actionTypes[1] .. $.actionTypes[27] (with .settings.entityUrlTemplate on 1,3,8,10,12,13,14,18,19,21,22,23 and .settings.executionUrlTemplate on 3 and 22).

Cause 2 - fixture codepipeline-catalog-list-action-types step task#2, ListActionTypes, expected 200 / actual 200:
  $.actionTypes[0]: missing - expected Test/ThirdParty/GhostInspector/1 with actionConfigurationProperties [{name: ClientId, required: true, key: false, secret: false, queryable: false}, {name: ClientToken, required: true, key: false, secret: true, queryable: false}, {name: TestId, required: true, key: false, secret: false, queryable: false}, {name: ExtraParams, required: false, key: false, secret: false, queryable: false}]; got the same four properties with key: true on every one.
  Diverging keys: $.actionTypes[0] .. $.actionTypes[4], plus $.actionTypes[1].settings.revisionUrlTemplate and $.actionTypes[1].settings.thirdPartyConfigurationUrl.

Cause 3 - fixture codepipeline-gpn-traj-creation-run-failed-at-source-read-path step task#10, GetPipelineState, expected 200 / actual 200:
  $.stageStates[0].actionStates[0].entityUrl: value_mismatch - expected <shaped-not-asserted>, got 'https://console.aws.amazon.com/codesuite/codecommit/repositories/sim2real-probe-gpn-rd-repo-150c2c7d/browse/main?region=us-west-2'.
  $.stageStates[1].actionStates[0].entityUrl: host_not_own - expected <shaped-not-asserted>, got 'https://console.aws.amazon.com/lambda/home?region=us-west-2#/functions/sim2real-probe-gpn-rd-launch-280a2050'.
(The resource names, region and ids above are this run's values; the requirement is the host/structure, not those literals.)

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: replay fixture codepipeline-catalog-list-action-types, step task#1 - call ListActionTypes with the first-party owner filter used by that step and compare the actionTypes list against the recorded response: count the entries (recorded: indices 0..27) and read settings on the AWS/Lambda/Invoke/1 entry, which must carry both entityUrlTemplate and executionUrlTemplate.
3. Cause 2: replay the same fixture, step task#2 - call ListActionTypes with the third-party owner filter and read actionConfigurationProperties[].key on the Test/ThirdParty/GhostInspector/1 entry; the emulator returns key=true for all four properties where AWS returns false, and the entry set at indices 0..4 differs.
4. Cause 3: replay fixture codepipeline-gpn-traj-creation-run-failed-at-source-read-path up to step task#10 - call GetPipelineState on the created pipeline and read stageStates[].actionStates[].entityUrl; the values name console.aws.amazon.com rather than the endpoint the emulator is reached on.
5. Confirm the fix by re-replaying codepipeline-catalog-list-action-types#task#1, codepipeline-catalog-list-action-types#task#2 and codepipeline-gpn-traj-creation-run-failed-at-source-read-path#task#10.
