Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#109
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/ed178ed021b908ab987b1c332"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/f2z4q47tqvr1h0ovoy5klwp7o"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/b5uo2i5cg3b32u00h3fx6fbrt"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/d06648eb83199a64d5a0fce36"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/do2podvuuqioqdro24fny7tbf"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/e9cb2bda1b4bfbc98bb28e965"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/96ojkxif5ixxv48cgnmbd6486"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/d2f7aa4156e4f41c6ecefb05c"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/c308708b52d865438efa05d32"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/edlyctp7fji2loww5ndk0ym5w"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/2c29a82ae10ccbac0261431ef"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/jy5yd51dcuq7lndh6tzq1odh"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/1b3f6222885bc78f64cd16660"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/eii6ethb01dgch5ruy0ycag5g"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/5f8501fa45bd7c83516bf821f"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/6zhndmw4dunmhrc0kgb7hbs4q"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/56a613edf13fac17e274b04ce"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/i4cdcl01auws2k0z9x9nt0ka"]
Issue-Commit: 6023709c53023837027d933f256c97e8f94df97a

# controlcatalog ListControls reports wrong Severity and synthetic ARNs for published Config controls

> _Note: this issue was identified against the code base at commit `6023709c53023837027d933f256c97e8f94df97a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
NINE causes. In each one ListControls drops the published ControlSummary and serves in its place a locally minted substitute that carries a different Arn, an empty Aliases list, a different CreateTime and - the distinguishing fault of this bundle - a different Severity. The controls are matched by Implementation.Identifier below because that is the only member the substitute keeps.

AWS (applies to all nine causes): Smithy com.amazonaws.controlcatalog#ListControls returns a list of ControlSummary. ControlSummary.Arn is @required with pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$ and is the control's stable identity; Aliases is documented as "a list of alternative identifiers for the control ... human-readable designators"; Severity is a ControlSeverity enum; CreateTime is "a timestamp that notes the time when the control was released"; GovernedResources is the list of governed CloudFormation resource types. The particular ARN, alias, release time and severity AWS publishes for a given control are recorded behavior only - the fixture is the record of them. The requirement is that a control AWS publishes is returned under its published Arn, with its published Aliases, Severity, CreateTime and GovernedResources; none of these are per-run values, they are catalog facts.

Emulator (applies to all nine causes): HTTP 200, but the published element is reported `missing` and an `extra` element appears with a locally generated hex-style ARN suffix, `Aliases: []`, an unrelated CreateTime and a different Severity. Hypothesis: the catalog table is authored locally and its ARNs/aliases/severities are generated rather than taken from the published catalog.

Why (applies to all nine causes): Severity is what consumers rank and gate on - a client that filters "CRITICAL controls" or raises a finding priority from ControlSummary.Severity gets the wrong answer and under- or over-reports risk. Because the Arn also differs, the control cannot be re-resolved with GetControl, and because Aliases is empty, alias-based lookup (CONFIG.*, AWS-GR_*) finds nothing. GovernedResources being wrong additionally breaks "which controls apply to this resource type" queries.

Fix (applies to all nine causes): the controlcatalog control-catalog seed data and the ListControls handler/serializer that pages over it (services/service-com-amazonaws-controlcatalog-controlcatalog) - ARN, Aliases, Severity, CreateTime and GovernedResources must come from the published catalog entry, not be minted per control.

Cause 1 of 9 - BACKUP_RECOVERY_POINT_ENCRYPTED. Expected Arn .../control/f2z4q47tqvr1h0ovoy5klwp7o, Aliases ['CONFIG.BACKUP.DT.1'], Severity MEDIUM, GovernedResources []; emulator served Arn .../control/ed178ed021b908ab987b1c332, Aliases [], Severity HIGH, GovernedResources ['AWS::Backup::RecoveryPoint']. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#109.

Cause 2 of 9 - CLOUD_TRAIL_ENCRYPTION_ENABLED. Expected Arn .../control/b5uo2i5cg3b32u00h3fx6fbrt, Aliases ['CONFIG.CLOUDTRAIL.DT.7'], Severity MEDIUM; emulator served Arn .../control/d06648eb83199a64d5a0fce36, Aliases [], Severity HIGH. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#157.

Cause 3 of 9 - EC2_EBS_ENCRYPTION_BY_DEFAULT. Expected Arn .../control/do2podvuuqioqdro24fny7tbf, Aliases ['CONFIG.EC2.DT.40'], Severity MEDIUM, GovernedResources ['AWS::EC2::Volume']; emulator served Arn .../control/e9cb2bda1b4bfbc98bb28e965, Aliases [], Severity HIGH, GovernedResources []. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#242.

Cause 4 of 9 - EC2_SECURITY_GROUP_ATTACHED_TO_ENI. Expected Arn .../control/96ojkxif5ixxv48cgnmbd6486, Aliases ['CONFIG.EC2.DT.11'], Severity MEDIUM; emulator served Arn .../control/d2f7aa4156e4f41c6ecefb05c, Aliases [], Severity LOW. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#270.

Cause 5 of 9 - IAM_USER_NO_POLICIES_CHECK. Expected Arn .../control/edlyctp7fji2loww5ndk0ym5w, Aliases ['CONFIG.IAM.DT.11'], Severity LOW; emulator served Arn .../control/c308708b52d865438efa05d32, Aliases [], Severity MEDIUM. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#417.

Cause 6 of 9 - LAMBDA_INSIDE_VPC. Expected Arn .../control/jy5yd51dcuq7lndh6tzq1odh, Aliases ['CONFIG.LAMBDA.DT.4'], Severity LOW; emulator served Arn .../control/2c29a82ae10ccbac0261431ef, Aliases [], Severity MEDIUM. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#471.

Cause 7 of 9 - OPENSEARCH_IN_VPC_ONLY. Expected Arn .../control/eii6ethb01dgch5ruy0ycag5g, Aliases ['CONFIG.OPENSEARCH.DT.11'], Severity CRITICAL; emulator served Arn .../control/1b3f6222885bc78f64cd16660, Aliases [], Severity HIGH. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#530.

Cause 8 of 9 - OPENSEARCH_NODE_TO_NODE_ENCRYPTION_CHECK. Expected Arn .../control/6zhndmw4dunmhrc0kgb7hbs4q, Aliases ['CONFIG.OPENSEARCH.DT.13'], Severity MEDIUM; emulator served Arn .../control/5f8501fa45bd7c83516bf821f, Aliases [], Severity HIGH. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#532.

Cause 9 of 9 - SAGEMAKER_ENDPOINT_CONFIGURATION_KMS_KEY_CONFIGURED. Expected Arn .../control/i4cdcl01auws2k0z9x9nt0ka, Aliases ['CONFIG.SAGEMAKER.DT.2'], Severity MEDIUM; emulator served Arn .../control/56a613edf13fac17e274b04ce, Aliases [], Severity HIGH. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#643.

No open issue covers ListControls; the existing controlcatalog issues cover ListCommonControls, ListControlMappings, GetControl, ListDomains and ListObjectives.

## Evidence
All nine steps are verdict mismatch on fixture controlcatalog-catalog-list-controls-aws-config-configrule, expected status 200 / actual status 200, each reporting one `missing` published ControlSummary plus one `extra` locally minted ControlSummary.

Representative (task#109):
Expected $.Controls[Arn="arn:aws:controlcatalog:::control/f2z4q47tqvr1h0ovoy5klwp7o"] = {'Aliases': ['CONFIG.BACKUP.DT.1'], 'Behavior': 'DETECTIVE', 'CreateTime': 1626998400.0, 'GovernedProviders': ['AWS'], 'GovernedResources': [], 'Implementation': {'Identifier': 'BACKUP_RECOVERY_POINT_ENCRYPTED', 'Type': 'AWS::Config::ConfigRule'}, 'ParameterRequirementSummary': 'NONE', 'Severity': 'MEDIUM'} - reported missing.
Actual extra $.Controls[Arn="arn:aws:controlcatalog:::control/ed178ed021b908ab987b1c332"] = {'Aliases': [], 'Severity': 'HIGH', 'CreateTime': 1684886400, 'GovernedResources': ['AWS::Backup::RecoveryPoint'], 'Implementation': {'Type': 'AWS::Config::ConfigRule', 'Identifier': 'BACKUP_RECOVERY_POINT_ENCRYPTED'}}.

Severity divergences across the bundle: MEDIUM->HIGH (task#109, task#157, task#242, task#532, task#643), MEDIUM->LOW (task#270), LOW->MEDIUM (task#417, task#471), CRITICAL->HIGH (task#530).

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule.
3. Inspect steps task#109, task#157, task#242, task#270, task#417, task#471, task#530, task#532 and task#643. In each, find the returned ControlSummary whose Implementation.Identifier matches the one named in the cause and compare its Arn, Aliases, Severity, CreateTime and GovernedResources with the recorded response.
