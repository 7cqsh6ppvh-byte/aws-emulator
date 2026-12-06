Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#531
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/busl8v9ammpova2fu55ho38xr"].CreateTime
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/busl8v9ammpova2fu55ho38xr"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/do409wxz0xclk1rdfnmfnvshi"].CreateTime
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/do409wxz0xclk1rdfnmfnvshi"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/7a1sn8cow33mgz8w5pp5hoyqr"].CreateTime
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/7a1sn8cow33mgz8w5pp5hoyqr"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/2i4ram4ies12xq8qqfu4sj959"].CreateTime
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/733aqnvt31s52f1avti1exmx2"].CreateTime
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/733aqnvt31s52f1avti1exmx2"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/3b7ib9mi87kcw90atgx2nboax"].CreateTime
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/3b7ib9mi87kcw90atgx2nboax"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/csnvrw7mgr6rhsxaubf2tjvor"].CreateTime
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/e2295tj5r7h3b8s220ma33bxd"].CreateTime
Issue-Commit: ed5b6f60b6a7f9655a2788cf66d91683a59b42be

# ListControls serves wrong CreateTime and reworded Description for published Config controls

> _Note: this issue was identified against the code base at commit `ed5b6f60b6a7f9655a2788cf66d91683a59b42be`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
This issue bundles 8 causes, all one shared fault: for controls that the emulator DOES return under the correct catalog-assigned ARN, the per-control metadata it attaches is not the published metadata. `ControlSummary.CreateTime` is populated from some unrelated value instead of the control's catalog release timestamp, and `ControlSummary.Description` is a paraphrase of the published text rather than the published text itself. Both members are stable, catalog-published facts, not per-run values: Smithy `ControlSummary.CreateTime` is documented as "A timestamp that notes the time when the control was released (start of its life) as a governance capability in Amazon Web Services", and `ControlSummary.Description` (required) as "A description of the control, as it may appear in the console." Every cause below is a 200 -> 200 mismatch on `$.Controls[Arn=...]`, so status and envelope are right and only the record contents diverge. All eight were observed on fixture `controlcatalog-catalog-list-controls-aws-config-configrule`, i.e. the AWS Config managed-rule slice of the catalog, which suggests one shared seed table feeding every one of them.

The recurring Description defect is a systematic rewording, not random text: the emulator swaps the published article in the fixed sentence frame ("The rule is NON_COMPLIANT if ..." <-> "This rule is NON_COMPLIANT if ..."), expands or contracts the service short name ("S3 bucket" -> "Amazon S3 bucket", "SageMaker notebook instance" -> "Amazon SageMaker notebook instance"), drops a comma before a trailing "or if ..." clause, and in one case substitutes an entirely different second sentence naming a different parameter. In each of these strings the WHOLE text is fixed published text for that control ARN -- there are no request- or state-derived variable parts in a control Description at all -- so any wording difference is a defect.

Cause 1 of 8: control `arn:aws:controlcatalog:::control/busl8v9ammpova2fu55ho38xr` (OpenSearch domain log publishing).
  AWS: Smithy `ControlSummary.CreateTime` (Timestamp, catalog release time) and `ControlSummary.Description` (String, required). Recorded response: CreateTime 1635897600.0; Description "Checks if Amazon OpenSearch Service domains are configured to send logs to Amazon CloudWatch Logs. The rule is NON_COMPLIANT if logging is not configured."
  Emulator: CreateTime 1617580800; Description "Checks if Amazon OpenSearch Service domains are configured to send logs to Amazon CloudWatch Logs. This rule is NON_COMPLIANT if logging is not configured." ("The rule" rewritten to "This rule").
  Why: a client that keys a compliance inventory on control release date computes the wrong control age and the wrong "new since" set; a client that string-matches or diffs the published description against its own copy of the catalog sees a spurious change on every poll.
  Fix: the ListControls seed/state table for the Config managed-rule control set -- the row's CreateTime and Description columns -- not the serializer, since the surrounding record serializes correctly.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#531.

Cause 2 of 8: control `arn:aws:controlcatalog:::control/do409wxz0xclk1rdfnmfnvshi` (RDS enhanced monitoring).
  AWS: recorded response gives CreateTime 1779840000.0 and Description "Checks if enhanced monitoring is enabled for Amazon RDS instances. This rule is NON_COMPLIANT if 'monitoringInterval' is '0' in the configuration item of the RDS instance, or if 'monitoringInterval' does not match the rule parameter value."
  Emulator: CreateTime 1534550400; Description "Checks if enhanced monitoring is enabled for Amazon RDS instances. The rule is NON_COMPLIANT if 'monitoringInterval' is '0' in the configuration item of the RDS instance or if 'monitoringInterval' does not match the rule parameter value." ("This rule" rewritten to "The rule", and the comma before "or if" dropped).
  Why: as Cause 1 -- the CreateTime is off by years, and the description text no longer matches the published catalog string.
  Fix: same seed/state table row.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#547.

Cause 3 of 8: control `arn:aws:controlcatalog:::control/7a1sn8cow33mgz8w5pp5hoyqr` (Redshift cluster encryption).
  AWS: recorded response gives CreateTime 1597449600.0 and Description "Checks if Amazon Redshift clusters are encrypted. The rule is COMPLIANT if encryption is enabled. The rule is NON_COMPLIANT if the cluster is not encrypted or if the encryption key is different from the key provided in the rule parameter."
  Emulator: CreateTime 1652054400; Description "Checks if Amazon Redshift clusters are encrypted. The rule is NON_COMPLIANT if an Amazon Redshift cluster is not encrypted or is encrypted with a key other than the one provided in the kmsKeyArn parameter." This is the worst of the eight: the published text's COMPLIANT sentence is dropped entirely and the NON_COMPLIANT sentence is rewritten to name a concrete parameter (`kmsKeyArn`) that the published text does not name.
  Why: the emulator asserts a specific parameter name the real catalog does not, so a client that parses control descriptions to discover parameter names derives a parameter that does not exist, and the COMPLIANT semantics are lost.
  Fix: same seed/state table row.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#574.

Cause 4 of 8: control `arn:aws:controlcatalog:::control/2i4ram4ies12xq8qqfu4sj959`.
  AWS: recorded response gives CreateTime 1594771200.0. Description matches, so this row's text is correct and only the timestamp is wrong.
  Emulator: CreateTime 1670716800.
  Why: as Cause 1, for the CreateTime half only. This cause proves the two columns are independently wrong -- a fix that only corrects Description leaves it failing.
  Fix: same seed/state table row, CreateTime column.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#619.

Cause 5 of 8: control `arn:aws:controlcatalog:::control/733aqnvt31s52f1avti1exmx2` (S3 bucket encrypted with AWS KMS).
  AWS: recorded response gives CreateTime 1587081600.0 and Description "Checks if the S3 buckets are encrypted with AWS Key Management Service (AWS KMS). The rule is NON_COMPLIANT if the S3 bucket is not encrypted with an AWS KMS key."
  Emulator: CreateTime 1652054400; Description "... The rule is NON_COMPLIANT if the Amazon S3 bucket is not encrypted with an AWS KMS key." ("the S3 bucket" expanded to "the Amazon S3 bucket").
  Why: as Cause 1.
  Fix: same seed/state table row.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#630.

Cause 6 of 8: control `arn:aws:controlcatalog:::control/3b7ib9mi87kcw90atgx2nboax` (SageMaker notebook instance KMS key).
  AWS: recorded response gives CreateTime 1564012800.0 and Description "Checks if an AWS Key Management Service (AWS KMS) key is configured for an Amazon SageMaker notebook instance. The rule is NON_COMPLIANT if 'KmsKeyId' is not specified for the SageMaker notebook instance."
  Emulator: CreateTime 1631577600; Description "... The rule is NON_COMPLIANT if 'KmsKeyId' is not specified for the Amazon SageMaker notebook instance." ("the SageMaker notebook instance" expanded to "the Amazon SageMaker notebook instance").
  Why: as Cause 1.
  Fix: same seed/state table row.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#662.

Cause 7 of 8: control `arn:aws:controlcatalog:::control/csnvrw7mgr6rhsxaubf2tjvor`.
  AWS: recorded response gives CreateTime 1779840000.0. Description matches.
  Emulator: CreateTime 1659139200.
  Why: as Cause 4 -- CreateTime only.
  Fix: same seed/state table row, CreateTime column.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#714.

Cause 8 of 8: control `arn:aws:controlcatalog:::control/e2295tj5r7h3b8s220ma33bxd`.
  AWS: recorded response gives CreateTime 1594166400.0. Description matches.
  Emulator: CreateTime 1537920000.
  Why: as Cause 4 -- CreateTime only.
  Fix: same seed/state table row, CreateTime column.
  Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#717.

Relation to open issues: several ListControls issues are already open on this service -- "controlcatalog ListControls mints synthetic control ARNs and drops Aliases for published Config controls", "controlcatalog ListControls fabricates hex control identifiers instead of catalog-assigned ARNs", "controlcatalog ListControls returns stale control text under generated ARNs for storage and security controls", "controlcatalog ListControls downgrades and inflates published control Severity values" and "controlcatalog ListControls pages omit the published Config managed-rule controls entirely". None of them owns the replay keys above (the replay reported these 8 clusters unowned). Those issues are about the ARN the record is served under, its Aliases, its Severity, or the record being absent; these 8 causes are about CreateTime and Description on records served under the CORRECT published ARN, so correcting the ARN minting alone will not close them.

## Evidence
All eight clusters are verdict=mismatch with expected_status 200 and actual_status 200 -- only `$.Controls[Arn=...]` member values diverge. Each cluster has affected_count 1.

1. task#531 $.Controls[Arn="arn:aws:controlcatalog:::control/busl8v9ammpova2fu55ho38xr"].CreateTime: expected 1635897600.0, got 1617580800; .Description: expected 'Checks if Amazon OpenSearch Service domains are configured to send logs to Amazon CloudWatch Logs. The rule is NON_COMPLIANT if logging is not configured.', got 'Checks if Amazon OpenSearch Service domains are configured to send logs to Amazon CloudWatch Logs. This rule is NON_COMPLIANT if logging is not configured.'
2. task#547 $.Controls[Arn=".../do409wxz0xclk1rdfnmfnvshi"].CreateTime: expected 1779840000.0, got 1534550400; .Description: expected "Checks if enhanced monitoring is enabled for Amazon RDS instances. This rule is NON_COMPLIANT if 'monitoringInterval' is '0' in the configuration item of the RDS instance, or if 'monitoringInterval' does not match the rule parameter value.", got "Checks if enhanced monitoring is enabled for Amazon RDS instances. The rule is NON_COMPLIANT if 'monitoringInterval' is '0' in the configuration item of the RDS instance or if 'monitoringInterval' does not match the rule parameter value."
3. task#574 $.Controls[Arn=".../7a1sn8cow33mgz8w5pp5hoyqr"].CreateTime: expected 1597449600.0, got 1652054400; .Description: expected 'Checks if Amazon Redshift clusters are encrypted. The rule is COMPLIANT if encryption is enabled. The rule is NON_COMPLIANT if the cluster is not encrypted or if the encryption key is different from the key provided in the rule parameter.', got 'Checks if Amazon Redshift clusters are encrypted. The rule is NON_COMPLIANT if an Amazon Redshift cluster is not encrypted or is encrypted with a key other than the one provided in the kmsKeyArn parameter.'
4. task#619 $.Controls[Arn=".../2i4ram4ies12xq8qqfu4sj959"].CreateTime: expected 1594771200.0, got 1670716800 (sole divergent key).
5. task#630 $.Controls[Arn=".../733aqnvt31s52f1avti1exmx2"].CreateTime: expected 1587081600.0, got 1652054400; .Description: expected '... The rule is NON_COMPLIANT if the S3 bucket is not encrypted with an AWS KMS key.', got '... The rule is NON_COMPLIANT if the Amazon S3 bucket is not encrypted with an AWS KMS key.'
6. task#662 $.Controls[Arn=".../3b7ib9mi87kcw90atgx2nboax"].CreateTime: expected 1564012800.0, got 1631577600; .Description: expected "... 'KmsKeyId' is not specified for the SageMaker notebook instance.", got "... 'KmsKeyId' is not specified for the Amazon SageMaker notebook instance."
7. task#714 $.Controls[Arn=".../csnvrw7mgr6rhsxaubf2tjvor"].CreateTime: expected 1779840000.0, got 1659139200 (sole divergent key).
8. task#717 $.Controls[Arn=".../e2295tj5r7h3b8s220ma33bxd"].CreateTime: expected 1594166400.0, got 1537920000 (sole divergent key).

Model citation: smithy_query operation=ListControls -> POST /list-controls, output `Controls` (required, list of ControlSummary), errors AccessDeniedException 403 / InternalServerException 500 / ThrottlingException 429 / ValidationException 400. smithy_query shape=ControlSummary -> `Arn` required (pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$), `Name` required, `Description` required, `CreateTime` Timestamp = "the time when the control was released (start of its life) as a governance capability in Amazon Web Services".

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the bound wire corpus (trace set simparity-wire-aws-v1) with replay_wire_corpus().
2. Fixture `controlcatalog-catalog-list-controls-aws-config-configrule` drives POST /list-controls (controlcatalog ListControls) across the AWS Config managed-rule slice of the catalog.
3. For the representative, look at step `task#531`: locate the returned element of `$.Controls` whose `Arn` is `arn:aws:controlcatalog:::control/busl8v9ammpova2fu55ho38xr` and compare its `CreateTime` and `Description` against the recorded response. CreateTime comes back 1617580800 instead of 1635897600, and the Description's fixed sentence frame reads "This rule is NON_COMPLIANT ..." where the published text reads "The rule is NON_COMPLIANT ...".
4. Repeat for steps task#547, task#574, task#619, task#630, task#662, task#714 and task#717 of the same fixture, matching each returned control by its `Arn` as listed in the evidence. task#619, task#714 and task#717 diverge on CreateTime alone; the rest diverge on both CreateTime and Description.
5. Each step returns HTTP 200 with a well-formed ListControlsResponse, so the divergence is only visible by comparing member values of the matched `$.Controls` element -- not by status.
