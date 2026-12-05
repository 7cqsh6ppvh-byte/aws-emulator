Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#89
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/2qk419909irkwq4l3uistcphn"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/b9e43504fc9b24550f14e2bdb"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/1m3wi9y66gi199vwyqmu4lm4l"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/f54b97344d3908e39416d49a2"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/9msdhdahlvjr0j2jj6kguvzyn"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/f0ce526b8e09f630106d06386"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/36c50c4d19da42ad6834c3f82"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/n761ztipe2x0pp5mgaid4dnn"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/5b90acb70a2c0d2ea9bb3dc9f"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/6qg13kdauc354l7fv9aowjnkk"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/4e5dfe6288f253207cab9949a"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/bp9l5hn2iig6rjuabn3xvwkf1"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/52681cb765cc63192f0a31581"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/5cnql6so7p7bs0khdjodjr9e2"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/6u0kww8esj0lcjf72i3duupeu"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/7e8c53948894cbbf6fd7f844d"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/08a864fb6f9fea71c067a13a2"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/ld3b6fk2215jn9op0jlk15e2"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/4a5ee4bce6fc28c197ca658ec"]
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/b11dsp1kbt9r0e3wbju3sayip"]
Issue-Commit: 431d72cc0e8911bf313ed107390b1b61b6b93bb6

# controlcatalog ListControls fabricates hex control identifiers instead of catalog-assigned ARNs

> _Note: this issue was identified against the code base at commit `431d72cc0e8911bf313ed107390b1b61b6b93bb6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
This bundle has TEN causes. All ten are the same fault seen on ten different published AWS Config managed-rule controls: instead of serving the catalog's ControlSummary, ListControls emits a locally authored row for the same Implementation.Identifier under a generated 33-hex-character control id, with Aliases emptied and CreateTime invented. The replayed diff therefore shows the published entry as 'missing' and the emulator's substitute as 'extra' in the same page. An existing open issue, 20261203T230854Z-controlcatalog-listcontrols-mints-synthetic-control-arns-and-drops.md, describes the same family but does not carry these replay keys (the replay reports no owner for any of the ten clusters), so they are filed here and must each be closed.

AWS (applies to all ten causes): Smithy: ListControls (POST /list-controls, 200) -> ListControlsResponse.Controls (@required list of ControlSummary). ControlSummary.Arn is @required, target ControlArn, @length min 34 max 2048, @pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$ - the id segment is assigned by the catalog and is the stable identity of the control, the same value GetControl and ListControlMappings accept. ControlSummary.Aliases is documented as 'A list of alternative identifiers for the control. These are human-readable designators, such as SH.S3.1' and is populated for Config-managed-rule controls (e.g. CONFIG.<SERVICE>.DT.<n> or AWS-GR_<RULE>). ControlSummary.CreateTime is documented as 'A timestamp that notes the time when the control was released (start of its life) as a governance capability in Amazon Web Services' - a fixed catalog property, not a per-run value. The requirement is: for a given Implementation {Type: AWS::Config::ConfigRule, Identifier: <RULE>} the response must carry the catalog's own Arn, its Aliases list and its release CreateTime.

Emulator (applies to all ten causes): status 200, but the page contains a row whose Arn is a freshly minted 33-hex-digit id (not the catalog id), whose Aliases is [], and whose CreateTime is an unrelated epoch second; the catalog's row for the same rule identifier is absent. Replay reports one 'missing' key for the published ARN and one 'extra' key for the emulator-authored ARN per cause.

Why: The control ARN is the join key for the whole Control Catalog surface. A client that reads ListControls and then calls GetControl / ListControlMappings / controltower EnableControl with the returned ARN passes an id the service does not know, and a client that resolves a control by alias (CONFIG.ATHENA.DT.1, AWS-GR_*) finds nothing because Aliases is empty. CreateTime-based filtering and catalog change detection also mis-sort.

Fix: The ListControls state/seed data for the AWS::Config::ConfigRule implementation type, plus the serializer that fills ControlSummary.Arn, Aliases and CreateTime - the rows must be carried from the published catalog rather than generated per rule identifier.

Cause 1 of 10: rule identifier ATHENA_WORKGROUP_ENCRYPTED_AT_REST. Published Aliases ['CONFIG.ATHENA.DT.1']; emulator serves Aliases [] under a generated ARN and a different CreateTime. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#89.
Cause 2 of 10: rule identifier CLOUDTRAIL_S3_DATAEVENTS_ENABLED. Published Aliases ['CONFIG.CLOUDTRAIL.DT.5']; emulator serves Aliases [], a generated ARN, a different CreateTime, and also a reworded Description ('...if trails that log data events for S3 buckets are not configured' instead of the catalog's '...if there are trails or if no trails record S3 data events'). Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#149.
Cause 3 of 10: rule identifier DAX_ENCRYPTION_ENABLED. Published Aliases ['CONFIG.DAX.DT.2'] and Name 'Checks if Amazon DynamoDB Accelerator (DAX) clusters are encrypted'; emulator serves Aliases [], a generated ARN, a different CreateTime, and Name 'Checks that Amazon DynamoDB Accelerator (DAX) clusters are encrypted'. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#197.
Cause 4 of 10: rule identifier EKS_CLUSTER_LOGGING_ENABLED. Published Aliases ['CONFIG.EKS.DT.4']; emulator serves Aliases [], a generated ARN and a different CreateTime. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#322.
Cause 5 of 10: rule identifier ELASTICACHE_REPL_GRP_ENCRYPTED_AT_REST. Published Aliases ['CONFIG.ELASTICACHE.DT.6'] and ParameterRequirementSummary OPTIONAL; emulator serves Aliases [], a generated ARN, a different CreateTime, ParameterRequirementSummary NONE and a Description that drops the approvedKMSKeyArns parameter clause. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#332.
Cause 6 of 10: rule identifier ELASTICACHE_REPL_GRP_ENCRYPTED_IN_TRANSIT. Published Aliases ['CONFIG.ELASTICACHE.DT.8']; emulator serves Aliases [], a generated ARN, a different CreateTime and a reworded Description. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#333.
Cause 7 of 10: rule identifier EMR_MASTER_NO_PUBLIC_IP. Published Aliases ['AWS-GR_EMR_MASTER_NO_PUBLIC_IP'] and Name 'Detect whether any Amazon EMR cluster master nodes have public IP addresses'; emulator serves Aliases [], a generated ARN, a different CreateTime and the Config-rule wording instead of the catalog's guardrail Name/Description. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#359.
Cause 8 of 10: rule identifier KINESIS_STREAM_ENCRYPTED. Published Aliases ['CONFIG.KINESIS.DT.2']; emulator serves Aliases [], a generated ARN and a different CreateTime. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#461.
Cause 9 of 10: rule identifier MSK_IN_CLUSTER_NODE_REQUIRE_TLS. Published Aliases ['CONFIG.MSK.DT.5']; emulator serves Aliases [], a generated ARN and a different CreateTime. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#497.
Cause 10 of 10: rule identifier OPENSEARCH_HTTPS_REQUIRED. Published Aliases ['CONFIG.OPENSEARCH.DT.12']; emulator serves Aliases [], a generated ARN and a different CreateTime. Trace: controlcatalog-catalog-list-controls-aws-config-configrule#task#529.

## Evidence
All ten clusters: verdict mismatch, expected_status 200, actual_status 200, divergence_key service=controlcatalog|ListControls|status=200->200|keys=$.Controls[Arn="<published>"],$.Controls[Arn="<generated>"]; each reports the published ControlSummary as 'missing' and the emulator-authored one as 'extra'.
Example (cause 1, task#89) - Expected element: {'Aliases': ['CONFIG.ATHENA.DT.1'], 'Arn': 'arn:aws:controlcatalog:::control/2qk419909irkwq4l3uistcphn', 'Behavior': 'DETECTIVE', 'CreateTime': 1686873600.0, 'Implementation': {'Identifier': 'ATHENA_WORKGROUP_ENCRYPTED_AT_REST', 'Type': 'AWS::Config::ConfigRule'}, 'ParameterRequirementSummary': 'NONE', 'Severity': 'MEDIUM', 'GovernedResources': ['AWS::Athena::WorkGroup'], 'GovernedProviders': ['AWS']}. Actual element: {'Arn': 'arn:aws:controlcatalog:::control/b9e43504fc9b24550f14e2bdb', 'Aliases': [], 'CreateTime': 1627344000, ...}.
Example (cause 5, task#332) - expected ParameterRequirementSummary OPTIONAL, got NONE; expected Description "...The rule is NON_COMPLIANT for an ElastiCache replication group if 'AtRestEncryptionEnabled' is disabled or if the KMS key ARN does not match the approvedKMSKeyArns parameter.", got "...The rule is NON_COMPLIANT if 'AtRestEncryptionEnabled' is disabled."
The literal ARN ids and epoch seconds above are values from one recording; the requirement is that the catalog's own Arn/Aliases/CreateTime are served for the given Implementation.Identifier.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule.
3. At step task#89 (cause 1) inspect the returned $.Controls for the row whose Implementation.Identifier is ATHENA_WORKGROUP_ENCRYPTED_AT_REST: its Arn is a generated 33-hex id, Aliases is [] and CreateTime does not match the catalog's release time.
4. Repeat for the other nine causes at steps task#149, task#197, task#322, task#332, task#333, task#359, task#461, task#497 and task#529, each keyed by its rule identifier listed in the description.
