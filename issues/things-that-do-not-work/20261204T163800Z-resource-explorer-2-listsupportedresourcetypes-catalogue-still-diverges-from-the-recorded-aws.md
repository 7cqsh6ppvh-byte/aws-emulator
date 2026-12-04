Issue-Source: trace-sweep-divergence
Issue-Trace: resource-explorer-2-catalog-list-supported-resource-types
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: resource-explorer-2-catalog-list-supported-resource-types
Issue-Shape-Id: com.amazonaws.resourceexplorer2#ResourceExplorer
Issue-Key: resource-explorer-2|ListSupportedResourceTypes|2xx->2xx|$.ResourceTypes[*]
Issue-Commit: db173d6a4f79da09bb18827bb8922d11de97ae0e

# ListSupportedResourceTypes catalogue still diverges from the recorded AWS catalogue: published types absent and surplus rows shift the list

> _Note: this issue was identified against the code base at commit `db173d6a4f79da09bb18827bb8922d11de97ae0e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListSupportedResourceTypes

## Description
Cause 1 of 1: the static supported-resource-type catalogue the emulator publishes is still not the catalogue AWS Resource Explorer serves. Its membership diverges in BOTH directions — resource types AWS publishes are absent, and (from the positional offset, see Emulator below) the emulator publishes rows ahead of them that the recording does not — and at least one row that IS present carries an incomplete CFNResourceTypes list. Because the response is one ordered list, each membership difference shifts the remainder, so the majority of the list's positions no longer carry the entry AWS has there.

AWS: Smithy ListSupportedResourceTypes -> ListSupportedResourceTypesOutput {ResourceTypes: ResourceTypeList, NextToken: String}; HTTP POST /ListSupportedResourceTypes, success code 200; paginated (inputToken=NextToken, pageSize=MaxResults, outputToken=NextToken, items=ResourceTypes); MaxResults @range 1..1000; readonly. ResourceTypeList's member SupportedResourceType carries {Service, ResourceType, CFNResourceTypes}, documented as the resource type's unique identifier and "the CloudFormation resource type identifiers for this resource type" (plural — one supported type may map to several CFN types). The model does NOT enumerate the member values: the catalogue's contents are service data, so for the contents this is recorded behavior only. The recording answers 200 with a catalogue ordered by Service then ResourceType that includes, among others, apprunner:connection (apprunner), appstream:app-block (AWS::AppStream::AppBlock), appstream:application (AWS::AppStream::Application), backup-gateway:hypervisor (AWS::BackupGateway::Hypervisor), backup:backup-vault mapped to BOTH AWS::Backup::LogicallyAirGappedBackupVault and AWS::Backup::BackupVault, bedrock-agentcore:runtime (AWS::BedrockAgentCore::Runtime) and bedrock:agent (AWS::Bedrock::Agent). The requirement is that every type AWS publishes is present exactly once with its own Service / ResourceType / CFNResourceTypes triple and that no type AWS does not publish is added; the list's length and any single index are not themselves the contract — they follow from which rows exist.

Emulator: the status (200) and the response envelope agree, but the catalogue's membership does not. The replay reports a diverging element at roughly 380 of the ~651 positions of $.ResourceTypes, first at $.ResourceTypes[14], and the pattern shows two distinct membership faults:
  (a) omissions — the types named above are absent from crate::state::supported_types::CATALOGUE. At $.ResourceTypes[36] the recording has appstream:app-block and the emulator has apprunner:autoscalingconfiguration; at [37] appstream:application vs apprunner:observabilityconfiguration; at [48] backup-gateway:hypervisor vs athena:workgroup; at [50] backup:backup-vault vs autoscaling:autoScalingGroup; at [56] bedrock-agentcore:runtime vs batch:compute-environment; at [57] bedrock:agent vs batch:job-definition. The emulator holds no apprunner:connection, no appstream:app-block/appstream:application, no backup-gateway or bedrock-agentcore row at all.
  (b) surplus rows ahead of them — at $.ResourceTypes[33] the recording has apprunner:connection while the emulator has appmesh:mesh/virtualRouter, an identifier the emulator itself sorts BEFORE every apprunner row. The emulator's first apprunner row sits at index 36 where the recording's apprunner range has already started by index 33, so at that point the emulator's list runs three to four positions BEHIND the recording. That can only happen if the emulator publishes rows before apprunner that the recording does not; the replay reports index-wise mismatches only, so which specific early rows are surplus must be read off the recorded response (the apigateway / app-integrations / appconfig / appmesh span, where rows were last added).
  (c) an incomplete CFN mapping — the emulator's backup:backup-vault row is written with the single CFN type AWS::Backup::BackupVault, where the recording maps that one supported type to the two identifiers AWS::Backup::LogicallyAirGappedBackupVault and AWS::Backup::BackupVault.
The ~380 diverging indices are ONE defect, not hundreds: they are the cascade from these membership differences. This is net-new against the three resolved ListSupportedResourceTypes issues (20261117T172822Z MaxResults underflow, 20261125T185743Z "only the locally emulated resource types", 20261128T132553Z "incomplete supported-resource-type catalog"): the entries those name (apigateway:restapis/resources/methods, apigateway:vpclinks, app-integrations:*, appconfig:application/environment, appconfig:extensionassociation, appmesh:...gatewayRoute) are now present, and the divergence now begins further down the list. No open resource-explorer-2 issue covers it — the one open issue (Search ANDs free-form keywords with no relevance ranking, and refuses an unissued NextToken with a non-AWS message) is about Search and the shared paginate helper's refusal wording, not this catalogue.

Why: this operation is how a client discovers what Resource Explorer can index. A client that enumerates it to validate a resource-type filter, to build a type picker, or to decide whether a CloudFormation type is searchable gets a false negative for every omitted type — an apprunner:connection, appstream:application, backup-gateway:hypervisor, bedrock:agent or bedrock-agentcore:runtime filter looks unsupported and is rejected or silently dropped before a Search is ever issued — and a false positive for every surplus type, which it will then fail to find anything of. A client joining CFNResourceTypes back to a stack's resources finds no mapping for a logically air-gapped backup vault, because that CFN identifier appears nowhere in the catalogue. Clients that index positionally or diff two pages see almost every entry past index 14 attributed to the wrong service.

Fix: the static catalogue data table behind the handler — not the serializer and not the pagination logic, both of which behave correctly. crate::state::supported_types::CATALOGUE must be reconciled against the published catalogue as a SET: add the missing rows with their own Service / ResourceType / CFNResourceTypes, drop the rows AWS does not publish, give backup:backup-vault both of its CFN identifiers, and keep the ascending-ResourceType ordering the table's own is_sorted invariant asserts so pagination over the catalogue stays stable.

Traces: resource-explorer-2-catalog-list-supported-resource-types#task#1.

## Evidence
Replay of fixture resource-explorer-2-catalog-list-supported-resource-types, step task#1 (service resource-explorer-2, operation ListSupportedResourceTypes, verdict mismatch, expected_status 200, actual_status 200, affected_count 1, stub_path empty, owned_by empty).

Status and envelope agree; ResourceTypes membership does not. Element-level divergences reported by the replay:

  $.ResourceTypes[33]  expected {Service: apprunner,         ResourceType: apprunner:connection}
                       got      {Service: appmesh,           ResourceType: appmesh:mesh/virtualRouter,      CFNResourceTypes: [AWS::AppMesh::VirtualRouter]}
  $.ResourceTypes[36]  expected {Service: appstream,         ResourceType: appstream:app-block,             CFNResourceTypes: [AWS::AppStream::AppBlock]}
                       got      {Service: apprunner,         ResourceType: apprunner:autoscalingconfiguration, CFNResourceTypes: [AWS::AppRunner::AutoScalingConfiguration]}
  $.ResourceTypes[37]  expected {Service: appstream,         ResourceType: appstream:application,           CFNResourceTypes: [AWS::AppStream::Application]}
                       got      {Service: apprunner,         ResourceType: apprunner:observabilityconfiguration, CFNResourceTypes: [AWS::AppRunner::ObservabilityConfiguration]}
  $.ResourceTypes[48]  expected {Service: backup-gateway,    ResourceType: backup-gateway:hypervisor,      CFNResourceTypes: [AWS::BackupGateway::Hypervisor]}
                       got      {Service: athena,            ResourceType: athena:workgroup,               CFNResourceTypes: [AWS::Athena::WorkGroup]}
  $.ResourceTypes[50]  expected {Service: backup,            ResourceType: backup:backup-vault,            CFNResourceTypes: [AWS::Backup::LogicallyAirGappedBackupVault, AWS::Backup::BackupVault]}
                       got      {Service: autoscaling,       ResourceType: autoscaling:autoScalingGroup,    CFNResourceTypes: [AWS::AutoScaling::AutoScalingGroup]}
  $.ResourceTypes[56]  expected {Service: bedrock-agentcore,  ResourceType: bedrock-agentcore:runtime,       CFNResourceTypes: [AWS::BedrockAgentCore::Runtime]}
                       got      {Service: batch,             ResourceType: batch:compute-environment,      CFNResourceTypes: [AWS::Batch::ComputeEnvironment]}
  $.ResourceTypes[57]  expected {Service: bedrock,           ResourceType: bedrock:agent,                  CFNResourceTypes: [AWS::Bedrock::Agent]}
                       got      {Service: batch,             ResourceType: batch:job-definition,           CFNResourceTypes: [AWS::Batch::JobDefinition...]}

The divergence key lists ~380 diverging indices spanning $.ResourceTypes[14] through $.ResourceTypes[650] of a ~651-element list — consistent with a small number of membership differences shifting the tail, not with independent per-index faults.

Offset evidence for the surplus rows: the emulator's own table (services/service-com-amazonaws-resourceexplorer2-resourceexplorer/src/state/supported_types.rs, CATALOGUE, lines 91-209) places appmesh:mesh/virtualRouter at index 33 and its first apprunner row (apprunner:autoscalingconfiguration) at index 36, while the recording already has apprunner:connection at index 33. Since the emulator sorts every appmesh row before every apprunner row, its list is three to four positions behind the recording at that point, which requires rows present in the emulator and absent from the recording somewhere in indices 0..35.

Omission evidence: the same table's apprunner block (lines 176-185) lists autoscalingconfiguration, observabilityconfiguration, service, vpcconnector and no connection; its appstream block (lines 186-188) lists fleet, image-builder, stack and no app-block or application; and backup:backup-vault (line 208) is written with the single CFN type AWS::Backup::BackupVault.

Handler/model basis: services/service-com-amazonaws-resourceexplorer2-resourceexplorer/src/ops/list_supported_resource_types.rs maps every CATALOGUE row straight into SupportedResourceType and pages it through crate::state::paginate — the mapping and pagination are faithful, so the wrong answer comes entirely from the data table. smithy_query(operation=ListSupportedResourceTypes): output {ResourceTypes: ResourceTypeList, NextToken: String}; http POST /ListSupportedResourceTypes code 200; paginated inputToken=NextToken pageSize=MaxResults outputToken=NextToken items=ResourceTypes; MaxResults @range 1..1000; errors AccessDeniedException(403) InternalServerException(500) ThrottlingException(429) ValidationException(400). The catalogue's member values are not modeled, so their expected contents come from the recording.

## Steps to Reproduce
1. Boot the emulator from this checkout; resource-explorer-2 answers (/__admin/health 200 and the data listener accepts).
2. Replay fixture resource-explorer-2-catalog-list-supported-resource-types, step task#1 — i.e. POST /ListSupportedResourceTypes to the resource-explorer-2 endpoint with an empty body (no MaxResults, no NextToken), signed for any region/account.
3. The response is 200. Collect ResourceTypes and project each element to its ResourceType string.
4. Search that projection for identifiers AWS publishes: apprunner:connection, appstream:app-block, appstream:application, backup-gateway:hypervisor, bedrock-agentcore:runtime, bedrock:agent. Each is absent. Equivalently, filter ResourceTypes to Service == "backup-gateway" or Service == "bedrock-agentcore": AWS returns entries, the emulator returns none.
5. Find the backup:backup-vault element: the emulator reports CFNResourceTypes [AWS::Backup::BackupVault]; AWS reports [AWS::Backup::LogicallyAirGappedBackupVault, AWS::Backup::BackupVault].
6. Diff the projection against the recorded response AS SETS, both ways: the emulator-only side names the surplus rows (they sit before the apprunner block, which is why the emulator's index 33 holds appmesh:mesh/virtualRouter where the recording holds apprunner:connection).
7. Compare element-wise against the recorded response: the first divergence is at index 14 and, because of the membership differences, nearly every later index is attributed to the wrong service.
8. Expected: every type AWS publishes present exactly once with its own Service / ResourceType / CFNResourceTypes triple, no extra types, in the recording's Service-then-ResourceType order, so both a set diff and a positional comparison against the recording agree.
