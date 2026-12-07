Issue-Source: trace-sweep-divergence
Issue-Trace: quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected
Issue-Shape-Id: com.amazonaws.quicksight#QuickSight_20180401
Issue-Key: quicksight|CancelIngestion|4xx->4xx|$.Message
Issue-Related: 20261203T153102Z-quicksight-ingestion-404-bodies-name-the-data-set.md
Issue-Commit: a2749f753cfda81e3dad36c06b572a5d6eb310ca

# CancelIngestion 404 ResourceNotFoundException renders wrong Message text and emits ResourceType

> _Note: this issue was identified against the code base at commit `a2749f753cfda81e3dad36c06b572a5d6eb310ca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelIngestion

## Description
When CancelIngestion is addressed at a data set that does not exist, the quicksight emulator picks the right HTTP status (404) and the right error shape (ResourceNotFoundException) but renders the body differently from AWS in two places: the Message identifies the missing resource with a different noun and with a fully-qualified ARN it builds itself instead of the identifier the caller supplied, and the body carries a ResourceType member AWS leaves unset for this rejection. THIS BUNDLE CONTAINS 1 CAUSE.

Cause 1 of 1: CancelIngestion's 404 body - Message must use QuickSight's "PreparedDataSource <dataSetId> is not found." template and ResourceType must be omitted.
AWS: Smithy: CancelIngestion is DELETE /accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}; DataSetId is an @httpLabel @required String (AwsAccountId @length 12/12 @pattern ^[0-9]{12}$, IngestionId @length 1..128 @pattern ^[a-zA-Z0-9-_]+$); the modeled not-found error is ResourceNotFoundException (errorKind client, httpError 404) whose members are Message (String), ResourceType (enum ExceptionResourceType: USER, GROUP, NAMESPACE, ACCOUNT_SETTINGS, IAMPOLICY_ASSIGNMENT, DATA_SOURCE, DATA_SET, VPC_CONNECTION, INGESTION) and RequestId - none @required, so ResourceType is emitted only when the service chooses to classify the miss. The model does not state the message template, so: recorded behavior only - AWS answers 404 with Message "PreparedDataSource <dataSetId> is not found." and with ResourceType absent. Fixed text of that message: "PreparedDataSource " and " is not found." including the terminating period. Variable part: the data set identifier exactly as supplied in the request URI's {DataSetId} label - the bare id, never an ARN synthesized from it.
Emulator: answers 404 with Message "DataSet arn:aws:quicksight:<region>:<account>:dataset/<dataSetId> is not found" - a different leading noun ("DataSet" rather than "PreparedDataSource"), the emulator's own fully-qualified dataset ARN rather than the request's id, and no terminating period - and additionally populates ResourceType with "DATA_SET" where the recording asserts the member is absent.
Why: the status, error code and error message are part of the error contract. A client that matches on the documented wording, surfaces it to a user, or asserts on it in a test sees a sentence AWS never emits; a client that reads e.ResourceType sees a classification populated where AWS leaves it unset, so code branching on "did the service classify the resource type?" takes the wrong branch. The ARN interpolation additionally leaks the emulator's region/account rendering into text that should echo only the caller's own input.
Fix: CancelIngestion's not-found path in the quicksight operation handler, together with the ResourceNotFoundException value it hands to the serializer - format the message from the request's {DataSetId} label using the "PreparedDataSource ... is not found." wording and leave ResourceType unset for this rejection.
Traces: quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected#task#1.

Not covered elsewhere: the open issue "QuickSight ingestion 404 bodies name the data set instead of PreparedDataSource and add an unrequested ResourceType" (20261203T153102Z-quicksight-ingestion-404-bodies-name-the-data-set.md) carries a replay key for the DescribeIngestion cluster of this same fixture (task#2) and for the CancelIngestion $.ResourceType key only; the replay reports this CancelIngestion cluster (keys $.Message,$.ResourceType) as unowned, so the Message-wording half of the cancel path is not covered by any open issue and is filed here. The open issue "QuickSight input-validation rejections render non-AWS message text and a non-modeled error type" (20261128T130459Z-...) owns the 400 validation causes of this fixture (task#3), a different error class.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator booted from this checkout (emulator_up true, /__admin/health 200, data listener :41377; 65 steps total, 54 passed, 11 mismatched, 2 divergence clusters, score 83.1%).

Fixture quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected, step task#1, operation CancelIngestion, verdict mismatch, expected_status 404, actual_status 404, divergence_key service=quicksight|CancelIngestion|status=404->404|keys=$.Message,$.ResourceType, affected_count 1, stub_path empty, owned_by empty:
  $.Message value_mismatch - expected 'PreparedDataSource <dataSetId> is not found.'
                             actual   'DataSet arn:aws:quicksight:<region>:<account>:dataset/<dataSetId> is not found'
  $.ResourceType type_mismatch - expected None (member absent), actual 'DATA_SET'

The concrete data set id, region and account in the recorded strings are that run's values and are not part of the requirement: the requirement is that the message interpolates the request's own {DataSetId} label into the fixed "PreparedDataSource " / " is not found." template and that ResourceType is not serialized.

Model evidence (services/service-com-amazonaws-quicksight-quicksight-20180401/smithy-model/com-amazonaws-quicksight-quicksight-20180401.json): CancelIngestion -> DELETE /accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}, errors include ResourceNotFoundException (httpError 404); com.amazonaws.quicksight#ResourceNotFoundException = structure {Message: String, ResourceType: ExceptionResourceType, RequestId: String}, no member @required.

## Steps to Reproduce
Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1, or drive the step directly against the quicksight endpoint:

1. Send DELETE /accounts/<12-digit account id>/data-sets/<a dataSetId that does not exist>/ingestions/<an ingestionId matching ^[a-zA-Z0-9-_]+$, length 1..128>.
2. Observe HTTP 404 with error shape ResourceNotFoundException, then read the body: $.Message is 'DataSet arn:aws:quicksight:<region>:<account>:dataset/<dataSetId> is not found' and $.ResourceType is 'DATA_SET'.
3. AWS returns $.Message 'PreparedDataSource <dataSetId> is not found.' (the request's bare DataSetId, terminating period) and no ResourceType member.

Re-replay fixture quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected step task#1 to confirm the fix.
