Issue-Source: trace-sweep-divergence
Issue-Trace: opensearch-domain-lifecycle-and-config-inspection
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: opensearch-domain-lifecycle-and-config-inspection
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: es|DescribeDomain|2xx->2xx|$.DomainStatus.ChangeProgressDetails.ConfigChangeStatus
Issue-Key: es|DescribeDomain|2xx->2xx|$.DomainStatus.DomainProcessingStatus
Issue-Key: es|DescribeDomain|2xx->2xx|$.DomainStatus.Endpoint
Issue-Key: es|DescribeDomain|2xx->2xx|$.DomainStatus.ModifyingProperties[*]
Issue-Key: es|DescribeDomain|2xx->2xx|$.DomainStatus.Processing
Issue-Key: es|DescribeDomains|2xx->2xx|$.DomainStatusList[*]
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.AIMLOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.AccessPolicies.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.AdvancedOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.AdvancedSecurityOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.AutomatedSnapshotPauseOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.ChangeProgressDetails.ConfigChangeStatus
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.ClusterConfig.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.DeploymentStrategyOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.DomainEndpointOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.EBSOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.EncryptionAtRestOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.EngineMode.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.EngineVersion.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.IPAddressType.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.ModifyingProperties[*]
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.NodeToNodeEncryptionOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.OffPeakWindowOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.SnapshotOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.SoftwareUpdateOptions.Status.State
Issue-Key: es|DescribeDomainConfig|2xx->2xx|$.DomainConfig.UseCase.Status.State
Issue-Key: es|DescribeDomainChangeProgress|2xx->2xx|$.ChangeProgressStatus.CompletedProperties[*]
Issue-Key: es|DescribeDomainChangeProgress|2xx->2xx|$.ChangeProgressStatus.ConfigChangeStatus
Issue-Key: es|DescribeDomainChangeProgress|2xx->2xx|$.ChangeProgressStatus.Status
Issue-Key: es|DescribeDomainHealth|2xx->2xx|$.ClusterHealth
Issue-Key: es|DescribeDomainHealth|2xx->2xx|$.DomainState
Issue-Key: es|DescribeDomainHealth|2xx->2xx|$.EnvironmentInformation
Issue-Key: es|DescribeDomainHealth|2xx->2xx|$.TotalShards
Issue-Key: es|DescribeDomainHealth|2xx->2xx|$.TotalUnAssignedShards
Issue-Key: es|DescribeDomainNodes|4xx->2xx|$.message
Issue-Key: es|DescribeDomainNodes|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: es|DescribeDomainNodes|4xx->2xx|status
Issue-Key: es|CreateDomain|2xx->2xx|$.DomainStatus.DomainProcessingStatus
Issue-Key: es|CreateDomain|2xx->2xx|$.DomainStatus.Endpoint
Issue-Key: es|CreateDomain|2xx->2xx|$.DomainStatus.ModifyingProperties[*]
Issue-Key: es|CreateDomain|2xx->2xx|$.DomainStatus.Processing
Issue-Key: es|CreateDomain|2xx->2xx|$.DomainStatus.ServiceSoftwareOptions.CurrentVersion
Issue-Related: 20261126T155222Z-es-instance-type-catalog-ordering-and-service-software.md
Issue-Related: 20261127T052939Z-es-2-net-new-causes-describeinsightdetails-answers-200.md
Issue-Related: 20261128T130027Z-es-createdomain-reports-changeprogressdetails-configchangestatus-pending-where-aws.md
Issue-Commit: 05965da852462d1b6c894025d6d2718496f48b5e

# es domain configuration changes settle instantly, so no in-progress state is ever observable (7 causes)

> _Note: this issue was identified against the code base at commit `05965da852462d1b6c894025d6d2718496f48b5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDomain

## Description
SEVEN root causes, all one shared fault seen through seven different reads of the OpenSearch/Elasticsearch control plane (service token `es`, Smithy service com.amazonaws.opensearch#AmazonOpenSearchService): a domain creation or configuration change is applied SYNCHRONOUSLY and settled before the response is written, so the service's in-progress projection never exists. Every read that AWS answers out of that projection (DomainProcessingStatus, ChangeProgressDetails.ConfigChangeStatus, ModifyingProperties, the per-option Status.State, PendingProperties, domain health, node information) is answered as if the change had already completed. A fixer MUST close all SEVEN causes before submitting.

Cause 1 of 7: DescribeDomain reports a settled domain immediately after a configuration change is accepted.
AWS: Smithy com.amazonaws.opensearch#DescribeDomain - GET /2021-01-01/opensearch/domain/{DomainName}, success 200, output DomainStatus @required. While a change is in flight DomainStatus.DomainProcessingStatus -> DomainProcessingStatusType (values Creating, Active, Modifying, UpgradingEngineVersion, UpdatingServiceSoftware, Isolated, Deleting) is NOT Active, DomainStatus.ChangeProgressDetails.ConfigChangeStatus -> ConfigChangeStatus (values Pending, Initializing, Validating, ValidationFailed, ApplyingChanges, Completed, PendingUserInput, Cancelled) is one of the pre-terminal values, DomainStatus.ModifyingProperties -> list of ModifyingProperties{Name, ActiveValue, PendingValue, ValueType -> PropertyValueType PLAIN_TEXT|STRINGIFIED_JSON} carries one entry per property being modified (doc: "Information about the domain properties that are currently being modified"), and DomainStatus.Endpoint is NOT yet published for a domain that is still being created. The recording shows ConfigChangeStatus 'Pending', DomainProcessingStatus 'Creating', Endpoint absent and a ModifyingProperties list of 36 entries (one per property: AIMLOptions.NaturalLanguageQueryGenerationOptions, AIMLOptions.S3VectorsEngine, AIMLOptions.ServerlessVectorAcceleration, AccessPolicies, AdvancedOptions, AdvancedSecurityOptions.*, ... each with ActiveValue '' and the PendingValue rendered per ValueType).
Emulator: answers 200 but reports ConfigChangeStatus 'Completed', DomainProcessingStatus 'Active', ModifyingProperties absent (None), and an Endpoint already published. (The Endpoint's host:port and the $.DomainStatus.ServiceSoftwareOptions.CurrentVersion entry that also appears in this cluster's key are NOT part of this finding: the address is environment-specific, and the release stamp is already owned by open issue 20261126T155222Z-es-instance-type-catalog-ordering-and-service-software.md. The requirement here is that Endpoint is UNSET while the domain is still Creating, not what the address spells.)
Why: every waiter is built on these members. A client that submits UpdateDomainConfig and polls DescribeDomain until DomainProcessingStatus leaves Modifying/Creating sees Active on the first poll and proceeds against a domain AWS would still be building; a client that inspects ModifyingProperties to show what is changing sees nothing changing; a client that connects to Endpoint as soon as it appears gets an address AWS would not have published yet.
Fix: the domain lifecycle in the opensearch service crate's state module must keep an in-progress change record (change id, initiating principal, per-property active/pending values, config-change status) from the moment Create/UpdateDomainConfig is accepted until the change is settled, and the DescribeDomain projection must render DomainProcessingStatus, ChangeProgressDetails, ModifyingProperties, Processing and Endpoint from it.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#2 (service es, verdict mismatch, 200 -> 200).

Cause 2 of 7: DescribeDomains answers the same settled projection for the batch read.
AWS: Smithy com.amazonaws.opensearch#DescribeDomains - POST /2021-01-01/opensearch/domain-info, output DomainStatusList @required, whose elements are the SAME DomainStatus structure as cause 1, so an in-flight domain appears in the list with its pre-terminal ChangeProgressDetails, its ModifyingProperties and no Endpoint. The recording's DomainStatusList[0] carries ChangeProgressDetails{ChangeId, ConfigChangeStatus 'Pending', InitiatedBy 'CUSTOMER', StartTime, LastUpdatedTime} for the domain under change.
Emulator: DomainStatusList[0] does not match the recorded element at all - the replay reports the whole element as missing/divergent - because it is rendered from the same settled state as cause 1.
Why: console-style and multi-domain clients read fleet state through DescribeDomains; they classify every domain as steady-state and never show or wait on a change that is in progress.
Fix: the DescribeDomains handler must project each domain through the SAME in-progress-aware DomainStatus projection cause 1 asks for, not a second settled renderer.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#3 (service es, operation DescribeDomains, verdict mismatch, 200 -> 200).

Cause 3 of 7: DescribeDomainConfig reports every option's Status.State as Active while the change is in flight.
AWS: Smithy com.amazonaws.opensearch#DescribeDomainConfig - GET /2021-01-01/opensearch/domain/{DomainName}/config, output DomainConfig @required. Each option container (ClusterConfig, EBSOptions, AccessPolicies, AdvancedOptions, AdvancedSecurityOptions, AIMLOptions, AutomatedSnapshotPauseOptions, DeploymentStrategyOptions, DomainEndpointOptions, EncryptionAtRestOptions, EngineMode, EngineVersion, IPAddressType, NodeToNodeEncryptionOptions, OffPeakWindowOptions, SnapshotOptions, SoftwareUpdateOptions, UseCase) carries an OptionStatus whose State is Processing while that option's new value is being applied and Active only once applied; DomainConfig.ChangeProgressDetails.ConfigChangeStatus and DomainConfig.ModifyingProperties behave as in cause 1. The recording shows State 'Processing' on all 14 touched option containers, ConfigChangeStatus 'Pending' and a populated ModifyingProperties list.
Emulator: answers 200 with State 'Active' on every one of those containers, ConfigChangeStatus 'Completed' and ModifyingProperties absent.
Why: Processing vs Active on a per-option status is exactly how a client decides whether the value it just submitted is live; the emulator reports an unapplied value as live, so drift detectors and change-confirmation logic accept a configuration that is not in effect yet.
Fix: the DescribeDomainConfig projection must derive each OptionStatus.State (and the config's ChangeProgressDetails/ModifyingProperties) from the in-progress change record, marking only the options not touched by the pending change as Active.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#4 (service es, operation DescribeDomainConfig, verdict mismatch, 200 -> 200).

Cause 4 of 7: DescribeDomainChangeProgress reports the change's properties as COMPLETED instead of PENDING.
AWS: Smithy com.amazonaws.opensearch#DescribeDomainChangeProgress - output ChangeProgressStatus -> ChangeProgressStatusDetails{ChangeId, StartTime, Status -> OverallChangeStatus, PendingProperties -> StringList ("the list of properties in the domain configuration change that are still pending"), CompletedProperties -> StringList ("the list of properties in the domain configuration change that have completed"), TotalNumberOfStages, ChangeProgressStages, LastUpdatedTime, ConfigChangeStatus, InitiatedBy, ...}. For a change that has only just been accepted the properties are listed under PendingProperties, CompletedProperties is empty, and ConfigChangeStatus/Status are pre-terminal. The recording shows 32 entries under PendingProperties and none under CompletedProperties.
Emulator: answers 200 with all 32 entries under CompletedProperties (rendered '<Name> : <value>', e.g. 'AccessPolicies : {...}', 'ClusterConfig.DedicatedMasterCount : '), nothing under PendingProperties, and the matching ConfigChangeStatus/Status terminal values.
Why: this operation exists only to report progress; with the two lists swapped a progress bar reads 100% at t=0 and a client that waits for PendingProperties to drain never waits at all. The empty-value rendering ('ClusterConfig.DedicatedMasterCount : ') also shows unset properties being listed as changed.
Fix: the DescribeDomainChangeProgress handler must partition the change record's properties into PendingProperties/CompletedProperties by per-property application state and set Status/ConfigChangeStatus from the record, instead of emitting the whole set as completed.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#5 (service es, operation DescribeDomainChangeProgress, verdict mismatch, 200 -> 200).

Cause 5 of 7: DescribeDomainHealth reports a healthy, fully measured cluster for a domain that is still processing.
AWS: Smithy com.amazonaws.opensearch#DescribeDomainHealth - GET /2021-01-01/opensearch/domain/{DomainName}/health, output DomainState -> DomainState (Active|Processing|NotAvailable), ClusterHealth -> DomainHealth (Red|Yellow|Green|NotAvailable), TotalShards and TotalUnAssignedShards -> NumberOfShards @pattern ^((\d+)|(NotAvailable))$, EnvironmentInformation -> EnvironmentInfoList. The pattern is the contract that these counters have a distinguished 'NotAvailable' spelling: while the domain is Processing the cluster cannot be measured, so ClusterHealth, TotalShards and TotalUnAssignedShards are 'NotAvailable' and EnvironmentInformation is unset. The recording shows DomainState 'Processing', ClusterHealth 'NotAvailable', TotalShards 'NotAvailable', TotalUnAssignedShards 'NotAvailable' and no EnvironmentInformation.
Emulator: answers 200 with DomainState 'Active', ClusterHealth 'Green', TotalShards '0', TotalUnAssignedShards '0' and a populated EnvironmentInformation (one AvailabilityZoneInformation entry with counts).
Why: '0' and 'NotAvailable' are opposite statements - one says the cluster was measured and has no shards, the other says it could not be measured. A health dashboard or a readiness gate reads a domain mid-change as a healthy green cluster with zero unassigned shards and stops waiting.
Fix: the DescribeDomainHealth handler must answer from the domain's processing state: while a change is in flight emit DomainState Processing with the NumberOfShards/NumberOfNodes members spelled 'NotAvailable', ClusterHealth NotAvailable and EnvironmentInformation unset.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#7 (service es, operation DescribeDomainHealth, verdict mismatch, 200 -> 200).

Cause 6 of 7: DescribeDomainNodes answers 200 with node information for a domain whose nodes cannot be read yet, instead of the modeled 424 refusal.
AWS: Smithy com.amazonaws.opensearch#DescribeDomainNodes - GET /2021-01-01/opensearch/domain/{DomainName}/nodes, modeled errors BaseException(400, defaulted), DependencyFailureException(424), DisabledOperationException(409), ResourceNotFoundException(409), ValidationException(400), InternalException(500). DependencyFailureException is documented as "an exception for when a failure in one of the dependencies results in the service being unable to fetch details about the resource" - exactly the case for a domain that is still being built. The recording shows HTTP 424, header x-amzn-errortype 'DependencyFailureException' and message 'The node information is not available now, please try again later.' - that whole sentence is FIXED text with no variable part.
Emulator: answers HTTP 200 with a DomainNodesStatusList and no error body at all ($.message and $headers.x-amzn-errortype both missing).
Why: a client gets a node inventory for a cluster that has no nodes yet, and never exercises the documented retry path; code that branches on 424-then-retry is dead against the emulator, and node-count assertions pass on fabricated data.
Fix: the DescribeDomainNodes handler must refuse with DependencyFailureException (424, errortype DependencyFailureException, that fixed message) while the domain's node information is not available, and serve the list only for a domain whose nodes exist.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#8 (service es, operation DescribeDomainNodes, verdict mismatch, expected 424 got 200).

Cause 7 of 7: CreateDomain's own reply reports a domain that is already Active (and, after a cancel, carries the cancelled change's status) instead of an initializing one.
AWS: Smithy com.amazonaws.opensearch#CreateDomain - POST /2021-01-01/opensearch/domain, success 200, output DomainStatus (same structure as cause 1). The reply to a create describes a domain that has just started: ChangeProgressDetails.ConfigChangeStatus 'Initializing', DomainProcessingStatus 'Creating', Endpoint unset and ModifyingProperties carrying the properties being established.
Emulator: answers 200 with ConfigChangeStatus 'Cancelled' - it reuses the state left by the preceding CancelDomainConfigChange call in the same fixture instead of opening a new change record for the new domain - DomainProcessingStatus 'Active', an Endpoint already published and ModifyingProperties absent.
Why: the create response is the first thing a client sees; it reports a brand-new domain as both already Active and carrying another change's Cancelled status, so creation waiters exit immediately and any logic keyed on the new domain's ChangeId/ConfigChangeStatus reads a foreign change.
Fix: CreateDomain must open a fresh in-progress change record for the new domain (ConfigChangeStatus Initializing, DomainProcessingStatus Creating, Endpoint unset, ModifyingProperties populated) rather than projecting the account's last change state.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#14 (service es, operation CreateDomain, verdict mismatch, 200 -> 200).

Related open issues that do NOT cover these clusters: 20261130T024358Z-logs-opensearch-opensearch-createdomain-settles-instantly-describedomain-reports-processing-false.md describes the same instant-settling fault but is filed for the `opensearch` service token from a behavioral suite and carries no replay key for these wire steps; 20261129T215902Z-opensearch-the-wall-clock-domain-work-window-costs-5b8296.md concerns a wall-clock DOMAIN_WORK window, i.e. transitions that are too SLOW to observe, the opposite of the instant settling reported here. The replay reports all seven clusters with owned_by empty.

## Evidence
All seven clusters are replay verdict 'mismatch', service 'es', stub_path empty, owned_by empty (net-new), trace set simparity-wire-aws-v1, emulator_up true.

1) fixture opensearch-domain-lifecycle-and-config-inspection, step task#2 - DescribeDomain, expected_status 200, actual_status 200, affected_count 1:
   $.DomainStatus.ChangeProgressDetails.ConfigChangeStatus: value_mismatch (expected 'Pending', got 'Completed')
   $.DomainStatus.DomainProcessingStatus: value_mismatch (expected 'Creating', got 'Active')
   $.DomainStatus.Endpoint: type_mismatch (expected None, got a published address)
   $.DomainStatus.ModifyingProperties[0..35]: missing (expected e.g. {'Name': 'AIMLOptions.NaturalLanguageQueryGenerationOptions', 'ActiveValue': '', 'PendingValue': '{"CurrentState":"NOT_ENABLED","DesiredState":"DISABLED"}', 'ValueType': 'STRINGIFIED_JSON'} and {'Name': 'AdvancedSecurityOptions.AnonymousAuthEnabled', 'ActiveValue': '', 'PendingValue': 'false', 'ValueType': 'PLAIN_TEXT'}, got None)
   divergence_key: service=es|DescribeDomain|status=200->200|keys=$.DomainStatus.ChangeProgressDetails.ConfigChangeStatus,$.DomainStatus.DomainProcessingStatus,$.DomainStatus.Endpoint,$.DomainStatus.ModifyingProperties[0..35],$.DomainStatus.Processing,$.DomainStatus.ServiceSoftwareOptions.CurrentVersion

2) fixture opensearch-domain-lifecycle-and-config-inspection, step task#3 - DescribeDomains, 200 -> 200, affected_count 1:
   $.DomainStatusList[0]: missing (expected the in-flight element, which carries 'ChangeProgressDetails': {'ChangeId': <guid>, 'ConfigChangeStatus': 'Pending', 'InitiatedBy': 'CUSTOMER', 'StartTime': <ts>, 'LastUpdatedTime': <ts>, 'Message': None})
   divergence_key: service=es|DescribeDomains|status=200->200|keys=$.DomainStatusList[0]

3) fixture opensearch-domain-lifecycle-and-config-inspection, step task#4 - DescribeDomainConfig, 200 -> 200, affected_count 1:
   $.DomainConfig.{AIMLOptions,AccessPolicies,AdvancedOptions,AdvancedSecurityOptions,AutomatedSnapshotPauseOptions,ClusterConfig,DeploymentStrategyOptions,DomainEndpointOptions,EBSOptions,EncryptionAtRestOptions,EngineMode,EngineVersion,IPAddressType,NodeToNodeEncryptionOptions,OffPeakWindowOptions,SnapshotOptions,SoftwareUpdateOptions,UseCase}.Status.State: value_mismatch (expected 'Processing', got 'Active')
   $.DomainConfig.ChangeProgressDetails.ConfigChangeStatus: value_mismatch (expected 'Pending', got 'Completed')
   $.DomainConfig.ModifyingProperties[0..35]: missing (expected populated, got None)
   divergence_key: service=es|DescribeDomainConfig|status=200->200|keys=$.DomainConfig.*.Status.State,$.DomainConfig.ChangeProgressDetails.ConfigChangeStatus,$.DomainConfig.ModifyingProperties[0..35]

4) fixture opensearch-domain-lifecycle-and-config-inspection, step task#5 - DescribeDomainChangeProgress, 200 -> 200, affected_count 1:
   $.ChangeProgressStatus.CompletedProperties[0..31]: extra (expected None, got 'AIMLOptions.NaturalLanguageQueryGenerationOptions : {"CurrentState":"NOT_ENABLED","DesiredState":"DISABLED"}', 'AccessPolicies : {...}', 'EBSOptions : {"EBSEnabled":true,"Iops":3000,"Throughput":125,"VolumeSize":10,"VolumeType":"gp3"}', 'ClusterConfig.DedicatedMasterCount : ', ...)
   $.ChangeProgressStatus.PendingProperties[0..31]: diverged (the recording lists the properties HERE)
   $.ChangeProgressStatus.ConfigChangeStatus and $.ChangeProgressStatus.Status: diverged
   divergence_key: service=es|DescribeDomainChangeProgress|status=200->200|keys=$.ChangeProgressStatus.CompletedProperties[0..31],$.ChangeProgressStatus.PendingProperties[0..31],$.ChangeProgressStatus.ConfigChangeStatus,$.ChangeProgressStatus.Status

5) fixture opensearch-domain-lifecycle-and-config-inspection, step task#7 - DescribeDomainHealth, 200 -> 200, affected_count 1:
   $.ClusterHealth: value_mismatch (expected 'NotAvailable', got 'Green')
   $.DomainState: value_mismatch (expected 'Processing', got 'Active')
   $.EnvironmentInformation: type_mismatch (expected None, got [{'AvailabilityZoneInformation': [{'AvailabilityZoneName': 'us-west-2a', 'ZoneStatus': 'Active', 'ConfiguredDataNodeCount': '1', 'AvailableDataNodeCount': '1', 'TotalShards': '0', 'TotalUnAssignedShards': '0'}]}])
   $.TotalShards: value_mismatch (expected 'NotAvailable', got '0')
   $.TotalUnAssignedShards: value_mismatch (expected 'NotAvailable', got '0')
   divergence_key: service=es|DescribeDomainHealth|status=200->200|keys=$.ClusterHealth,$.DomainState,$.EnvironmentInformation,$.TotalShards,$.TotalUnAssignedShards

6) fixture opensearch-domain-lifecycle-and-config-inspection, step task#8 - DescribeDomainNodes, expected_status 424, actual_status 200, affected_count 1:
   status: expected 424, got 200
   $.message: missing (expected 'The node information is not available now, please try again later.', got None)
   $headers.x-amzn-errortype: missing (expected 'DependencyFailureException', got None)
   divergence_key: service=es|DescribeDomainNodes|status=424->200|keys=$.message,$headers.x-amzn-errortype,status
   Required refusal: HTTP 424, x-amzn-errortype DependencyFailureException, message exactly 'The node information is not available now, please try again later.' (all fixed text).

7) fixture opensearch-domain-lifecycle-and-config-inspection, step task#14 - CreateDomain, 200 -> 200, affected_count 1:
   $.DomainStatus.ChangeProgressDetails.ConfigChangeStatus: value_mismatch (expected 'Initializing', got 'Cancelled')
   $.DomainStatus.DomainProcessingStatus: value_mismatch (expected 'Creating', got 'Active')
   $.DomainStatus.Endpoint: type_mismatch (expected None, got a published address)
   $.DomainStatus.ModifyingProperties[0..35]: missing (expected populated, got None)
   divergence_key: service=es|CreateDomain|status=200->200|keys=$.DomainStatus.ChangeProgressDetails.ConfigChangeStatus,$.DomainStatus.DomainProcessingStatus,$.DomainStatus.Endpoint,$.DomainStatus.ModifyingProperties[0..35],$.DomainStatus.Processing,$.DomainStatus.ServiceSoftwareOptions.CurrentVersion

Smithy grounding (smithy_query, model_path services/service-com-amazonaws-opensearch-amazonopensearchservice/smithy-model/com-amazonaws-opensearch-amazonopensearchservice.json):
  DomainProcessingStatusType enum = [Creating, Active, Modifying, UpgradingEngineVersion, UpdatingServiceSoftware, Isolated, Deleting]
  ConfigChangeStatus enum = [Pending, Initializing, Validating, ValidationFailed, ApplyingChanges, Completed, PendingUserInput, Cancelled]
  DomainState enum = [Active, Processing, NotAvailable]; DomainHealth enum = [Red, Yellow, Green, NotAvailable]
  ModifyingProperties{Name, ActiveValue, PendingValue, ValueType -> PropertyValueType}
  ChangeProgressStatusDetails{ChangeId, StartTime, Status, PendingProperties, CompletedProperties, TotalNumberOfStages, ChangeProgressStages, LastUpdatedTime, ConfigChangeStatus, InitiatedBy, ...}
  DescribeDomainHealth output: NumberOfShards/NumberOfNodes/NumberOfAZs members all @pattern ^((\d+)|(NotAvailable))$
  DescribeDomainNodes: GET /2021-01-01/opensearch/domain/{DomainName}/nodes, errors include DependencyFailureException httpError 424 ('a failure in one of the dependencies results in the service being unable to fetch details about the resource')

Excluded as non-defects: the literal Endpoint 'host:port' text and the $.DomainStatus.ServiceSoftwareOptions.CurrentVersion release stamp (owned by 20261126T155222Z-es-instance-type-catalog-ordering-and-service-software.md); only the PRESENCE of Endpoint while the domain is Creating is filed here.

## Steps to Reproduce
1. git clone the repo, build and boot the emulator from this checkout, and point an `es`/opensearch client at the data listener.
2. Replay fixture opensearch-domain-lifecycle-and-config-inspection from its first step so the domain and its pending configuration change exist.
3. Cause 1 - step task#2: GET /2021-01-01/opensearch/domain/<DomainName> right after the UpdateDomainConfig in the fixture. Assert DomainStatus.DomainProcessingStatus is a non-Active DomainProcessingStatusType, ChangeProgressDetails.ConfigChangeStatus == 'Pending', ModifyingProperties has one entry per modified property, and Endpoint is UNSET. The emulator answers Active / Completed / no ModifyingProperties / an Endpoint.
4. Cause 2 - step task#3: POST /2021-01-01/opensearch/domain-info for the same domain and diff DomainStatusList[0] against the recorded element (its ChangeProgressDetails must carry ConfigChangeStatus 'Pending', InitiatedBy 'CUSTOMER').
5. Cause 3 - step task#4: GET /2021-01-01/opensearch/domain/<DomainName>/config and assert every touched option container's Status.State == 'Processing' (the emulator says 'Active'), ChangeProgressDetails.ConfigChangeStatus == 'Pending', ModifyingProperties populated.
6. Cause 4 - step task#5: GET the domain's change progress and assert the 32 changed properties are listed under ChangeProgressStatus.PendingProperties with CompletedProperties empty; the emulator inverts the two lists.
7. Cause 5 - step task#7: GET /2021-01-01/opensearch/domain/<DomainName>/health and assert DomainState 'Processing', ClusterHealth 'NotAvailable', TotalShards 'NotAvailable', TotalUnAssignedShards 'NotAvailable', EnvironmentInformation unset; the emulator answers Active / Green / '0' / '0' / a populated list.
8. Cause 6 - step task#8: GET /2021-01-01/opensearch/domain/<DomainName>/nodes and assert HTTP 424 with x-amzn-errortype DependencyFailureException and message 'The node information is not available now, please try again later.'; the emulator answers 200 with a node list.
9. Cause 7 - step task#14: POST /2021-01-01/opensearch/domain (CreateDomain) after the fixture's CancelDomainConfigChange and assert the reply's ChangeProgressDetails.ConfigChangeStatus == 'Initializing', DomainProcessingStatus == 'Creating', Endpoint unset, ModifyingProperties populated; the emulator answers 'Cancelled' / 'Active' / an Endpoint / none.
10. Re-replay ALL SEVEN steps - opensearch-domain-lifecycle-and-config-inspection#task#2, #task#3, #task#4, #task#5, #task#7, #task#8 and #task#14 - and confirm every one passes before submitting.
