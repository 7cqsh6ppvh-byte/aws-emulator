Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected
Issue-Shape-Id: com.amazonaws.quicksight#QuickSight_20180401
Issue-Key: quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected|run#8|AssertionError|assert not_spice == (
Issue-Commit: 58cf0cc4cad9d138c511fec9e124838a549eef8e

# QuickSight CreateIngestion on a non-SPICE data set returns a non-AWS refusal message

> _Note: this issue was identified against the code base at commit `58cf0cc4cad9d138c511fec9e124838a549eef8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateIngestion

## Description
THIS BUNDLE CONTAINS 1 CAUSE.

Cause 1 of 1: CreateIngestion against a data set whose ImportMode is not SPICE is refused with the right status and error code but with message text the service never emits.

AWS: Smithy (services/service-com-amazonaws-quicksight-quicksight-20180401/smithy-model/com-amazonaws-quicksight-quicksight-20180401.json): CreateIngestion is PUT /accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}; its modeled client error for a bad parameter value is InvalidParameterValueException (httpError 400, body members Message + RequestId). An ingestion is a SPICE refresh, so a data set that is not held in SPICE (ImportMode DIRECT_QUERY) has nothing to ingest. Recorded behavior: AWS answers HTTP 400, code InvalidParameterValueException, with the message "DataSet is not accelerated. Will not refresh. datasetId: <dataSetArn>". Fixed text: "DataSet is not accelerated. Will not refresh. datasetId: "; the single variable part is the data set's ARN, derived from the request's region/account/DataSetId (arn:aws:quicksight:<region>:<account>:dataset/<dataSetId>) — the ARN value in the replay output is just that run's generated id filling the template.

Emulator: answers the correct HTTP 400 and the correct code InvalidParameterValueException, but renders its own sentence instead — "DataSet <dataSetArn> is in import mode <IMPORT_MODE>" (replay saw "DataSet arn:aws:quicksight:us-west-2:000000000000:dataset/sim2real-qsing-ds-... is in import mode DIRECT_QUERY"). It names the import mode, omits AWS's "is not accelerated. Will not refresh." wording, and puts the ARN before the colon-less prefix rather than after "datasetId: ".

Why: the error message is part of the error contract. A client or test that matches on the documented sentence (or that scrapes the "datasetId: <arn>" suffix to learn which data set was refused) sees text AWS never returns, so correct AWS-side error handling, log matching and user-facing surfacing all break against the emulator. Because the status and code are right, the failure is silent until the message is inspected.

Fix: the non-SPICE guard in CreateIngestion's handler and the shared message builder it calls — services/service-com-amazonaws-quicksight-quicksight-20180401/src/ops/create_ingestion.rs lines 234-249 construct InvalidParameterValueException from crate::state::data_set_import_mode_message(...); that template (in src/state.rs) must render AWS's not-accelerated sentence with the data set ARN as its only interpolated value. Any other caller of the same helper needs the same wording.

Note: the open issue 20261128T130459Z-quicksight-input-validation-rejections-render-non-aws-message.md also concerns QuickSight 400 message text, but its causes are the generic constraint-violation formatter (pattern anchors, list value rendering, range value echo) and CancelIngestion's IngestionId length validation. It does not cover CreateIngestion or this import-mode refusal template, so this cause is net-new.

Traces: behavioral check quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected (the check's first assertion, on the CreateIngestion refusal).

## Evidence
Behavioral suite simparity-behavioral-aws-v1, 20/27 passed. Failing check quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected, verdict mismatch:

  AssertionError: starting an ingestion of a direct-query data set answered (400, 'InvalidParameterValueException', 'DataSet arn:aws:quicksight:us-west-2:000000000000:dataset/sim2real-qsing-ds-d289c611053b is in import mode DIRECT_QUERY')

The check asserts the (status, code, message) triple of the refusal:
  expected: (400, 'InvalidParameterValueException', "DataSet is not accelerated. Will not refresh. datasetId: <dataSet Arn as returned by DescribeDataSet>")
  actual:   (400, 'InvalidParameterValueException', "DataSet <arn> is in import mode DIRECT_QUERY")

Status (400) and error code (InvalidParameterValueException) match; only the message diverges. Fixed text AWS emits: "DataSet is not accelerated. Will not refresh. datasetId: ". Variable part: the data set ARN taken from the request (region, account, DataSetId). The emulator's text contains neither the fixed sentence nor the "datasetId: " label, and additionally leaks the internal ImportMode token.

Emulator source: services/service-com-amazonaws-quicksight-quicksight-20180401/src/ops/create_ingestion.rs:234-249 (`if import_mode != crate::state::IMPORT_MODE_SPICE` -> `crate::state::data_set_import_mode_message(...)`).

The check's later assertions (CancelIngestion / DescribeIngestion "No record with datasetId ... and ingestionId ...", and the 404 "PreparedDataSource <id> is not found.") were never reached because this assertion aborts the check first; they may or may not diverge.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Create a QuickSight data set whose ImportMode is DIRECT_QUERY (e.g. an Athena/S3-backed custom-SQL data set) and confirm with DescribeDataSet that DataSet.ImportMode == "DIRECT_QUERY"; note DataSet.Arn.
3. Call CreateIngestion (PUT /accounts/<12-digit account>/data-sets/<dataSetId>/ingestions/<ingestionId>) for that data set with any fresh IngestionId.
4. Observe HTTP 400 with code InvalidParameterValueException and read the body's "Message": the emulator returns "DataSet <arn> is in import mode DIRECT_QUERY" where AWS returns "DataSet is not accelerated. Will not refresh. datasetId: <arn>".
5. Re-replay behavioral check quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected to confirm the fix (note it then proceeds to assert the CancelIngestion/DescribeIngestion no-record messages and the unknown-data-set 404, which this check had not yet exercised).
