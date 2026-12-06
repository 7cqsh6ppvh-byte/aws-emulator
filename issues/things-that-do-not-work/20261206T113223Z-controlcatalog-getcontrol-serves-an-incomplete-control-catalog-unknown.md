Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-get-control
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-get-control
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Aliases
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Arn
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Behavior
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.CreateTime
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Description
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.GovernedProviders
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.GovernedResources
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Implementation
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Name
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.ParameterRequirementSummary
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Parameters
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.RegionConfiguration
Issue-Key: controlcatalog|GetControl|2xx->4xx|$.Severity
Issue-Key: controlcatalog|GetControl|2xx->4xx|status
Issue-Key: controlcatalog|GetControl|2xx->2xx|$.RegionConfiguration.DeployableRegions[*]
Issue-Commit: 7745dc02f22ad684d621a02b631e0dd9f7a80494

# controlcatalog GetControl serves an incomplete control catalog: unknown-ARN 404s and a fixed region set

> _Note: this issue was identified against the code base at commit `7745dc02f22ad684d621a02b631e0dd9f7a80494`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetControl

## Description
TWO causes, one shared fault: the emulator's GetControl is backed by a catalog that holds only a few of the published controls and a single global region list, so most published ARNs are reported nonexistent and the ones that do resolve carry the wrong RegionConfiguration. A fixer must close both before submitting.

Cause 1 of 2: GetControl answers 404 for published control ARNs (fixture controlcatalog-catalog-get-control, step task#5; 15 steps in this cluster — task#5 through task#15 and task#17 through task#20).
AWS: Smithy — GetControl is POST /get-control, http code 200, input ControlArn @required (length 34-2048, pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$); output returns @required Arn, Name, Description, Behavior, RegionConfiguration plus Aliases, Severity, Implementation, ParameterRequirementSummary, Parameters, CreateTime, GovernedResources, GovernedProviders. ResourceNotFoundException (httpError 404) is modeled only for a control ARN that is not in the catalog. The ARNs these steps request ARE in the published catalog — e.g. arn:aws:controlcatalog:::control/45du52gha9l59sznumimptmcj, whose recorded response is 200 with Aliases ['CONFIG.KINESIS.DT.1'], Behavior 'DETECTIVE', Severity 'MEDIUM', Implementation {Type 'AWS::Config::ConfigRule', Identifier 'KINESIS_STREAM_BACKUP_RETENTION_CHECK'}, ParameterRequirementSummary 'OPTIONAL', Parameters [{Name 'minimumBackupRetentionPeriod', Requirement 'OPTIONAL'}] and a REGIONAL RegionConfiguration. Recorded behavior only for the per-control payload; the status is from the recording.
Emulator: 404 with none of the output members present for 15 of the 20 ARNs the fixture requests. 404 is the status AWS reserves for ResourceNotFoundException, i.e. the emulator asserts these published controls do not exist. The error class is correct for a genuinely absent ARN — its message template is 'Control <controlArn> not found', whose only variable part is the requested ARN — but it must not be reached for an ARN the catalog publishes.
Why: a client that lists controls and then fetches each one (the normal ControlCatalog flow, and what AWS Control Tower does) gets ResourceNotFoundException for most of the catalog; retries do not help, and code that treats 404 as 'this control was removed' will prune valid controls from its inventory.
Fix: the controlcatalog catalog state behind GetControl must be seeded with the published control set so the handler resolves every published ControlArn; the 404/ResourceNotFoundException path must be reached only for an ARN not in that set.
Traces: controlcatalog-catalog-get-control#task#5 (representative) and task#6-task#15, task#17-task#20.

Cause 2 of 2: GetControl returns one global region list as every control's RegionConfiguration.DeployableRegions (fixture controlcatalog-catalog-get-control, step task#16).
AWS: Smithy — GetControl output RegionConfiguration is @required and carries Scope plus DeployableRegions, the regions where that specific control can be deployed; the set is per-control, not a global region list (recorded behavior only for the exact membership). For the control at task#16 the recorded DeployableRegions begins ap-east-1, ap-east-2, ap-northeast-1, ap-northeast-2, ap-south-1, ap-south-2, ap-southeast-1..., deliberately excluding af-south-1 and ap-northeast-3.
Emulator: 200, but DeployableRegions is a broader, uniform region list — it inserts af-south-1, ap-northeast-3, ap-southeast-6 and eu-central-2, which that control's published set excludes, so every element from index 0 onward is shifted and compares unequal.
Why: DeployableRegions is what a client uses to decide where a control may be enabled. Advertising regions the control is not deployable in makes an enable attempt fail later with no local signal, and the shift means no index in the list can be trusted.
Fix: GetControl's handler must read DeployableRegions (and Scope) from the per-control catalog record rather than emitting a shared global region list.
Traces: controlcatalog-catalog-get-control#task#16.

No open issue owns either cluster (the replay reported owned_by empty for both). The existing controlcatalog issues all concern the list operations' records, not GetControl's resolution of an ARN or its RegionConfiguration.

## Evidence
Cause 1 — controlcatalog-catalog-get-control#task#5 (verdict mismatch; 15 steps affected: task#5-#15, task#17-#20):
  status: expected 200, got 404
  $.Arn missing (expected 'arn:aws:controlcatalog:::control/45du52gha9l59sznumimptmcj')
  $.Aliases missing (expected ['CONFIG.KINESIS.DT.1'])
  $.Name missing (expected 'Checks if an Amazon Kinesis Data Stream has its data record retention period set to a specific number of hours')
  $.Description missing (expected 'Checks if an Amazon Kinesis Data Stream has its data record retention period set to a specific number of hours. The rule is NON_COMPLIANT if the property `RetentionPeriodHours` is set to a value less than the value specified by the parameter.')
  $.Behavior missing (expected 'DETECTIVE'); $.Severity missing (expected 'MEDIUM')
  $.Implementation missing (expected {'Identifier': 'KINESIS_STREAM_BACKUP_RETENTION_CHECK', 'Type': 'AWS::Config::ConfigRule'})
  $.ParameterRequirementSummary missing (expected 'OPTIONAL'); $.Parameters missing (expected [{'Name': 'minimumBackupRetentionPeriod', 'Requirement': 'OPTIONAL'}])
  $.GovernedProviders missing (expected ['AWS']); $.GovernedResources missing (expected ['AWS::Kinesis::Stream'])
  $.CreateTime missing; $.RegionConfiguration missing (expected Scope 'REGIONAL' with a 27-region DeployableRegions list)
  Expected: 200 + the full control record. Actual: 404, the ResourceNotFoundException status, for an ARN the published catalog contains.

Cause 2 — controlcatalog-catalog-get-control#task#16 (verdict mismatch, expected_status 200, actual_status 200): every $.RegionConfiguration.DeployableRegions[i] compares unequal because the emulator's list contains regions the control's published set excludes. First divergences:
  [0] expected 'ap-east-1', got 'af-south-1'
  [1] expected 'ap-east-2', got 'ap-east-1'
  [5] expected 'ap-south-2', got 'ap-northeast-3'
  [13] expected 'ca-west-1', got 'ap-southeast-6'
  [18] expected 'eu-west-3', got 'eu-central-2'
  Extra members observed in the emulator's list: af-south-1, ap-northeast-3, ap-southeast-6, eu-central-2 — consistent with one global region list served for every control instead of the control's own DeployableRegions.

Neither cause turns on a per-run value: the control ARNs, the record members and the region names are fixed published data.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture controlcatalog-catalog-get-control step task#5 — POST /get-control with {"ControlArn":"arn:aws:controlcatalog:::control/45du52gha9l59sznumimptmcj"}. The emulator answers 404 (ResourceNotFoundException) where the recording has 200 with the full control record. Steps task#6-task#15 and task#17-task#20 reproduce it with the other published ARNs in that fixture.
3. Cause 2: replay the same fixture's step task#16 — POST /get-control for the control that resolves, and compare $.RegionConfiguration.DeployableRegions element by element with the recorded list; the emulator's list contains af-south-1, ap-northeast-3, ap-southeast-6 and eu-central-2, which that control's published set excludes.
4. Cross-check by issuing GetControl for two controls with different published DeployableRegions: the emulator returns the same region list for both.
