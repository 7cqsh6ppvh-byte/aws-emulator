Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#531
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/517fec2cc9a401668ecaac4dc"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/busl8v9ammpova2fu55ho38xr"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/a20ad792630a03a7ba352d0ae"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/do409wxz0xclk1rdfnmfnvshi"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/7a1sn8cow33mgz8w5pp5hoyqr"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/acf0429db7c724275c26a3e01"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/24izmu4k16gv9tvd7sexnyrfy"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/9fa37f1f278137842fcbbf9d8"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/2i4ram4ies12xq8qqfu4sj959"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/a2b97cee4b3882bfc2a53ba99"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/733aqnvt31s52f1avti1exmx2"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/be35725a80ec7fc75d973d836"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/3b7ib9mi87kcw90atgx2nboax"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/711874df807c71e40271ba155"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/5e951a069dc33055b544822f1"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/csnvrw7mgr6rhsxaubf2tjvor"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/3b25161eef1f9150ac87122fa"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/e2295tj5r7h3b8s220ma33bxd"]
Issue-Commit: 431d72cc0e8911bf313ed107390b1b61b6b93bb6

# controlcatalog ListControls carries wrong CreateTime and drifted wording on Config-rule rows

> _Note: this issue was identified against the code base at commit `431d72cc0e8911bf313ed107390b1b61b6b93bb6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
This bundle has NINE causes - the remaining AWS::Config::ConfigRule controls (OpenSearch through WAFv2, plus the root-MFA guardrail) for which ListControls serves a locally authored ControlSummary in place of the published one: generated control id, Aliases emptied, an invented CreateTime, and in most cases Name/Description text that no longer matches the catalog. The open issue 20261203T230854Z-controlcatalog-listcontrols-returns-stale-control-text-under-generated.md describes the same family but does not own any of these nine replay keys (replay reports no owner), so they are filed here.

AWS (applies to all nine causes): Smithy: ListControls (POST /list-controls, 200) -> ListControlsResponse.Controls (@required list of ControlSummary). ControlSummary.Arn @required (ControlArn, @length 34..2048, @pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$) is the catalog-assigned identity; Name and Description are @required and are documented as the control's display name and its console description; Aliases holds the human-readable designators (CONFIG.<SERVICE>.DT.<n>, AWS-GR_<RULE>); CreateTime is the control's release time, a fixed catalog property; ParameterRequirementSummary states whether the control requires, optionally accepts, or rejects parameters. For a given Implementation {Type: AWS::Config::ConfigRule, Identifier: <RULE>} every one of those members must come from the published catalog entry.

Emulator (applies to all nine causes): status 200, with the published row absent ('missing') and an emulator-authored row present ('extra') for the same rule identifier: Arn is a generated 33-hex id, Aliases is [], CreateTime is an unrelated epoch second, and Name/Description are a paraphrase of the catalog text.

Why: Clients resolve controls by ARN or by alias and render Name/Description to operators. With a generated ARN and empty Aliases the control cannot be looked up or enabled; with drifted Name/Description, catalog-diffing and compliance-report tooling flags spurious changes; with the wrong CreateTime, release-date filtering and ordering are wrong.

Fix: The ListControls state/seed data for AWS::Config::ConfigRule controls and the ControlSummary serializer - carry the catalog's Arn, Aliases, Name, Description, CreateTime and ParameterRequirementSummary verbatim for each rule identifier instead of synthesizing them.

Cause 1 of 9: rule identifier OPENSEARCH_LOGS_TO_CLOUDWATCH. Published Aliases ['CONFIG.OPENSEARCH.DT.10']; emulator serves Aliases [], a generated ARN, a different CreateTime and a Description that adds a 'COMPLIANT if a log is enabled' clause the catalog does not have. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#531.
Cause 2 of 9: rule identifier RDS_ENHANCED_MONITORING_ENABLED. Published Aliases ['CONFIG.RDS.DT.49'] and Name 'Checks if enhanced monitoring is enabled for Amazon RDS instances'; emulator serves Aliases [], a generated ARN, a different CreateTime, the older 'Amazon Relational Database Service (Amazon RDS)' wording and a Description that drops the rule-parameter clause. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#547.
Cause 3 of 9: rule identifier REDSHIFT_CLUSTER_KMS_ENABLED. Published Aliases ['CONFIG.REDSHIFT.DT.8'] and Name 'Checks if Amazon Redshift clusters are encrypted'; emulator serves Aliases [], a generated ARN, a different CreateTime and the kmsKeyArn-specific Name/Description instead. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#574.
Cause 4 of 9: rule identifier ROOT_ACCOUNT_MFA_ENABLED. Published Aliases ['AWS-GR_ROOT_ACCOUNT_MFA_ENABLED'], Name 'Enable MFA for the root user' and the guardrail Description; emulator serves Aliases [], a generated ARN, a different CreateTime and the Config-rule wording 'Checks if the root user of your AWS account requires multi-factor authentication for console sign-in'. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#595.
Cause 5 of 9: rule identifier S3_BUCKET_LEVEL_PUBLIC_ACCESS_PROHIBITED. Published Aliases ['CONFIG.S3.DT.13']; emulator serves Aliases [], a generated ARN and a different CreateTime. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#619.
Cause 6 of 9: rule identifier S3_DEFAULT_ENCRYPTION_KMS. Published Aliases ['CONFIG.S3.DT.19'] and Name 'Checks if the S3 buckets are encrypted with AWS Key Management Service (AWS KMS)'; emulator serves Aliases [], a generated ARN, a different CreateTime and the older 'Checks whether the Amazon S3 buckets...' wording. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#630.
Cause 7 of 9: rule identifier SAGEMAKER_NOTEBOOK_INSTANCE_KMS_KEY_CONFIGURED. Published Aliases ['CONFIG.SAGEMAKER.DT.3'] and ParameterRequirementSummary OPTIONAL; emulator serves Aliases [], a generated ARN, a different CreateTime and ParameterRequirementSummary NONE. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#662.
Cause 8 of 9: rule identifier VPC_SG_OPEN_ONLY_TO_AUTHORIZED_PORTS. Published Aliases ['CONFIG.EC2.DT.50'] and the "unrestricted incoming traffic ('0.0.0.0/0' or '::/0')" Name/Description; emulator serves Aliases [], a generated ARN, a different CreateTime and the older 'inbound 0.0.0.0/0' wording. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#714.
Cause 9 of 9: rule identifier WAFV2_LOGGING_ENABLED. Published Aliases ['CONFIG.WAFV2.DT.1'] and Name 'Checks if logging is enabled on AWS WAFv2 regional and global web access control lists (web ACLs)'; emulator serves Aliases [], a generated ARN, a different CreateTime and the older 'AWS Web Application Firewall (WAFV2)' wording. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#717.

## Evidence
All nine clusters: verdict mismatch, expected_status 200, actual_status 200, divergence_key service=controlcatalog|ListControls|status=200->200|keys=$.Controls[Arn="<published>"],$.Controls[Arn="<generated>"] - published row 'missing', emulator row 'extra'.
Example (cause 4, task#595) - Expected: {'Aliases': ['AWS-GR_ROOT_ACCOUNT_MFA_ENABLED'], 'Arn': 'arn:aws:controlcatalog:::control/24izmu4k16gv9tvd7sexnyrfy', 'Name': 'Enable MFA for the root user', 'Description': 'Reduce vulnerability from weak authentication by using Multi-Factor Authentication (MFA), which adds an extra authentication code on top of a user name and password.', 'Behavior': 'DETECTIVE', 'Severity': 'CRITICAL', 'CreateTime': 1542240000.0, 'Implementation': {'Identifier': 'ROOT_ACCOUNT_MFA_ENABLED', 'Type': 'AWS::Config::ConfigRule'}}. Actual: {'Arn': 'arn:aws:controlcatalog:::control/9fa37f1f278137842fcbbf9d8', 'Aliases': [], 'Name': 'Checks if the root user of your AWS account requires multi-factor authentication for console sign-in', 'CreateTime': 1678579200, ...}.
Example (cause 7, task#662) - expected ParameterRequirementSummary OPTIONAL, got NONE.
The literal ARN ids and epoch seconds are values from one recording, not the requirement; the requirement is that the catalog's own members are served for each Implementation.Identifier.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule.
3. At step task#531 (cause 1) find the $.Controls row with Implementation.Identifier OPENSEARCH_LOGS_TO_CLOUDWATCH: its Arn is generated, Aliases is [], CreateTime and Description differ from the recording.
4. Repeat for the other eight causes at steps task#547, task#574, task#595, task#619, task#630, task#662, task#714 and task#717, each keyed by the rule identifier named in the description.
