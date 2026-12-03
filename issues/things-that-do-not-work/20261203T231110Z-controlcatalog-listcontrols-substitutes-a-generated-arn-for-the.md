Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#669
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/46fd5a8ac1f9786157000c2bd"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/cvyb00yl82opa9octif63s9b1"]
Issue-Commit: ba4d2499ac6bec1476b5f0f126bf838db5516863

# controlcatalog ListControls substitutes a generated ARN for the SECRETSMANAGER_USING_CMK catalog entry

> _Note: this issue was identified against the code base at commit `ba4d2499ac6bec1476b5f0f126bf838db5516863`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
ONE cause. This cause belongs to the same fault family as 20261203T230854Z-controlcatalog-listcontrols-returns-stale-control-text-under-generated.md but is filed separately because that issue's replay pointer does not carry this step, so a fix validated only against that issue would never re-run it.

Cause 1 of 1: ListControls omits the published SECRETSMANAGER_USING_CMK control and returns a locally minted substitute.

AWS: Smithy com.amazonaws.controlcatalog#ListControls (POST /list-controls; output ListControlsResponse.Controls is @required; paginated items=Controls). Each element is a ControlSummary whose Arn is @required with pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$ and is the control's stable published identity; Aliases is documented as "a list of alternative identifiers for the control. These are human-readable designators"; Name and Description are @required console-facing text; CreateTime is "a timestamp that notes the time when the control was released". The specific ARN, alias, release time and wording AWS publishes for this control are recorded behavior only - the fixture records them. The requirement is that the published control is returned under its published Arn with its published Aliases, Name, Description and CreateTime.

Emulator: HTTP 200, but the published element is reported `missing` and an `extra` element with a generated 25-hex-character control ARN, `Aliases: []`, superseded console wording and an unrelated CreateTime is returned in its place. The only member the substitute preserves is Implementation {Type: AWS::Config::ConfigRule, Identifier: SECRETSMANAGER_USING_CMK}. Hypothesis: the catalog row is hand-authored in the emulator from an older snapshot of the AWS Config rule descriptions, with the ARN minted locally.

Why: the Arn is the control's identity, so an ARN captured from AWS resolves to nothing here and one returned by the emulator is unusable against AWS; with Aliases empty, resolving the designator CONFIG.SECRETSMANAGER.DT.1 onto a control fails. The substituted Description also states a different compliance rule - it judges a secret against the AWS managed key aws/secretsmanager rather than against the default AWS KMS key - so a caller that surfaces this text to auditors publishes the wrong rule.

Fix: the controlcatalog control-catalog seed data and the ListControls handler/serializer that pages over it (services/service-com-amazonaws-controlcatalog-controlcatalog) - Arn, Aliases, Name, Description and CreateTime must come from the published catalog entry rather than be generated.

Traces: fixture controlcatalog-catalog-list-controls-aws-config-configrule, step task#669.

## Evidence
Step controlcatalog-catalog-list-controls-aws-config-configrule#task#669, verdict mismatch, expected status 200 / actual status 200.
Expected $.Controls[Arn="arn:aws:controlcatalog:::control/cvyb00yl82opa9octif63s9b1"] = {'Aliases': ['CONFIG.SECRETSMANAGER.DT.1'], 'Behavior': 'DETECTIVE', 'CreateTime': 1594771200.0, 'Description': 'Checks if all secrets in AWS Secrets Manager are encrypted using an AWS Key Management Service (AWS KMS) customer master key (CMK). This rule is NON_COMPLIANT if a secret is encrypted using the default AWS KMS key', 'GovernedProviders': ['AWS'], 'GovernedResources': ['AWS::SecretsManager::Secret'], 'Implementation': {'Identifier': 'SECRETSMANAGER_USING_CMK', 'Type': 'AWS::Config::ConfigRule'}, 'Name': 'Checks if all secrets in AWS Secrets Manager are encrypted using an AWS Key Management Service (AWS KMS) customer master key (CMK)', 'ParameterRequirementSummary': 'OPTIONAL', 'Severity': 'MEDIUM'} - reported missing.
Actual extra $.Controls[Arn="arn:aws:controlcatalog:::control/46fd5a8ac1f9786157000c2bd"] = {'Aliases': [], 'Name': 'Checks if all secrets in AWS Secrets Manager are encrypted using a customer managed key that was created in AWS Key Management Service (AWS KMS)', 'Description': '... The rule is NON_COMPLIANT if a secret is encrypted using the AWS managed key aws/secretsmanager.', 'CreateTime': 1688515200, 'Implementation': {'Type': 'AWS::Config::ConfigRule', 'Identifier': 'SECRETSMANAGER_USING_CMK'}}.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule and stop at step task#669.
3. Locate the returned ControlSummary whose Implementation.Identifier is SECRETSMANAGER_USING_CMK and compare its Arn, Aliases, Name, Description and CreateTime with the recorded response.
