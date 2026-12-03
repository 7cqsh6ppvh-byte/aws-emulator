Issue-Source: trace-sweep-divergence
Issue-Trace: quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected
Issue-Shape-Id: com.amazonaws.quicksight#QuickSight_20180401
Issue-Key: quicksight|CancelIngestion|4xx->4xx|$.ResourceType
Issue-Key: quicksight|DescribeIngestion|4xx->4xx|$.Message
Issue-Key: quicksight|DescribeIngestion|4xx->4xx|$.ResourceType
Issue-Related: 20261128T130459Z-quicksight-input-validation-rejections-render-non-aws-message.md
Issue-Commit: a258c8a07b820c5fe33b23fe1f39aafdc538887e

# QuickSight ingestion 404 bodies name the data set instead of PreparedDataSource and add an unrequested ResourceType

> _Note: this issue was identified against the code base at commit `a258c8a07b820c5fe33b23fe1f39aafdc538887e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelIngestion

## Description
When an ingestion operation is addressed at a data set that does not exist, the quicksight emulator answers with the right HTTP status (404) and the right error shape (ResourceNotFoundException), but renders the body differently from AWS in two places: the Message text identifies the missing resource with a different noun and a full ARN instead of the id supplied in the request, and the body carries a ResourceType member AWS omits for this rejection. The same wrong renderer answers both ingestion read/cancel paths, so each operation is its own cause and each must be fixed and re-replayed independently. THIS BUNDLE CONTAINS 2 CAUSES.

Cause 1 of 2: CancelIngestion - the 404 Message must read "PreparedDataSource <dataSetId> is not found." and the body must omit ResourceType.
AWS: Smithy: CancelIngestion is DELETE /accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}; DataSetId is an @httpLabel @required String; the operation's modeled 404 is ResourceNotFoundException (httpError 404) whose members are Message, ResourceType (enum ExceptionResourceType) and RequestId - all three optional. The model does not state the message template, so: recorded behavior only - AWS answers 404 with a body whose only asserted member is Message, reading "PreparedDataSource <dataSetId> is not found.". Fixed text: "PreparedDataSource " and " is not found." (including the terminating period). Variable part: the data set identifier exactly as it was supplied in the request URI's {DataSetId} label - the bare id, not an ARN built from it. The recording asserts ResourceType is absent (expected None), so AWS does not classify this particular miss with a resource type.
Emulator: answers 404 with Message "DataSet arn:aws:quicksight:<region>:<account>:dataset/<dataSetId> is not found" - a different leading noun ("DataSet" rather than "PreparedDataSource"), the fully-qualified dataset ARN rather than the request's id, and no terminating period - and additionally populates ResourceType with "DATA_SET".
Why: the error message is part of the error contract. A client that matches on the documented wording, surfaces it to a user, or asserts on it in a test sees a sentence AWS never emits; one that reads e.ResourceType sees a value populated where AWS leaves the member unset, so code that branches on "did the service classify the resource type?" takes the wrong branch against the emulator. The ARN interpolation also leaks the emulator's own region/account rendering into a field that should echo the caller's input.
Fix: CancelIngestion's not-found path in the quicksight operation handler, together with the construction of ResourceNotFoundException it hands to the serializer - format the message from the request's DataSetId label with QuickSight's "PreparedDataSource ... is not found." wording and leave ResourceType unset for this rejection.
Traces: quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected#task#1.

Cause 2 of 2: DescribeIngestion - the same 404 body, rendered by the same defect on the read path.
AWS: Smithy: DescribeIngestion is GET /accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId} with the identical @httpLabel inputs and the identical modeled error set including ResourceNotFoundException (httpError 404; Message/ResourceType/RequestId all optional). Recorded behavior only: AWS answers 404 with Message "PreparedDataSource <dataSetId> is not found." - same fixed text "PreparedDataSource " / " is not found.", same single variable part (the {DataSetId} label from the request URI) - and with ResourceType absent.
Emulator: answers 404 with Message "DataSet arn:aws:quicksight:<region>:<account>:dataset/<dataSetId> is not found" and a ResourceType of "DATA_SET", exactly as on the cancel path.
Why: same client impact as cause 1, on the operation callers poll to track an ingestion: a describe against a data set that was deleted (or never existed) reports a message AWS never returns and a resource-type classification AWS never sets, so polling/retry logic that keys off the error body misreads the failure.
Fix: DescribeIngestion's not-found path in the quicksight operation handler (and the shared ResourceNotFoundException construction it uses) - same correction as cause 1; fixing one handler does not fix the other unless the formatter is shared, which is why this cause has its own replay binding.
Traces: quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected#task#2.

Not covered elsewhere: the open issue "QuickSight input-validation rejections render non-AWS message text and a non-modeled error type" (20261128T130459Z-...) owns the 400 validation-message causes of this same fixture (including its task#3), not these 404 bodies; the open issue "QuickSight CreateIngestion on a non-SPICE data set returns a non-AWS refusal message" (20261202T091211Z-...) concerns CreateIngestion's refusal on a non-SPICE data set, a different operation and a different error class. Neither covers the ResourceNotFoundException rendering reported here.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator booted from this checkout (emulator_up true, /__admin/health 200, data listener :44197; 65 steps total, 45 passed, 20 mismatched, score 69.2%). Both clusters agree on HTTP status 404 -> 404 and diverge on the body:

Cause 1 - fixture quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected step task#1, operation CancelIngestion, verdict mismatch, expected_status 404, actual_status 404, divergence_key service=quicksight|CancelIngestion|status=404->404|keys=$.Message,$.ResourceType:
  $.Message expected: 'PreparedDataSource <dataSetId> is not found.'
  $.Message actual:   'DataSet arn:aws:quicksight:<region>:<account>:dataset/<dataSetId> is not found'
  $.ResourceType expected: None (member absent); actual: 'DATA_SET' (type_mismatch)
  affected_count 1.

Cause 2 - fixture quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected step task#2, operation DescribeIngestion, verdict mismatch, expected_status 404, actual_status 404, divergence_key service=quicksight|DescribeIngestion|status=404->404|keys=$.Message,$.ResourceType:
  $.Message expected: 'PreparedDataSource <dataSetId> is not found.'
  $.Message actual:   'DataSet arn:aws:quicksight:<region>:<account>:dataset/<dataSetId> is not found'
  $.ResourceType expected: None (member absent); actual: 'DATA_SET' (type_mismatch)
  affected_count 1.

(The concrete data set id, region and account in the recorded strings are that run's values and are not part of the requirement; the requirement is that the message interpolates the request's own {DataSetId} label into the "PreparedDataSource ... is not found." template and that ResourceType is not emitted.)

Model evidence (services/service-com-amazonaws-quicksight-quicksight-20180401/smithy-model/com-amazonaws-quicksight-quicksight-20180401.json): CancelIngestion DELETE /accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}; DescribeIngestion GET on the same URI; both list ResourceNotFoundException with httpError 404; com.amazonaws.quicksight#ResourceNotFoundException = structure {Message: String, ResourceType: ExceptionResourceType, RequestId: String} with no member @required, so ResourceType is emitted only when the service chooses to classify the miss.

## Steps to Reproduce
Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1, or drive the two steps directly against the quicksight endpoint:

1. Cause 1 - DELETE /accounts/<12-digit account>/data-sets/<a dataSetId that does not exist>/ingestions/<a valid ingestionId matching ^[a-zA-Z0-9-_]+$ of length <=128>. Observe 404 and read the body: $.Message is 'DataSet arn:aws:quicksight:...:dataset/<dataSetId> is not found' and $.ResourceType is 'DATA_SET', where AWS returns $.Message 'PreparedDataSource <dataSetId> is not found.' with no ResourceType member. Fixture quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected step task#1.
2. Cause 2 - GET /accounts/<12-digit account>/data-sets/<the same non-existent dataSetId>/ingestions/<the same ingestionId>. Observe the same 404 body divergence on $.Message and $.ResourceType. Fixture quicksight-cancel-ingestion-unknown-dataset-and-invalid-id-rejected step task#2.

After fixing, re-replay BOTH bindings - issue_trace/issue_step (task#1) and the one in trace_ids (task#2): each is its own cluster and passing one does not clear the other.
