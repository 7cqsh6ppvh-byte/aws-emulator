Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-get-control
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-get-control controlcatalog-catalog-list-common-controls controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|GetControl|2xx->2xx|$.Description
Issue-Key: controlcatalog|GetControl|2xx->2xx|$.Name
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/5yzdn1jhn60588yu7iqnu8x1r"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/dvee4q3r972gq3dj8tt4r4c42"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/k4b8tmnadiv915jzngfb56ck"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/k4b8tmnadiv915jzngfb56ck"].Name
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/2x8lnap9dmj8q5mw1d7eig0d1"].Description
Issue-Key: controlcatalog|ListCommonControls|2xx->2xx|$.CommonControls[Arn="arn:aws:controlcatalog:::common-control/cka0tukunopu3vqts04wqfq2z"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/elhhqhejew66ubuqpf8ankj1n"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/elhhqhejew66ubuqpf8ankj1n"].Name
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/e7iqv7b0qx6hcpw912qqrmadf"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/br8f3rbgtez3tn85jjem3nom"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/4umpryrg5l61yhv1ixcdou0ma"].Description
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/4umpryrg5l61yhv1ixcdou0ma"].Name
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[Arn="arn:aws:controlcatalog:::control/91sn66egshnk7jeyn0k6p5z8q"].Description
Issue-Commit: 7745dc02f22ad684d621a02b631e0dd9f7a80494

# controlcatalog catalog records serve emulator-authored Name and Description text

> _Note: this issue was identified against the code base at commit `7745dc02f22ad684d621a02b631e0dd9f7a80494`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetControl

## Description
NINE causes, all one shared fault: the controlcatalog records the emulator serves carry hand-written summaries in `Name` and `Description` instead of the published catalog text, on all three read paths (GetControl, ListControls, ListCommonControls). A fixer must close all nine before submitting.

Shared AWS grounding: Smithy (services/service-com-amazonaws-controlcatalog-controlcatalog) — GetControl output `Name` and `Description` are @required String, CommonControlSummary and ControlSummary carry the same two members; the model places no constraint on the text, so the requirement is the published catalog record itself and the expectation is recorded behavior only. The catalog is a published, account-independent data set: the text for a given control/common-control ARN is fixed, not generated, so a paraphrase is a defect even when it is semantically close. Shared Fix: the controlcatalog catalog seed/state records that GetControl, ListControls and ListCommonControls read must carry the published Name/Description strings verbatim; the handlers must echo them unmodified rather than emitting a rewritten summary.

Cause 1 of 9 — GetControl, EC2 security-group ingress control (fixture controlcatalog-catalog-get-control, step task#4).
AWS: 200 with Name 'Require that any Amazon EC2 security group rule does not use the source IP range 0.0.0.0/0 or ::/0 for specific high-risk ports' and a Description enumerating the full high-risk port list (3389, 20, 23, 110, 143, 3306, 8080, 1433, 9200, 9300, 25, 445, 135, 21, 1434, 4333, 5432, 5500, 5601, 22, 3000, 5000, 8088, 8888). Recorded behavior only (model constrains neither string).
Emulator: 200, but Name 'Require an Amazon EC2 security group to restrict remote server administration ports at creation' and Description 'Rejects a CloudFormation deployment that would create an Amazon EC2 security group allowing ingress from 0.0.0.0/0 or ::/0 to the remote server administration ports 22 and 3389.' — a narrower, re-authored control (two ports, deploy-time guard) in place of the published detective wording.
Why: a client that selects or displays controls by their published name/description picks the wrong control, and the port scope it reports to an operator is wrong.

Cause 2 of 9 — ListCommonControls, data-integrity common controls (controlcatalog-catalog-list-common-controls, task#39).
AWS: common-control/5yzdn1jhn60588yu7iqnu8x1r Description 'Maintain different versions of data to enable recovery and comparison of previous state in case of data corruption or loss.'; common-control/dvee4q3r972gq3dj8tt4r4c42 Description 'Generate unique identifiers for data to enable change and corruption detection and provide authentication, non-repudiation, and integrity to data. This includes the implementation and use of hashing, checksum validation, and digital or electronic signatures.'
Emulator: 200 with paraphrases — 'Keep the versions of data, so that a change to it is identifiable and an earlier version can be restored.' and 'Detect modification of data, and bind a change to the party that made it so that it cannot be disowned.'
Why: compliance tooling that fingerprints or diffs common-control text sees every record as changed.

Cause 3 of 9 — ListCommonControls, data-handling common control (controlcatalog-catalog-list-common-controls, task#44).
AWS: common-control/k4b8tmnadiv915jzngfb56ck Name 'Data handling procedures', Description 'Develop procedures for handling data securely throughout its lifecycle, ensuring adherence to security policies based on classification and acceptable usage. Include data management procedures for segregation, protection, storage, transmission, availability, confidentiality, and integrity.'
Emulator: Name 'Secure data handling procedures' and Description 'Handle data by the procedures the classification it carries calls for, wherever it is stored, transmitted or shared.'
Why: the record cannot be matched to the published catalog by name.

Cause 4 of 9 — ListCommonControls, retention/disposal common controls (controlcatalog-catalog-list-common-controls, task#47).
AWS: common-control/cka0tukunopu3vqts04wqfq2z Description 'Define, document, and implement retention and records management policies for different types of data based on classification to meet legal, regulatory, and business requirements. This outlines the data retention period, how and where data should be stored and archived, and requirements for secure deletion and disposal.'; common-control/2x8lnap9dmj8q5mw1d7eig0d1 Description 'Define, document, and implement procedures for secure deletion of data from media, printed and digitally stored. This involves rendering the data unreadable via wiping, clearing, degaussing, shredding, etc. Ensure data disposal aligns with asset management and disposal procedures.'
Emulator: 'Define the period each class of data and record is retained for, and retain it for no longer.' and 'Dispose of data so that it cannot be reconstructed from the media that held it.'
Why: the published obligations (archival location, media types, alignment with asset disposal) are dropped from the text a client renders.

Cause 5 of 9 — ListControls, API Gateway SSL-certificate control (controlcatalog-catalog-list-controls-aws-config-configrule, task#37).
AWS: control/elhhqhejew66ubuqpf8ankj1n Name 'Checks if a REST API stage uses an SSL certificate' and Description 'Checks if a REST API stage uses an SSL certificate. The rule is NON_COMPLIANT if the REST API stage does not have an associated SSL certificate.'
Emulator: expands the abbreviation — Name 'Checks if a REST API stage uses a Secure Sockets Layer (SSL) certificate' and the matching Description.
Why: name-keyed lookups and text comparisons against the published catalog fail.

Cause 6 of 9 — ListControls, CloudFront logging control (controlcatalog-catalog-list-controls-aws-config-configrule, task#129).
AWS: control/e7iqv7b0qx6hcpw912qqrmadf Description ends '... The rule is NON_COMPLIANT if a CloudFront distribution does not have legacy logging configured.'
Emulator: ends '... does not have logging configured.' — the word 'legacy', which is what distinguishes standard (legacy) logging from the current logging path, is dropped.
Why: the stated non-compliance condition is broader than the control actually evaluates, so an operator misreads what the control covers.

Cause 7 of 9 — ListControls, CloudWatch log-group retention control (controlcatalog-catalog-list-controls-aws-config-configrule, task#192).
AWS: control/br8f3rbgtez3tn85jjem3nom Description ends 'The rule is NON_COMPLIANT if the retention period is less than MinRetentionTime, if specified, or else 365 days.'
Emulator: ends 'The rule is NON_COMPLIANT if the retention period of the log group is less than the value specified by the parameter.' — the parameter name MinRetentionTime and the 365-day default both disappear.
Why: a client cannot learn the parameter name or its default from the record, which is the only place the catalog states them.

Cause 8 of 9 — ListControls, SSM-managed-instance control (controlcatalog-catalog-list-controls-aws-config-configrule, task#248).
AWS: control/4umpryrg5l61yhv1ixcdou0ma Name 'Checks if your Amazon EC2 instances are managed by AWS Systems Manager (SSM Agent)' and Description 'Checks if your Amazon EC2 instances are managed by AWS Systems Manager (SSM Agent). The rule is NON_COMPLIANT if the EC2 instance previously associated with an SSM Agent instance inventory becomes unreachable or is not managed by SSM Agent.'
Emulator: Name 'Checks whether the Amazon EC2 instances in your account are managed by AWS Systems Manager' and Description '... The rule is NON_COMPLIANT if the EC2 instance that is running is not managed by AWS Systems Manager.' — an older wording whose non-compliance condition omits the unreachable-inventory case.
Why: both the key the client matches on and the evaluated condition differ from the published control.

Cause 9 of 9 — ListControls, unattached Elastic IP control (controlcatalog-catalog-list-controls-aws-config-configrule, task#320).
AWS: control/91sn66egshnk7jeyn0k6p5z8q Description ends "The rule is NON_COMPLIANT if the 'AssociationId' is null for the Elastic IP address." — AssociationId quoted, definite article.
Emulator: ends 'The rule is NON_COMPLIANT if the AssociationId is null for an Elastic IP address.'
Why: byte-exact comparison against the published catalog text fails, so the record reads as a different revision than it is.

Related open issues that do NOT cover these clusters (the replay reported them unowned): 20261205T174032Z-controlcatalog-listcommoncontrols-rewrites-published-common-control-name-and.md, 20261203T230854Z-controlcatalog-listcontrols-returns-stale-control-text-under-generated.md and 20261206T032641Z-controlcatalog-listcontrols-serves-wrong-createtime-and-reworded-description-for.md each own a different cluster of rewritten records; the nine causes above are additional records with the same root cause and are not reachable from those issues' replay keys.

## Evidence
All nine causes are status-200 responses whose Name/Description members diverge (verdict: mismatch, expected_status 200, actual_status 200).

Cause 1 — controlcatalog-catalog-get-control#task#4, GetControl:
  $.Name expected 'Require that any Amazon EC2 security group rule does not use the source IP range 0.0.0.0/0 or ::/0 for specific high-risk ports', got 'Require an Amazon EC2 security group to restrict remote server administration ports at creation'
  $.Description expected "This control checks whether an Amazon EC2 security group rule that contains the strings '0.0.0.0/0' or '::/0' as a source IP range does not allow incoming TCP, UDP, ICMP, ICMPv6 traffic to the following ports: '3389', '20', '23', '110', '143', '3306', '8080', '1433', '9200', '9300', '25', '445', '135', '21', '1434', '4333', '5432', '5500', '5601', '22', '3000', '5000', '8088', '8888'.", got 'Rejects a CloudFormation deployment that would create an Amazon EC2 security group allowing ingress from 0.0.0.0/0 or ::/0 to the remote server administration ports 22 and 3389.'

Cause 2 — controlcatalog-catalog-list-common-controls#task#39, ListCommonControls:
  $.CommonControls[Arn=".../common-control/5yzdn1jhn60588yu7iqnu8x1r"].Description expected 'Maintain different versions of data to enable recovery and comparison of previous state in case of data corruption or loss.', got 'Keep the versions of data, so that a change to it is identifiable and an earlier version can be restored.'
  $.CommonControls[Arn=".../common-control/dvee4q3r972gq3dj8tt4r4c42"].Description expected 'Generate unique identifiers for data to enable change and corruption detection and provide authentication, non-repudiation, and integrity to data. ...', got 'Detect modification of data, and bind a change to the party that made it so that it cannot be disowned.'

Cause 3 — controlcatalog-catalog-list-common-controls#task#44, ListCommonControls:
  $.CommonControls[Arn=".../common-control/k4b8tmnadiv915jzngfb56ck"].Name expected 'Data handling procedures', got 'Secure data handling procedures'
  same record .Description expected 'Develop procedures for handling data securely throughout its lifecycle, ensuring adherence to security policies based on classification and acceptable usage. ...', got 'Handle data by the procedures the classification it carries calls for, wherever it is stored, transmitted or shared.'

Cause 4 — controlcatalog-catalog-list-common-controls#task#47, ListCommonControls:
  $.CommonControls[Arn=".../common-control/cka0tukunopu3vqts04wqfq2z"].Description expected 'Define, document, and implement retention and records management policies for different types of data based on classification ...', got 'Define the period each class of data and record is retained for, and retain it for no longer.'
  $.CommonControls[Arn=".../common-control/2x8lnap9dmj8q5mw1d7eig0d1"].Description expected 'Define, document, and implement procedures for secure deletion of data from media, printed and digitally stored. ...', got 'Dispose of data so that it cannot be reconstructed from the media that held it.'

Cause 5 — controlcatalog-catalog-list-controls-aws-config-configrule#task#37, ListControls:
  $.Controls[Arn=".../control/elhhqhejew66ubuqpf8ankj1n"].Name expected 'Checks if a REST API stage uses an SSL certificate', got 'Checks if a REST API stage uses a Secure Sockets Layer (SSL) certificate' (.Description diverges the same way)

Cause 6 — controlcatalog-catalog-list-controls-aws-config-configrule#task#129, ListControls:
  $.Controls[Arn=".../control/e7iqv7b0qx6hcpw912qqrmadf"].Description expected '... if a CloudFront distribution does not have legacy logging configured.', got '... does not have logging configured.'

Cause 7 — controlcatalog-catalog-list-controls-aws-config-configrule#task#192, ListControls:
  $.Controls[Arn=".../control/br8f3rbgtez3tn85jjem3nom"].Description expected '... NON_COMPLIANT if the retention period is less than MinRetentionTime, if specified, or else 365 days.', got '... NON_COMPLIANT if the retention period of the log group is less than the value specified by the parameter.'

Cause 8 — controlcatalog-catalog-list-controls-aws-config-configrule#task#248, ListControls:
  $.Controls[Arn=".../control/4umpryrg5l61yhv1ixcdou0ma"].Name expected 'Checks if your Amazon EC2 instances are managed by AWS Systems Manager (SSM Agent)', got 'Checks whether the Amazon EC2 instances in your account are managed by AWS Systems Manager'; .Description expected '... NON_COMPLIANT if the EC2 instance previously associated with an SSM Agent instance inventory becomes unreachable or is not managed by SSM Agent.', got '... NON_COMPLIANT if the EC2 instance that is running is not managed by AWS Systems Manager.'

Cause 9 — controlcatalog-catalog-list-controls-aws-config-configrule#task#320, ListControls:
  $.Controls[Arn=".../control/91sn66egshnk7jeyn0k6p5z8q"].Description expected "... NON_COMPLIANT if the 'AssociationId' is null for the Elastic IP address.", got '... NON_COMPLIANT if the AssociationId is null for an Elastic IP address.'

In every cause the fixed text of the published record is the requirement; no per-run value (request id, timestamp, host) is involved.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture controlcatalog-catalog-get-control step task#4 — POST /get-control with the EC2 security-group control ARN and compare $.Name / $.Description with the recorded response.
3. Causes 2-4: replay controlcatalog-catalog-list-common-controls steps task#39, task#44, task#47 — POST /common-controls and compare each returned CommonControls[].Name / .Description, keyed by Arn, with the recorded page.
4. Causes 5-9: replay controlcatalog-catalog-list-controls-aws-config-configrule steps task#37, task#129, task#192, task#248, task#320 — POST /list-controls and compare each returned Controls[].Name / .Description, keyed by Arn, with the recorded page.
5. Each step returns 200 with the right ARNs but re-authored Name/Description text.
