Issue-Source: trace-sweep-divergence
Issue-Trace: codepipeline-catalog-list-action-types
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: codepipeline-catalog-list-action-types
Issue-Shape-Id: com.amazonaws.codepipeline#CodePipeline_20150709
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*]
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*].settings.entityUrlTemplate
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*].settings.executionUrlTemplate
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*].settings.revisionUrlTemplate
Issue-Key: codepipeline|ListActionTypes|2xx->2xx|$.actionTypes[*].settings.thirdPartyConfigurationUrl
Issue-Commit: f6459f5fe7027695cd3e3389313ae7ef00b4c65e

# codepipeline ListActionTypes publishes a built-in action-type catalog that diverges from the service's own

> _Note: this issue was identified against the code base at commit `f6459f5fe7027695cd3e3389313ae7ef00b4c65e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListActionTypes

## Description
ListActionTypes answers 200 on both replayed steps, but the catalog of service-provided action types it serves is not the one the service publishes: entries are absent, one entry sits where another is published, and the `settings` URL templates and `actionConfigurationProperties` flags of the entries that do appear differ from the published ones. This bundle has 2 causes, both in the same built-in catalog table.

--- Cause 1 of 2: the unfiltered listing omits most published AWS-owned action types and alters the settings of the ones it keeps (ListActionTypes, fixture codepipeline-catalog-list-action-types, step task#1) ---

AWS: Smithy (codepipeline-2015-07-09) models `ListActionTypes` with input `actionOwnerFilter` (enum ActionOwner: AWS|Custom|ThirdParty), `regionFilter` (@length 4..30), `nextToken` (@length 1..2048), and output `actionTypes` (ActionTypeList, @required) + `nextToken`; the operation is @paginated(inputToken: nextToken, outputToken: nextToken, items: actionTypes) and declares no sort member and no maxResults. Each element is an `ActionType` carrying `id` (ActionTypeId: category/owner/provider/version), `settings` (ActionTypeSettings: entityUrlTemplate/executionUrlTemplate/revisionUrlTemplate/thirdPartyConfigurationUrl), `actionConfigurationProperties` (ActionConfigurationPropertyList, @length max 10) and the required `inputArtifactDetails`/`outputArtifactDetails`. WHICH action types the service provides, in which order, and the exact template/description text each publishes is NOT in the model: recorded behavior only. The recording for this step shows a listing of at least 28 entries in which position 2 is `{category: Deploy, owner: AWS, provider: Lambda, version: 1}` with `inputArtifactDetails {minimumCount 0, maximumCount 1}`, `outputArtifactDetails {0, 0}`, `settings.entityUrlTemplate` and `settings.executionUrlTemplate` both `{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}`, and five configuration properties (FunctionName — key, required; FunctionAlias — key; PublishedTargetVersion; DeployStrategy; Alarms), each with the provider's published description and `queryable` false.

Emulator: it serves a shorter, differently populated listing. At position 2 it reports `{category: Approval, owner: AWS, provider: Manual, version: 1}` with empty `settings` instead of the published Deploy/AWS/Lambda entry, and the recorded entries at positions 2 through 27 have no counterpart at all in the response ($.actionTypes[2] … $.actionTypes[27] reported missing). Several entries that do survive publish different deep-link templates than the recording ($.actionTypes[0].settings.entityUrlTemplate, $.actionTypes[1].settings.entityUrlTemplate and .executionUrlTemplate, and the entityUrlTemplate of the entries at positions 3, 8, 10, 12, 13, 14, 18, 19, 21, 22 and 23).

Why: a client discovers which providers it may declare from this listing. Anything driven by it — a console action picker, a template/stack validator, a generator that resolves a provider before writing a stage — concludes that published AWS-owned providers such as Deploy/AWS/Lambda simply do not exist in the account, and is steered away from a declaration the service accepts. Clients that read `settings` to render a deep link to the acted-on resource build a link to a page the provider does not publish.

Fix: the service-provided catalog table in the ListActionTypes read path — its membership, each entry's `settings` templates and its publish order. The table is `BUILT_IN_ACTION_TYPES` with its per-entry `entity_url_template` / `execution_url_template` fields, read through `state::action_type_catalog`. Note that the catalog's own module note documents two of these gaps as deliberate: identities whose documented artifact counts exceed `ArtifactCount`'s modeled @range are held out of the detailed table, and most entries' descriptions/templates are the file's paraphrase rather than published text. The recording shows the service publishing those entries WITH detail and with its own template text, so the table (not the paraphrase policy) is what must carry them.

Traces: codepipeline-catalog-list-action-types#task#1. Component: services/service-com-amazonaws-codepipeline-codepipeline-20150709/src/state/built_in_catalog.rs (table + module note at lines 1-126) and services/service-com-amazonaws-codepipeline-codepipeline-20150709/src/ops/list_action_types.rs:199 (the catalog read).

--- Cause 2 of 2: the ThirdParty-filtered listing publishes a GitHub entry with settings and key flags the service does not publish, and omits the rest of the ThirdParty page (ListActionTypes, fixture codepipeline-catalog-list-action-types, step task#2) ---

AWS: same modeled surface; `actionOwnerFilter` narrows the one catalog to a single `ActionOwner`. Catalog content is recorded behavior only. The recording for the ThirdParty page shows, at position 1, `{category: Source, owner: ThirdParty, provider: GitHub, version: 1}` with `inputArtifactDetails {0, 0}`, `outputArtifactDetails {1, 1}`, `settings` holding EXACTLY `entityUrlTemplate: https://github.com/{Config:Owner}/{Config:Repo}/tree/{Config:Branch}` and `revisionUrlTemplate: https://github.com/{Config:Owner}/{Config:Repo}/commit/{RevisionId}` (no `thirdPartyConfigurationUrl` member at all), and five configuration properties: Owner (key true, required), Repo (key true, required), Branch (key true, required), OAuthToken (required, secret true, key false) and PollForSourceChanges (key true, not required) — each with the provider's published description. Further ThirdParty entries follow it at positions 2, 3 and 4.

Emulator: its GitHub entry adds a `settings.thirdPartyConfigurationUrl` (`https://github.com/join`) the service does not publish for this action type; publishes `revisionUrlTemplate` as a repository commits-list URL with the `{RevisionId}` segment dropped, so the template no longer resolves to the consumed revision; reports `key` false on Owner/Repo/Branch where the service publishes key true; carries paraphrased property descriptions rather than the published text; and serves no entry at all for the recorded positions 2, 3 and 4 of the ThirdParty page.

Why: `ActionConfigurationProperty$key` is what tells a client which parameters form the action's configuration key set, so inverting it misreports the action's identity to anything that keys or diffs a configuration. A `revisionUrlTemplate` without the revision reference resolves to a list page instead of the revision the action consumed, so every revision deep link a console or client renders from this catalog points at the wrong resource. The missing ThirdParty entries are providers a client cannot discover.

Fix: the same service-provided catalog table — the GitHub row's `settings` members (`revision_url_template`, and the absence of `third_party_configuration_url`), the per-property `key` declarations (`key_property` vs `non_key_property`) and property descriptions, and the ThirdParty rows the table is missing.

Traces: codepipeline-catalog-list-action-types#task#2. Component: services/service-com-amazonaws-codepipeline-codepipeline-20150709/src/state/built_in_catalog.rs (the GitHub row and its `key_property`/`non_key_property` declarations, helpers at lines 164-192).

## Evidence
Replay of trace set simparity-wire-aws-v1 (score 97.1%, 4 divergence clusters, all service=codepipeline).

Cause 1 — fixture codepipeline-catalog-list-action-types, step task#1, operation ListActionTypes, verdict mismatch, expected status 200 / actual status 200:
  $.actionTypes[2]: missing. Expected {'id': {'category': 'Deploy', 'owner': 'AWS', 'provider': 'Lambda', 'version': '1'}, 'inputArtifactDetails': {'minimumCount': 0, 'maximumCount': 1}, 'outputArtifactDetails': {'minimumCount': 0, 'maximumCount': 0}, 'settings': {'entityUrlTemplate': '{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}', 'executionUrlTemplate': '{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}'}, 'actionConfigurationProperties': [FunctionName(key,required), FunctionAlias(key), PublishedTargetVersion, DeployStrategy, Alarms]}; got {'id': {'category': 'Approval', 'owner': 'AWS', 'provider': 'Manual', 'version': '1'}, 'settings': {}, 'actionConfigurationProperties': [NotificationArn, CustomData, ExternalEntityLink]}.
  Full diverging key set for the cluster: $.actionTypes[0].settings.entityUrlTemplate, $.actionTypes[1].settings.entityUrlTemplate, $.actionTypes[1].settings.executionUrlTemplate, $.actionTypes[2] … $.actionTypes[27] (missing), and the .settings.entityUrlTemplate of positions 3, 8, 10, 12, 13, 14, 18, 19, 21, 22, 23 plus $.actionTypes[22].settings.executionUrlTemplate and $.actionTypes[3].settings.executionUrlTemplate.

Cause 2 — fixture codepipeline-catalog-list-action-types, step task#2, operation ListActionTypes, verdict mismatch, expected status 200 / actual status 200:
  $.actionTypes[1]: missing. Expected {'id': {'category': 'Source', 'owner': 'ThirdParty', 'provider': 'GitHub', 'version': '1'}, 'inputArtifactDetails': {'minimumCount': 0, 'maximumCount': 0}, 'outputArtifactDetails': {'minimumCount': 1, 'maximumCount': 1}, 'settings': {'entityUrlTemplate': 'https://github.com/{Config:Owner}/{Config:Repo}/tree/{Config:Branch}', 'revisionUrlTemplate': 'https://github.com/{Config:Owner}/{Config:Repo}/commit/{RevisionId}'}, 'actionConfigurationProperties': [Owner(key,required), Repo(key,required), Branch(key,required), OAuthToken(required,secret), PollForSourceChanges(key)]}; got the same id with 'settings': {'thirdPartyConfigurationUrl': 'https://github.com/join', 'entityUrlTemplate': 'https://github.com/{Config:Owner}/{Config:Repo}/tree/{Config:Branch}', 'revisionUrlTemplate': 'https://github.com/{Config:Owner}/{Config:Repo}/commits'} and Owner/Repo/Branch carrying 'key': False.
  Full diverging key set: $.actionTypes[1], $.actionTypes[1].settings.revisionUrlTemplate, $.actionTypes[1].settings.thirdPartyConfigurationUrl, $.actionTypes[2], $.actionTypes[3], $.actionTypes[4].

Smithy evidence (model services/service-com-amazonaws-codepipeline-codepipeline-20150709/smithy-model/com-amazonaws-codepipeline-codepipeline-20150709.json): ListActionTypes input {actionOwnerFilter: ActionOwner enum, nextToken @length 1..2048, regionFilter @length 4..30}; output {actionTypes: ActionTypeList @required, nextToken}; errors InvalidNextTokenException(400), ValidationException(400); paginated {inputToken: nextToken, outputToken: nextToken, items: actionTypes}. The model states no catalog contents and no ordering, so catalog membership, template text and per-property flags are judged against the recording.

No existing open codepipeline issue covers ListActionTypes catalog content; the related open issues (20261119T210011Z-codepipeline-createpipeline-refuses-a-well-formed-v2-codecommit.md, 20261022T172625Z-codebuild-codepipeline-ecr-ci-chain-pipeline-executions-never.md) are about CreatePipeline acceptance and execution progression.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: replay fixture codepipeline-catalog-list-action-types step task#1 — an unfiltered ListActionTypes call (POST / with X-Amz-Target CodePipeline_20150709.ListActionTypes, body {}). Compare the returned actionTypes list against the recorded response: position 2 is Approval/AWS/Manual instead of Deploy/AWS/Lambda, positions 2..27 of the recording have no counterpart, and the entityUrlTemplate/executionUrlTemplate of several surviving entries differ.
3. Cause 2: replay the same fixture's step task#2 — ListActionTypes with actionOwnerFilter set to ThirdParty. Inspect the Source/ThirdParty/GitHub entry: it carries settings.thirdPartyConfigurationUrl which the recording does not, its revisionUrlTemplate lacks the {RevisionId} segment, Owner/Repo/Branch report key=false where the recording reports key=true, and the recorded entries at positions 2..4 are absent.
4. Both steps answer HTTP 200, so the divergence is body content only; diff the JSON bodies rather than the status.
