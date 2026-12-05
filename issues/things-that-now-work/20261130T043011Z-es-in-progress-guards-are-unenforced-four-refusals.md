Issue-Source: trace-sweep-divergence
Issue-Trace: opensearch-domain-lifecycle-and-config-inspection
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: opensearch-domain-lifecycle-and-config-inspection opensearch-domain-lifecycle-workflow opensearch-domain-version-capacity-and-software-update-management
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: es|UpdateDomainConfig|4xx->2xx|$.message
Issue-Key: es|UpdateDomainConfig|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: es|UpdateDomainConfig|4xx->2xx|status
Issue-Key: es|CancelDomainConfigChange|4xx->2xx|$.message
Issue-Key: es|CancelDomainConfigChange|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: es|CancelDomainConfigChange|4xx->2xx|status
Issue-Key: es|ListDomainMaintenances|4xx->2xx|$.message
Issue-Key: es|ListDomainMaintenances|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: es|ListDomainMaintenances|4xx->2xx|status
Issue-Key: es|UpgradeDomain|4xx->2xx|$.message
Issue-Key: es|UpgradeDomain|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: es|UpgradeDomain|4xx->2xx|status
Issue-Key: es|GetUpgradeStatus|2xx->2xx|$.StepStatus
Issue-Key: es|GetUpgradeStatus|2xx->2xx|$.UpgradeName
Issue-Key: es|GetUpgradeStatus|2xx->2xx|$.UpgradeStep
Issue-Key: es|GetUpgradeHistory|2xx->2xx|$.UpgradeHistories[*]
Issue-Key: es|RollbackServiceSoftwareUpdate|4xx->2xx|$.message
Issue-Key: es|RollbackServiceSoftwareUpdate|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: es|RollbackServiceSoftwareUpdate|4xx->2xx|status
Issue-Commit: 05965da852462d1b6c894025d6d2718496f48b5e

# es in-progress guards are unenforced: four refusals never fire and a refused upgrade is recorded anyway (7 causes)

> _Note: this issue was identified against the code base at commit `05965da852462d1b6c894025d6d2718496f48b5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateDomainConfig

## Description
SEVEN root causes on the OpenSearch/Elasticsearch control plane (service token `es`, Smithy service com.amazonaws.opensearch#AmazonOpenSearchService). Four operations that AWS REFUSES when the domain already has work in flight (or when the addressed resource does not exist) are accepted with HTTP 200 and no error body; two reads then publish the state that the refused call should never have created; and one list read serves a 200 where AWS answers a not-found refusal. Every cluster is a missing-refusal fault: the status, the x-amzn-errortype header and the message are all absent. A fixer MUST close all SEVEN causes before submitting.

Cause 1 of 7: UpdateDomainConfig accepts a VERBOSE dry run while the domain has ongoing activity, instead of refusing it.
AWS: Smithy com.amazonaws.opensearch#UpdateDomainConfig - POST /2021-01-01/opensearch/domain/{DomainName}/config, input DryRun -> DryRun (boolean) and DryRunMode -> DryRunMode (enum; the verbose mode runs the full validation pass), output DomainConfig @required plus DryRunResults and DryRunProgressStatus; modeled errors BaseException(400, defaulted), ValidationException(400), InvalidTypeException(409), LimitExceededException(409), ResourceNotFoundException(409), InternalException(500). A verbose dry run cannot be computed while another change is being applied to the domain: the recording shows HTTP 400 with header x-amzn-errortype 'BaseException' and message 'Verbose Dry Run cannot be performed at this time due to ongoing activities on the domain' - the whole sentence is FIXED text with no variable part.
Emulator: answers HTTP 200 with a DomainConfig body and no error ($.message and $headers.x-amzn-errortype missing). The cluster covers two steps of the fixture (task#10 and task#12), i.e. the guard is absent on every verbose dry run, not just one.
Why: a client uses a verbose dry run to decide whether to submit a change; against the emulator it receives a dry-run result computed on a domain that is mid-change, so it submits a change AWS would have made it wait for, and the documented back-off branch is never taken.
Fix: the UpdateDomainConfig handler must gate the verbose dry-run path on the domain's in-progress change state and refuse with BaseException (400, errortype BaseException, that fixed message) while a change is in flight.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#10 (service es, verdict mismatch, expected 400 got 200; the same cluster also covers #task#12).

Cause 2 of 7: CancelDomainConfigChange is accepted for a domain that is not in a cancellable state.
AWS: Smithy com.amazonaws.opensearch#CancelDomainConfigChange - POST /2021-01-01/opensearch/domain/{DomainName}/config/cancel, output {CancelledChangeIds, CancelledChangeProperties, DryRun}; modeled errors BaseException(400, defaulted), ValidationException(400), DisabledOperationException(409), ResourceNotFoundException(409), InternalException(500). A change can only be cancelled while the domain is in a cancellable processing state - per DomainProcessingStatusType, Modifying or UpdatingServiceSoftware. The recording shows HTTP 400, x-amzn-errortype 'ValidationException', message 'CancelDomainConfigChange only when domain state is in Modifying or UpdatingServiceSoftware.' - fixed text; the two state names it quotes are DomainProcessingStatusType members, not per-run values.
Emulator: answers HTTP 200 with a cancellation result and no error body, so it reports having cancelled a change for a domain in a state where no cancellation is possible.
Why: the caller is told a change was cancelled when nothing was; rollback and abort logic believes it has undone a change that is still in effect (and, as seen in the sibling issue on this fixture, the bogus 'Cancelled' status then leaks into the next CreateDomain reply).
Fix: the CancelDomainConfigChange handler must check the domain's DomainProcessingStatus before cancelling and refuse with ValidationException (400, errortype ValidationException, that fixed message) unless it is Modifying or UpdatingServiceSoftware.
Traces: opensearch-domain-lifecycle-and-config-inspection#task#13 (service es, operation CancelDomainConfigChange, verdict mismatch, expected 400 got 200).

Cause 3 of 7: ListDomainMaintenances answers 200 for a maintenance read whose addressed resource does not exist, instead of a not-found refusal.
AWS: Smithy com.amazonaws.opensearch#ListDomainMaintenances - GET /2021-01-01/opensearch/domain/{DomainName}/domainMaintenances, input DomainName @required @httpLabel, Action (@httpQuery action -> MaintenanceType), Status (@httpQuery status -> MaintenanceStatus), MaxResults (@httpQuery, range max 100), NextToken; output {DomainMaintenances, NextToken}; modeled errors BaseException(400, defaulted), ValidationException(400), DisabledOperationException(409), ResourceNotFoundException(409), InternalException(500). For this request the recording shows HTTP 404 with x-amzn-errortype 'ResourceNotFoundException' and message 'The requested node ID is invalid' - fixed text. The 404 status is recorded behavior (the model's ResourceNotFoundException defaults to 409 for this service, and the recording is authoritative for the wire status).
Emulator: answers HTTP 200 with a DomainMaintenances list and no error body.
Why: a client that lists maintenance actions for a resource that does not exist is told the list is simply empty, which is indistinguishable from 'exists, nothing scheduled'; error handling for a stale/invalid identifier never runs, and operators mis-read a typo as a quiet domain.
Fix: the ListDomainMaintenances handler must resolve the addressed resource before projecting the list and refuse with ResourceNotFoundException (404 as recorded, errortype ResourceNotFoundException, message 'The requested node ID is invalid') when it does not resolve.
Traces: opensearch-domain-lifecycle-workflow#task#2 (service es, operation ListDomainMaintenances, verdict mismatch, expected 404 got 200).

Cause 4 of 7: UpgradeDomain is accepted while the domain has background tasks in progress.
AWS: Smithy com.amazonaws.opensearch#UpgradeDomain - POST /2021-01-01/opensearch/upgradeDomain, input DomainName @required, TargetVersion @required (VersionString, length 14..18, pattern ^Elasticsearch_[0-9]{1}\.[0-9]{1,2}$|^OpenSearch_[0-9]{1,2}\.[0-9]{1,2}$), PerformCheckOnly, AdvancedOptions, DeploymentStrategyOptions; modeled errors BaseException(400, defaulted), ValidationException(400), DisabledOperationException(409), ResourceAlreadyExistsException(409), ResourceNotFoundException(409), InternalException(500). An upgrade cannot start while the domain is busy: the recording shows HTTP 400, x-amzn-errortype 'BaseException', message 'Upgrade failed. Domain has background tasks in progress' - fixed text.
Emulator: answers HTTP 200 with an UpgradeDomainResponse (UpgradeId, DomainName, TargetVersion, ChangeProgressDetails) and no error body, so the upgrade is started.
Why: the client believes a version upgrade is under way while AWS would have rejected the request, and then polls upgrade status for an upgrade that should not exist; a release pipeline proceeds to post-upgrade steps on a domain AWS never upgraded.
Fix: the UpgradeDomain handler must refuse with BaseException (400, errortype BaseException, that fixed message) while the domain has an in-flight change/background task, before any upgrade record is created.
Traces: opensearch-domain-version-capacity-and-software-update-management#task#6 (service es, operation UpgradeDomain, verdict mismatch, expected 400 got 200).

Cause 5 of 7: GetUpgradeStatus publishes a running upgrade for the upgrade that should have been refused.
AWS: Smithy com.amazonaws.opensearch#GetUpgradeStatus - GET /2021-01-01/opensearch/upgradeDomain/{DomainName}/status, output {UpgradeStep -> UpgradeStep enum, StepStatus -> UpgradeStatus enum, UpgradeName}. With no upgrade accepted for the domain, those three members are unset - the recording carries none of them.
Emulator: answers 200 with StepStatus 'IN_PROGRESS', UpgradeStep 'PRE_UPGRADE_CHECK' and an UpgradeName naming an eligibility check from the domain's current engine version to the requested target, i.e. the state created by the call cause 4 should have refused.
Why: a client polling upgrade status sees a phantom upgrade in PRE_UPGRADE_CHECK forever; upgrade orchestration waits on, and reports, work the service never started.
Fix: no upgrade record may exist unless UpgradeDomain was accepted (cause 4's guard); GetUpgradeStatus must report the three members unset when the domain has no accepted upgrade.
Traces: opensearch-domain-version-capacity-and-software-update-management#task#7 (service es, operation GetUpgradeStatus, verdict mismatch, 200 -> 200).

Cause 6 of 7: GetUpgradeHistory lists a history entry for the same refused upgrade.
AWS: Smithy com.amazonaws.opensearch#GetUpgradeHistory - GET /2021-01-01/opensearch/upgradeDomain/{DomainName}/history, paginated (NextToken/MaxResults range max 100), output {UpgradeHistories -> UpgradeHistoryList, NextToken}. A domain with no accepted upgrade has an empty history - the recording carries no entry.
Emulator: answers 200 with one UpgradeHistories entry {UpgradeName 'Upgrade eligibility check from <current engine version> to <target version>', StartTimestamp, UpgradeStatus 'IN_PROGRESS', StepsList [{UpgradeStep 'PRE_UPGRADE_CHECK', UpgradeStepStatus 'IN_PROGRESS', Issues [], ProgressPercent 0.0}]}. (The entry's StartTimestamp is a per-run clock value and is not itself the finding; the PRESENCE of the entry is.)
Why: the domain's audit trail of upgrades is fabricated - a compliance or drift report reads an upgrade attempt that AWS refused and never recorded.
Fix: same record as cause 5 - the upgrade history must be appended to only when an upgrade is accepted.
Traces: opensearch-domain-version-capacity-and-software-update-management#task#8 (service es, operation GetUpgradeHistory, verdict mismatch, 200 -> 200).

Cause 7 of 7: RollbackServiceSoftwareUpdate is accepted while a change/update is in progress.
AWS: Smithy com.amazonaws.opensearch#RollbackServiceSoftwareUpdate - POST /2021-01-01/opensearch/serviceSoftwareUpdate/rollback, input DomainName @required, output {RollbackServiceSoftwareOptions}; modeled errors BaseException(400, defaulted), ValidationException(400), DisabledOperationException(409), ResourceNotFoundException(409), InternalException(500). A rollback is refused while another change is in flight: the recording shows HTTP 400, x-amzn-errortype 'ValidationException', message 'A change/update is in progress. Please wait for it to complete before requesting another change.' - fixed text.
Emulator: answers HTTP 200 with a RollbackServiceSoftwareOptions body and no error.
Why: the client is told a service-software rollback was started while the domain is mid-change; it then waits for a rollback that does not exist, and the serialized-change invariant AWS enforces (one change at a time) is not observable at all.
Fix: the RollbackServiceSoftwareUpdate handler must check for an in-flight change/update and refuse with ValidationException (400, errortype ValidationException, that fixed message).
Traces: opensearch-domain-version-capacity-and-software-update-management#task#11 (service es, operation RollbackServiceSoftwareUpdate, verdict mismatch, expected 400 got 200).

All seven share one root condition: the emulator has no notion of 'this domain is busy', which is also why the sibling wire issue filed in this same sweep (es domain configuration changes settle instantly ...) sees no in-progress state on the read side. Related open issues that do NOT cover these clusters: 20261130T024358Z-logs-opensearch-opensearch-createdomain-settles-instantly-describedomain-reports-processing-false.md (behavioral, `opensearch` token, no replay key for these steps) and 20261129T215902Z-opensearch-the-wall-clock-domain-work-window-costs-5b8296.md (a service-managed UpgradeDomain that is too SLOW to observe, not an upgrade accepted when it should be refused). The replay reports all seven clusters with owned_by empty and stub_path empty.

## Evidence
All seven clusters are replay verdict 'mismatch', service 'es', stub_path empty, owned_by empty (net-new), trace set simparity-wire-aws-v1, emulator_up true.

1) fixture opensearch-domain-lifecycle-and-config-inspection, step task#10 (affected also task#12) - UpdateDomainConfig, expected_status 400, actual_status 200, affected_count 2:
   status: expected 400, got 200
   $.message: missing (expected 'Verbose Dry Run cannot be performed at this time due to ongoing activities on the domain', got None)
   $headers.x-amzn-errortype: missing (expected 'BaseException', got None)
   divergence_key: service=es|UpdateDomainConfig|status=400->200|keys=$.message,$headers.x-amzn-errortype,status

2) fixture opensearch-domain-lifecycle-and-config-inspection, step task#13 - CancelDomainConfigChange, expected 400, actual 200, affected_count 1:
   status: expected 400, got 200
   $.message: missing (expected 'CancelDomainConfigChange only when domain state is in Modifying or UpdatingServiceSoftware.', got None)
   $headers.x-amzn-errortype: missing (expected 'ValidationException', got None)
   divergence_key: service=es|CancelDomainConfigChange|status=400->200|keys=$.message,$headers.x-amzn-errortype,status

3) fixture opensearch-domain-lifecycle-workflow, step task#2 - ListDomainMaintenances, expected 404, actual 200, affected_count 1:
   status: expected 404, got 200
   $.message: missing (expected 'The requested node ID is invalid', got None)
   $headers.x-amzn-errortype: missing (expected 'ResourceNotFoundException', got None)
   divergence_key: service=es|ListDomainMaintenances|status=404->200|keys=$.message,$headers.x-amzn-errortype,status

4) fixture opensearch-domain-version-capacity-and-software-update-management, step task#6 - UpgradeDomain, expected 400, actual 200, affected_count 1:
   status: expected 400, got 200
   $.message: missing (expected 'Upgrade failed. Domain has background tasks in progress', got None)
   $headers.x-amzn-errortype: missing (expected 'BaseException', got None)
   divergence_key: service=es|UpgradeDomain|status=400->200|keys=$.message,$headers.x-amzn-errortype,status

5) fixture opensearch-domain-version-capacity-and-software-update-management, step task#7 - GetUpgradeStatus, 200 -> 200, affected_count 1:
   $.StepStatus: type_mismatch (expected None, got 'IN_PROGRESS')
   $.UpgradeName: type_mismatch (expected None, got 'Upgrade eligibility check from Elasticsearch_7.10 to OpenSearch_1.0')
   $.UpgradeStep: type_mismatch (expected None, got 'PRE_UPGRADE_CHECK')
   divergence_key: service=es|GetUpgradeStatus|status=200->200|keys=$.StepStatus,$.UpgradeName,$.UpgradeStep

6) fixture opensearch-domain-version-capacity-and-software-update-management, step task#8 - GetUpgradeHistory, 200 -> 200, affected_count 1:
   $.UpgradeHistories[0]: extra (expected None, got {'UpgradeName': 'Upgrade eligibility check from Elasticsearch_7.10 to OpenSearch_1.0', 'StartTimestamp': <per-run clock value>, 'UpgradeStatus': 'IN_PROGRESS', 'StepsList': [{'UpgradeStep': 'PRE_UPGRADE_CHECK', 'UpgradeStepStatus': 'IN_PROGRESS', 'Issues': [], 'ProgressPercent': 0.0}]})
   divergence_key: service=es|GetUpgradeHistory|status=200->200|keys=$.UpgradeHistories[0]
   The finding is the presence of the entry, not its timestamp.

7) fixture opensearch-domain-version-capacity-and-software-update-management, step task#11 - RollbackServiceSoftwareUpdate, expected 400, actual 200, affected_count 1:
   status: expected 400, got 200
   $.message: missing (expected 'A change/update is in progress. Please wait for it to complete before requesting another change.', got None)
   $headers.x-amzn-errortype: missing (expected 'ValidationException', got None)
   divergence_key: service=es|RollbackServiceSoftwareUpdate|status=400->200|keys=$.message,$headers.x-amzn-errortype,status

Required refusals (status, errortype, message - each message entirely fixed text):
  UpdateDomainConfig verbose dry run during activity: 400 / BaseException / 'Verbose Dry Run cannot be performed at this time due to ongoing activities on the domain'
  CancelDomainConfigChange outside Modifying|UpdatingServiceSoftware: 400 / ValidationException / 'CancelDomainConfigChange only when domain state is in Modifying or UpdatingServiceSoftware.'
  ListDomainMaintenances for an unresolvable resource: 404 / ResourceNotFoundException / 'The requested node ID is invalid'
  UpgradeDomain with background tasks in progress: 400 / BaseException / 'Upgrade failed. Domain has background tasks in progress'
  RollbackServiceSoftwareUpdate during a change/update: 400 / ValidationException / 'A change/update is in progress. Please wait for it to complete before requesting another change.'

Smithy grounding (smithy_query, model_path services/service-com-amazonaws-opensearch-amazonopensearchservice/smithy-model/com-amazonaws-opensearch-amazonopensearchservice.json):
  UpdateDomainConfig: POST /2021-01-01/opensearch/domain/{DomainName}/config, code 200; input DryRun -> DryRun, DryRunMode -> DryRunMode; output DomainConfig @required, DryRunResults, DryRunProgressStatus; errors BaseException(400 defaulted), ValidationException(400), InvalidTypeException(409), LimitExceededException(409), ResourceNotFoundException(409), InternalException(500).
  CancelDomainConfigChange: POST /2021-01-01/opensearch/domain/{DomainName}/config/cancel, code 200; errors BaseException(400 defaulted), ValidationException(400), DisabledOperationException(409), ResourceNotFoundException(409), InternalException(500). DomainProcessingStatusType = [Creating, Active, Modifying, UpgradingEngineVersion, UpdatingServiceSoftware, Isolated, Deleting].
  ListDomainMaintenances: GET /2021-01-01/opensearch/domain/{DomainName}/domainMaintenances, code 200, paginated; errors include ResourceNotFoundException.
  UpgradeDomain: POST /2021-01-01/opensearch/upgradeDomain, code 200; TargetVersion @required pattern ^Elasticsearch_[0-9]{1}\.[0-9]{1,2}$|^OpenSearch_[0-9]{1,2}\.[0-9]{1,2}$; errors BaseException(400 defaulted), ValidationException(400), ResourceAlreadyExistsException(409), ...
  GetUpgradeStatus: GET /2021-01-01/opensearch/upgradeDomain/{DomainName}/status, output {UpgradeStep, StepStatus, UpgradeName}.
  GetUpgradeHistory: GET /2021-01-01/opensearch/upgradeDomain/{DomainName}/history, output {UpgradeHistories, NextToken}, paginated.
  RollbackServiceSoftwareUpdate: POST /2021-01-01/opensearch/serviceSoftwareUpdate/rollback, output {RollbackServiceSoftwareOptions}; errors BaseException(400 defaulted), ValidationException(400), ...

## Steps to Reproduce
1. git clone the repo, build and boot the emulator from this checkout, and point an `es`/opensearch client at the data listener.
2. Cause 1 - replay opensearch-domain-lifecycle-and-config-inspection up to step task#10: with a configuration change already accepted on the domain, POST /2021-01-01/opensearch/domain/<DomainName>/config with DryRun=true and the verbose DryRunMode. Assert HTTP 400, x-amzn-errortype BaseException and message 'Verbose Dry Run cannot be performed at this time due to ongoing activities on the domain'. The emulator answers 200 with a DomainConfig. Repeat at step task#12 (same cluster).
3. Cause 2 - step task#13: POST /2021-01-01/opensearch/domain/<DomainName>/config/cancel while the domain's DomainProcessingStatus is neither Modifying nor UpdatingServiceSoftware. Assert HTTP 400 / ValidationException / 'CancelDomainConfigChange only when domain state is in Modifying or UpdatingServiceSoftware.'; the emulator answers 200 with a cancellation result.
4. Cause 3 - replay opensearch-domain-lifecycle-workflow#task#2: GET /2021-01-01/opensearch/domain/<DomainName>/domainMaintenances as the fixture sends it. Assert HTTP 404 / ResourceNotFoundException / 'The requested node ID is invalid'; the emulator answers 200 with a DomainMaintenances list.
5. Cause 4 - replay opensearch-domain-version-capacity-and-software-update-management up to step task#6: POST /2021-01-01/opensearch/upgradeDomain for a domain that has background tasks in progress. Assert HTTP 400 / BaseException / 'Upgrade failed. Domain has background tasks in progress'; the emulator answers 200 with an UpgradeId.
6. Cause 5 - step task#7: GET /2021-01-01/opensearch/upgradeDomain/<DomainName>/status and assert UpgradeStep, StepStatus and UpgradeName are all unset; the emulator answers PRE_UPGRADE_CHECK / IN_PROGRESS / an UpgradeName.
7. Cause 6 - step task#8: GET /2021-01-01/opensearch/upgradeDomain/<DomainName>/history and assert UpgradeHistories is empty; the emulator serves one IN_PROGRESS eligibility-check entry.
8. Cause 7 - step task#11: POST /2021-01-01/opensearch/serviceSoftwareUpdate/rollback while a change/update is in progress. Assert HTTP 400 / ValidationException / 'A change/update is in progress. Please wait for it to complete before requesting another change.'; the emulator answers 200.
9. Re-replay ALL SEVEN steps - opensearch-domain-lifecycle-and-config-inspection#task#10 and #task#13, opensearch-domain-lifecycle-workflow#task#2, and opensearch-domain-version-capacity-and-software-update-management#task#6, #task#7, #task#8 and #task#11 - and confirm every one passes before submitting.
