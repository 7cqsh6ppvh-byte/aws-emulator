Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#210
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/93ef3735fbd36e7f8f5e79d9b"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/dekrrxbiux86m6jdowdsbamze"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/2b4f8f94eb10dfe1d7ed3fe76"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/8c3i4catfgmyy1e19476v06rr"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/c8eedefe95d293cfab7ccc064"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/dapfipucxch2ujdmluzeiunbb"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/5455f9a5ec6c2c00a906ef56d"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/bi738zni6ovf9d6dagobqtk6g"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/1y2qzm1bd1pnickalkqh0613s"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/399c18838711131af1649decc"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/1klk5z4sby5l0cfx65dmq2dsk"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/53b406d4c6f19d76d9b8e5d15"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/7a681c20d548820acb926c90c"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/dfanrd8y5p7oj8fjyugqnakfr"]
Issue-Commit: 431d72cc0e8911bf313ed107390b1b61b6b93bb6

# controlcatalog ListControls downgrades and inflates published control Severity values

> _Note: this issue was identified against the code base at commit `431d72cc0e8911bf313ed107390b1b61b6b93bb6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
This bundle has SEVEN causes. Each is a published AWS Config managed-rule control that ListControls serves under a generated control id with the WRONG ControlSummary.Severity - sometimes lower than the catalog's, sometimes higher - alongside the emptied Aliases / invented CreateTime seen across this operation. The open issue 20261203T230854Z-controlcatalog-listcontrols-reports-wrong-severity-and-synthetic-arns.md covers the same family but does not own these replay keys (replay reports no owner for any of the seven clusters), so they are filed here.

AWS (applies to all seven causes): Smithy: ListControls (POST /list-controls, 200) -> ListControlsResponse.Controls (@required list of ControlSummary). ControlSummary.Severity targets the ControlSeverity enum whose values are exactly LOW, MEDIUM, HIGH, CRITICAL, and it is a fixed catalog property of the control - not something the service derives per request. ControlSummary.Arn is @required with @pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$ and is the catalog-assigned identity; Aliases carries the human-readable designators; GovernedResources is documented as 'A list of resource types that are governed by this control... If GovernedResources cannot be represented by available resource types, it is returned as an empty list' - so an empty list means 'not representable', not 'unknown'. For a given Implementation {Type: AWS::Config::ConfigRule, Identifier: <RULE>} the Severity, Arn, Aliases and GovernedResources must be the catalog's.

Emulator (applies to all seven causes): status 200, the published row absent ('missing') and an emulator-authored row present ('extra') for the same rule identifier, carrying a different Severity enum value, a generated 33-hex ARN, Aliases [] and an unrelated CreateTime; for two causes GovernedResources is emptied as well.

Why: Severity is what consumers rank and gate on - security dashboards sort findings by it, and governance automation enables or blocks controls by severity threshold. A CRITICAL control reported as HIGH (or a HIGH one reported as LOW) silently drops out of a 'CRITICAL only' or 'HIGH and above' selection, so the client enables fewer controls than it believes while the call succeeds. An inflated severity has the mirror effect, raising false alarms. The emptied GovernedResources additionally makes a control look as if it governs no resource type.

Fix: The ListControls state/seed data for AWS::Config::ConfigRule controls and the ControlSummary serializer - Severity, Arn, Aliases, GovernedResources and CreateTime must be carried from the published catalog entry per rule identifier rather than assigned locally.

Cause 1 of 7: rule identifier DMS_REPLICATION_NOT_PUBLIC. Published Severity CRITICAL (Aliases ['AWS-GR_DMS_REPLICATION_NOT_PUBLIC'], Name 'Detect whether replication instances for AWS Database Migration Service are public'); emulator serves Severity HIGH under a generated ARN with Aliases [] and the Config-rule wording. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#210.
Cause 2 of 7: rule identifier EC2_VOLUME_INUSE_CHECK. Published Severity HIGH (Aliases ['AWS-GR_EC2_VOLUME_INUSE_CHECK'], Name 'Disallow EBS volumes that are unattached to an EC2 instance'); emulator serves Severity LOW under a generated ARN with Aliases [] and the Config-rule wording. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#283.
Cause 3 of 7: rule identifier GUARDDUTY_NON_ARCHIVED_FINDINGS. Published Severity MEDIUM with GovernedResources ['AWS::GuardDuty::Detector'] and Aliases ['CONFIG.GUARDDUTY.DT.1']; emulator serves Severity HIGH, GovernedResources [], Aliases [] and a generated ARN. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#398.
Cause 4 of 7: rule identifier IAM_NO_INLINE_POLICY_CHECK. Published Severity LOW with Aliases ['CONFIG.IAM.DT.5']; emulator serves Severity MEDIUM, Aliases [] and a generated ARN. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#405.
Cause 5 of 7: rule identifier IAM_POLICY_NO_STATEMENTS_WITH_FULL_ACCESS. Published Severity LOW with ParameterRequirementSummary OPTIONAL and Aliases ['CONFIG.IAM.DT.10']; emulator serves Severity MEDIUM, ParameterRequirementSummary NONE, Aliases [], a generated ARN and reworded Name/Description. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#410.
Cause 6 of 7: rule identifier SECURITYHUB_ENABLED. Published Severity HIGH with GovernedResources ['AWS::SecurityHub::Hub'] and Aliases ['CONFIG.SECURITYHUB.DT.1']; emulator serves Severity MEDIUM, GovernedResources [], Aliases [] and a generated ARN. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#670.
Cause 7 of 7: rule identifier SSM_DOCUMENT_NOT_PUBLIC. Published Severity CRITICAL with Aliases ['AWS-GR_SSM_DOCUMENT_NOT_PUBLIC'] and Name 'Detect whether AWS Systems Manager documents owned by the account are public'; emulator serves Severity HIGH, Aliases [], a generated ARN and the Config-rule wording. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#687.

## Evidence
All seven clusters: verdict mismatch, expected_status 200, actual_status 200, divergence_key service=controlcatalog|ListControls|status=200->200|keys=$.Controls[Arn="<published>"],$.Controls[Arn="<generated>"].
Severity diffs per cause: DMS_REPLICATION_NOT_PUBLIC expected CRITICAL got HIGH; EC2_VOLUME_INUSE_CHECK expected HIGH got LOW; GUARDDUTY_NON_ARCHIVED_FINDINGS expected MEDIUM got HIGH (and GovernedResources expected ['AWS::GuardDuty::Detector'] got []); IAM_NO_INLINE_POLICY_CHECK expected LOW got MEDIUM; IAM_POLICY_NO_STATEMENTS_WITH_FULL_ACCESS expected LOW got MEDIUM (and ParameterRequirementSummary expected OPTIONAL got NONE); SECURITYHUB_ENABLED expected HIGH got MEDIUM (and GovernedResources expected ['AWS::SecurityHub::Hub'] got []); SSM_DOCUMENT_NOT_PUBLIC expected CRITICAL got HIGH.
Example full element (cause 1, task#210) - Expected: {'Aliases': ['AWS-GR_DMS_REPLICATION_NOT_PUBLIC'], 'Arn': 'arn:aws:controlcatalog:::control/dekrrxbiux86m6jdowdsbamze', 'Behavior': 'DETECTIVE', 'Severity': 'CRITICAL', 'Implementation': {'Identifier': 'DMS_REPLICATION_NOT_PUBLIC', 'Type': 'AWS::Config::ConfigRule'}, 'GovernedResources': ['AWS::DMS::ReplicationInstance']}. Actual: {'Arn': 'arn:aws:controlcatalog:::control/93ef3735fbd36e7f8f5e79d9b', 'Aliases': [], 'Severity': 'HIGH', ...}.
The literal ARN ids and epoch seconds come from one recording; the Severity enum values themselves are the requirement.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule.
3. At step task#210 (cause 1) find the $.Controls row with Implementation.Identifier DMS_REPLICATION_NOT_PUBLIC and read Severity: the emulator reports HIGH where the recording has CRITICAL.
4. Repeat for the other six causes at steps task#283, task#398, task#405, task#410, task#670 and task#687, comparing Severity (and GovernedResources for task#398 and task#670) against the recording.
