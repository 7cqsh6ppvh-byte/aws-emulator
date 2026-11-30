Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__s3tables.cfn-s3tables-table-compaction-target-file-size-below-minimum-rejected cloudformation__s3tables.deploy-s3tables-resource-types-read-back-and-removed
Issue-Key: cloudformation__s3tables.cfn-s3tables-table-compaction-target-file-size-below-minimum-rejected|run#22|AssertionError|assert rows == want, f"validation rows {rows!r}, expected {want!r}"
Issue-Key: cloudformation__s3tables.deploy-s3tables-resource-types-read-back-and-removed|run#34|AssertionError|assert table_tags == {"sim2real": stack}, f"table tags {table_tags!r}"
Issue-Commit: 73fec43205ecca21b147bb0ebb2509d3b4f4091d

# cloudformation__s3tables: 2 net-new causes — DescribeEvents emits no VALIDATION_ERROR OperationEvent for a property-schema rejection, and stack tags are not propagated to the AWS::S3Tables::Table resource

> _Note: this issue was identified against the code base at commit `73fec43205ecca21b147bb0ebb2509d3b4f4091d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEvents

## Description
Two independent root causes in the CloudFormation provisioning/reporting path for AWS::S3Tables resources. Both were reached with the emulator serving (cloudformation and s3tables are both bootstrapped); neither is marked ALREADY FILED or OWNED in the replay report, and no open issue covers either (the nearest neighbours — 20261111T111216Z-cloudformation-s3tables-aws-s3tables-tablebucket-physical-resource-id-is-not.md, 20261113T113458Z-cloudformation-s3-s3tables-s3vectors-liststackresources-reports-a-physicalresourceid-for-a-resource-whose.md and 20261115T014715Z-cloudformation-s3tables-an-aws-s3tables-table-in-a.md — are about physical resource ids and a missing table, not about operation events or tag propagation).

Cause 1 of 2: a property-schema validation failure rolls the stack back but produces NO VALIDATION_ERROR operation event, so DescribeEvents reports nothing about why.
AWS: DescribeEvents returns OperationEvents (Smithy: cloudformation#DescribeEvents, output member OperationEvents : list of OperationEvent, paginated by NextToken). OperationEvent models exactly the members this class of failure populates: EventType (Smithy enum EventType = STACK_EVENT | PROGRESS_EVENT | VALIDATION_ERROR | PROVISIONING_ERROR | HOOK_INVOCATION_ERROR), LogicalResourceId, ValidationName, ValidationStatus (Smithy enum ValidationStatus = FAILED | SKIPPED), ValidationFailureMode (targets HookFailureMode, i.e. FAIL | WARN), ValidationStatusReason and ValidationPath. For a template resource whose property violates the resource type's schema, AWS records one event with EventType=VALIDATION_ERROR naming the offending resource and property: ValidationName=PROPERTY_VALIDATION, ValidationStatus=FAILED, ValidationFailureMode=FAIL, ValidationPath=the template pointer to the offending property (fixed structure '/Resources/<LogicalId>/Properties/<property path>'; here '/Resources/Table/Properties/Compaction/TargetFileSizeMB'), and ValidationStatusReason worded as the schema violation '#/<property path>: <value> is not greater or equal to <minimum>' — the fixed text is '#/', ': ', ' is not greater or equal to ', with the property path, the submitted value and the schema minimum taken from the request and the resource schema (here '#/Compaction/TargetFileSizeMB: 32 is not greater or equal to 64'; the 32 and the 64 are the request value and the schema minimum, not literals of this recording). Recorded behavior confirms the same template at the schema minimum deploys and the sub-minimum one rolls back.
Emulator: the stack does reach ROLLBACK_COMPLETE and the table bucket is correctly absent, but DescribeEvents(StackName=<rolled-back stack>) yields no event with EventType=VALIDATION_ERROR at all — the filtered row list is empty ([] instead of the single PROPERTY_VALIDATION/FAILED/FAIL row above).
Why: a client that rolls a stack back cannot discover WHICH property was refused or why. The rollback status alone is not actionable: CDK/CLI diagnostics, CI gates and operators read the VALIDATION_ERROR operation events to report the offending template path and reason, and here they report nothing, making a schema rejection indistinguishable from an unexplained failure.
Fix: the CloudFormation DescribeEvents handler and the operation-event recording in the stack-operation state — resource property-schema validation must append an OperationEvent of EventType=VALIDATION_ERROR (with the Validation* members populated) for each refused property, and DescribeEvents must serialize those rows.
Traces: check cloudformation__s3tables.cfn-s3tables-table-compaction-target-file-size-below-minimum-rejected (assert at line 201: "validation rows [], expected [('Table', 'PROPERTY_VALIDATION', 'FAILED', 'FAIL', '#/Compaction/TargetFileSizeMB: 32 is not greater or equal to 64', '/Resources/Table/Properties/Compaction/TargetFileSizeMB')]").

Cause 2 of 2: stack-level Tags are not propagated to the provisioned AWS::S3Tables::Table, only to the table bucket.
AWS: recorded behavior only for the propagation rule — CloudFormation applies a stack's Tags to every taggable resource it provisions, and the recording shows the stack tag present on both the table bucket and the table created by the same stack. S3 Tables models the read used to observe it (s3tables#ListTagsForResource, output member tags : map), and the table ARN is a taggable S3 Tables resource.
Emulator: after the stack reaches CREATE_COMPLETE, ListTagsForResource(resourceArn=<table ARN>) returns an empty tags map ({} after dropping aws: system keys) while ListTagsForResource on the TABLE BUCKET ARN of the same stack correctly returns the stack tag. So the propagation is implemented for AWS::S3Tables::TableBucket and missing for AWS::S3Tables::Table.
Why: tag-based governance breaks selectively. Cost allocation, tag-condition IAM policies (aws:ResourceTag), Resource Groups / Tagging-API discovery and cleanup-by-tag all find the bucket but not the table, so tables deployed by a tagged stack are invisible to every tag-driven control and can be left behind or escape policy.
Fix: the CloudFormation resource provisioning for AWS::S3Tables::Table (its create handler) must pass the stack's merged tag set to the S3 Tables table create/tag path, the same way the TableBucket resource already does; the tags must then be readable via s3tables ListTagsForResource on the table ARN.
Traces: check cloudformation__s3tables.deploy-s3tables-resource-types-read-back-and-removed (assert at line 282: "table tags {}", expected {"sim2real": <stack name>}).

## Evidence
Replay report, service heading '### cloudformation__s3tables' (2 failed of 3):

[mismatch] cloudformation__s3tables.cfn-s3tables-table-compaction-target-file-size-below-minimum-rejected
  File "check_cloudformation__s3tables_cfn_s3tables_table_compaction_target_file_size_below_minimum_rejected.py", line 201, in run
    assert rows == want, f"validation rows {rows!r}, expected {want!r}"
  AssertionError: validation rows [], expected [('Table', 'PROPERTY_VALIDATION', 'FAILED', 'FAIL', '#/Compaction/TargetFileSizeMB: 32 is not greater or equal to 64', '/Resources/Table/Properties/Compaction/TargetFileSizeMB')]
  Expected: DescribeEvents(StackName=<rolled-back stack id>) yields one OperationEvent with EventType=VALIDATION_ERROR, (LogicalResourceId, ValidationName, ValidationStatus, ValidationFailureMode, ValidationStatusReason, ValidationPath) = ('Table', 'PROPERTY_VALIDATION', 'FAILED', 'FAIL', '#/<property path>: <value> is not greater or equal to <minimum>', '/Resources/<LogicalId>/Properties/<property path>').
  Actual: zero VALIDATION_ERROR events; the stack status ROLLBACK_COMPLETE and the absence of the table bucket were correct, only the explanation is missing.

[mismatch] cloudformation__s3tables.deploy-s3tables-resource-types-read-back-and-removed
  File "check_cloudformation__s3tables_deploy_s3tables_resource_types_read_back_and_removed.py", line 282, in run
    assert table_tags == {"sim2real": stack}, f"table tags {table_tags!r}"
  AssertionError: table tags {}
  Expected: s3tables ListTagsForResource(resourceArn=<table ARN>) -> tags containing the stack's Tags entry (key 'sim2real', value = the stack name the run generated).
  Actual: tags map empty. The immediately preceding assertion on the TABLE BUCKET ARN (line 271, same stack, same tag) passed, so the stack tag exists and is propagated to the bucket but not to the table.

Smithy (cloudformation): DescribeEvents output OperationEvents:list<OperationEvent>; OperationEvent members EventType, LogicalResourceId, ValidationName, ValidationStatus, ValidationFailureMode, ValidationStatusReason, ValidationPath; enum EventType = STACK_EVENT|PROGRESS_EVENT|VALIDATION_ERROR|PROVISIONING_ERROR|HOOK_INVOCATION_ERROR; enum ValidationStatus = FAILED|SKIPPED; ValidationFailureMode targets HookFailureMode.
Smithy (s3tables): ListTagsForResource output member tags:map.

## Steps to Reproduce
Cause 1:
1. CreateStack with a template declaring AWS::S3Tables::TableBucket, AWS::S3Tables::Namespace and AWS::S3Tables::Table where Table.Properties.Compaction = {"Status": "enabled", "TargetFileSizeMB": 32} (below the schema minimum of 64).
2. Poll DescribeStacks until terminal — the stack reaches ROLLBACK_COMPLETE (correct).
3. Paginate DescribeEvents(StackName=<stack id>) and keep the OperationEvents rows whose EventType == "VALIDATION_ERROR".
4. Observe zero rows. AWS returns one row: ('Table', 'PROPERTY_VALIDATION', 'FAILED', 'FAIL', '#/Compaction/TargetFileSizeMB: 32 is not greater or equal to 64', '/Resources/Table/Properties/Compaction/TargetFileSizeMB').
   Control: the same template with TargetFileSizeMB = 64 reaches CREATE_COMPLETE and GetTableMaintenanceConfiguration reads ('enabled', 64).

Cause 2:
1. CreateStack with Tags=[{Key: 'sim2real', Value: <stack name>}] and a template declaring AWS::S3Tables::TableBucket, ::TableBucketPolicy, ::Namespace, ::Table and ::TablePolicy.
2. Wait for CREATE_COMPLETE.
3. s3tables ListTagsForResource(resourceArn=<table bucket ARN>) -> {'sim2real': <stack name>} (correct).
4. s3tables ListTagsForResource(resourceArn=<table ARN from ListTables>) -> {} ; AWS returns {'sim2real': <stack name>}.
