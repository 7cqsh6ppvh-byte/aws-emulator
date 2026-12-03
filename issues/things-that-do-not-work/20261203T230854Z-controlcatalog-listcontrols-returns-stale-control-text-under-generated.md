Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#428
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/1d908j9c0qtyr5vq7mora1ht2"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/e9f2b65bf1029dbd2dbfe4622"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/4kbh6euysu0ufxhdzh76kq6rd"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/d35e667e488347ee1c153e764"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/1f136c4f22778c6255834bb77"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/3a7k1z5o943itc77t9ekmnykr"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/97cfd23a84ee2c0650ed386a3"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/uoq8qmmfrrflt27ud1nb5cc7"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/b8a1se57djwbr7y1vmk45gs4e"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/c30c53595762411920762f652"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/148ce89887c2443a32b95e9cd"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/cyhjhc3mpovjzguuvlzsneso3"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/50z1ot237wl8u1lv5ufau6qqo"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/840b20456c5a0b2c58653ca2d"]
Issue-Commit: 6023709c53023837027d933f256c97e8f94df97a

# controlcatalog ListControls returns stale control text under generated ARNs for storage and security controls

> _Note: this issue was identified against the code base at commit `6023709c53023837027d933f256c97e8f94df97a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
EIGHT causes. Same fault family as the other ListControls bundles, on the networking/KMS/RDS/S3/Secrets Manager/VPC controls: the published ControlSummary is absent and a locally authored substitute with a generated control ARN, an empty Aliases list, superseded console Name/Description text and an unrelated CreateTime is returned in its place. Severity is correct in this bundle. Controls are named by Implementation.Identifier because that is the only member the substitute preserves.

AWS (applies to all eight causes): Smithy com.amazonaws.controlcatalog#ListControls (POST /list-controls, output Controls @required, paginated) returns ControlSummary elements. Arn is @required with pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$; Aliases is "a list of alternative identifiers for the control ... human-readable designators"; Name and Description are @required console-facing text; CreateTime is the control's release time. The concrete published ARN, alias, text and release time per control are recorded behavior only - the fixture records them. The requirement is that a published control is returned under its published Arn with its published Aliases, Name, Description and CreateTime.

Emulator (applies to all eight causes): HTTP 200, the published element reported `missing`, an `extra` element with a generated ARN suffix, `Aliases: []`, superseded wording and an unrelated CreateTime. Hypothesis: catalog rows are hand-authored in the emulator from an older snapshot of the AWS Config rule descriptions, with ARNs minted locally.

Why (applies to all eight causes): clients identify controls by Arn and by alias. With a generated Arn, a control ARN obtained from AWS resolves to nothing and an ARN obtained from the emulator is not usable against AWS; with Aliases empty, mapping a CONFIG.* / AWS-GR_* designator onto a control fails. The stale Description also changes the stated compliance rule (for example whether the rule keys off 'unusedForDays' or a fixed 90 days, or whether a secret is judged against the AWS managed key aws/secretsmanager), so a caller that surfaces this text to auditors publishes the wrong rule.

Fix (applies to all eight causes): the controlcatalog control-catalog seed data and the ListControls handler/serializer that pages over it (services/service-com-amazonaws-controlcatalog-controlcatalog) - populate Arn, Aliases, Name, Description and CreateTime from the published catalog entry.

Cause 1 of 8 - INTERNET_GATEWAY_AUTHORIZED_VPC_ONLY. Expected Arn .../control/1d908j9c0qtyr5vq7mora1ht2, Aliases ['CONFIG.EC2.DT.17'], Description naming AuthorizedVpcIds, CreateTime 1558310400; emulator served Arn .../control/e9f2b65bf1029dbd2dbfe4622, Aliases [], the vaguer 'attached to an unauthorized VPC' wording, CreateTime 1569974400. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#428.

Cause 2 of 8 - KMS_CMK_NOT_SCHEDULED_FOR_DELETION. Expected Arn .../control/4kbh6euysu0ufxhdzh76kq6rd, Aliases ['CONFIG.KMS.DT.1'], CreateTime 1559174400; emulator served Arn .../control/d35e667e488347ee1c153e764, Aliases [], CreateTime 1546387200 and the older 'KMS keys (KMS keys)' wording. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#462.

Cause 3 of 8 - RDS_LOGGING_ENABLED. Expected Arn .../control/3a7k1z5o943itc77t9ekmnykr, Aliases ['CONFIG.RDS.DT.27'], CreateTime 1594166400; emulator served Arn .../control/1f136c4f22778c6255834bb77, Aliases [], CreateTime 1637280000. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#556.

Cause 4 of 8 - RDS_MULTI_AZ_SUPPORT. Expected Arn .../control/uoq8qmmfrrflt27ud1nb5cc7, Aliases ['CONFIG.RDS.DT.33'], Description 'Checks whether high availability is enabled for your RDS DB instances.', CreateTime 1474416000; emulator served Arn .../control/97cfd23a84ee2c0650ed386a3, Aliases [], a Description with an added NON_COMPLIANT clause, CreateTime 1562284800. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#558.

Cause 5 of 8 - S3_BUCKET_ACL_PROHIBITED. Expected Arn .../control/b8a1se57djwbr7y1vmk45gs4e, Aliases ['CONFIG.S3.DT.16'], CreateTime 1637193600; emulator served Arn .../control/c30c53595762411920762f652, Aliases [], CreateTime 1603497600 and lower-cased 'buckets' wording. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#616.

Cause 6 of 8 - SECRETSMANAGER_SECRET_UNUSED. Expected Arn .../control/cyhjhc3mpovjzguuvlzsneso3, Aliases ['CONFIG.SECRETSMANAGER.DT.3'], Name/Description stating the fixed 90-day window, CreateTime 1779840000; emulator served Arn .../control/148ce89887c2443a32b95e9cd, Aliases [], the parameterised 'unusedForDays' wording, CreateTime 1597881600. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#668.

Cause 7 of 8 - SECRETSMANAGER_USING_CMK. Expected Arn .../control/cvyb00yl82opa9octif63s9b1, Aliases ['CONFIG.SECRETSMANAGER.DT.1'], the customer-master-key (CMK) wording, CreateTime 1594771200; emulator served Arn .../control/46fd5a8ac1f9786157000c2bd, Aliases [], the 'customer managed key ... aws/secretsmanager' wording, CreateTime 1688515200. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#669.

Cause 8 of 8 - SUBNET_AUTO_ASSIGN_PUBLIC_IP_DISABLED. Expected Arn .../control/50z1ot237wl8u1lv5ufau6qqo, Aliases ['AWS-GR_SUBNET_AUTO_ASSIGN_PUBLIC_IP_DISABLED'], Name 'Detect whether any Amazon VPC subnets are assigned a public IP address', Description stating both the COMPLIANT and NON_COMPLIANT conditions, CreateTime 1638230400; emulator served Arn .../control/840b20456c5a0b2c58653ca2d, Aliases [], the 'Checks if ...' wording with only the NON_COMPLIANT clause, CreateTime 1575590400. Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#694.

No open issue covers ListControls; the existing controlcatalog issues cover ListCommonControls, ListControlMappings, GetControl, ListDomains and ListObjectives.

## Evidence
All eight steps are verdict mismatch on fixture controlcatalog-catalog-list-controls-aws-config-configrule, expected status 200 / actual status 200, each reporting one `missing` published ControlSummary and one `extra` locally minted ControlSummary sharing the Implementation.Identifier.

Representative (task#428):
Expected $.Controls[Arn="arn:aws:controlcatalog:::control/1d908j9c0qtyr5vq7mora1ht2"] = {'Aliases': ['CONFIG.EC2.DT.17'], 'Behavior': 'DETECTIVE', 'CreateTime': 1558310400.0, 'Description': 'Checks if internet gateways are attached to an authorized virtual private cloud (Amazon VPC). The rule is NON_COMPLIANT if internet gateways are attached to a VPC not listed in AuthorizedVpcIds.', 'GovernedProviders': ['AWS'], 'GovernedResources': ['AWS::EC2::InternetGateway'], 'Implementation': {'Identifier': 'INTERNET_GATEWAY_AUTHORIZED_VPC_ONLY', 'Type': 'AWS::Config::ConfigRule'}, 'ParameterRequirementSummary': 'OPTIONAL', 'Severity': 'HIGH'} - reported missing.
Actual extra $.Controls[Arn="arn:aws:controlcatalog:::control/e9f2b65bf1029dbd2dbfe4622"] = same Implementation.Identifier, 'Aliases': [], Description '... attached to an unauthorized VPC.', 'CreateTime': 1569974400.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule.
3. Inspect steps task#428, task#462, task#556, task#558, task#616, task#668, task#669 and task#694. In each, locate the returned ControlSummary with the Implementation.Identifier named in the cause and compare its Arn, Aliases, Name, Description and CreateTime with the recorded response.
