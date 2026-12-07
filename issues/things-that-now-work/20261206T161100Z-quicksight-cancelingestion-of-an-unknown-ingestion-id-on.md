Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected
Issue-Shape-Id: com.amazonaws.quicksight#QuickSight_20180401
Issue-Key: quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected|run#11|AssertionError|assert cancelled[:2] == (400, "InvalidParameterValueException") and (
Issue-Commit: 55d8740f9acd891ae7c0466b1ce3506c82bff470

# quicksight: CancelIngestion of an unknown ingestion id on an EXISTING data set is refused 404 ResourceNotFoundException instead of 400 InvalidParameterValueException "No record with datasetId ... and ingestionId ..."

> _Note: this issue was identified against the code base at commit `55d8740f9acd891ae7c0466b1ce3506c82bff470`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelIngestion

## Description
QuickSight distinguishes two misses on the ingestion path: the DATA SET does not exist (404 ResourceNotFoundException) versus the data set exists but has NO INGESTION RECORD for the supplied ingestion id (400 InvalidParameterValueException). The emulator collapses the second case into the first, so a rejection AWS classifies as an invalid-parameter refusal is served as a resource-not-found refusal with a different status, a different error code and a different message. THIS BUNDLE CONTAINS 1 CAUSE.

Cause 1 of 1: CancelIngestion against an existing data set with an ingestion id that has no record must be refused 400 InvalidParameterValueException with the "No record with datasetId <dataSetId> and ingestionId <ingestionId>" message, not 404 ResourceNotFoundException.
AWS: Smithy (services/service-com-amazonaws-quicksight-quicksight-20180401/smithy-model/com-amazonaws-quicksight-quicksight-20180401.json): CancelIngestion is DELETE /accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}; AwsAccountId @httpLabel @required @length 12/12 @pattern ^[0-9]{12}$, DataSetId @httpLabel @required String, IngestionId @httpLabel @required @length 1..128 @pattern ^[a-zA-Z0-9-_]+$. The operation models BOTH InvalidParameterValueException (errorKind client, httpError 400) and ResourceNotFoundException (errorKind client, httpError 404), so the two misses are separately expressible. The model does not state which miss maps to which error, so: recorded behavior only - when the data set EXISTS (here a DIRECT_QUERY data set, for which CreateIngestion is itself refused 400 InvalidParameterValueException "DataSet is not accelerated. Will not refresh. datasetId: <dataSetArn>", so no ingestion record is ever created) and the ingestion id has no record, AWS answers HTTP 400 with code InvalidParameterValueException and a message that begins with the fixed text "No record with datasetId " + the request's bare {DataSetId} label + " and ingestionId " + the request's bare {IngestionId} label, optionally continuing with a request-dependent suffix. Fixed text: "No record with datasetId " and " and ingestionId "; variable parts: the two identifiers taken verbatim from the request URI labels (never ARNs synthesized by the service). The 404 ResourceNotFoundException path is reserved for the data set itself not existing (AWS message there: "PreparedDataSource <dataSetId> is not found.").
Emulator: answers HTTP 404 with code ResourceNotFoundException and message "Ingestion arn:aws:quicksight:<region>:<account>:dataset/<dataSetId>/ingestion/<ingestionId> is not found" - wrong status class (404 for 400), wrong error code (ResourceNotFoundException for InvalidParameterValueException), a different noun ("Ingestion ... is not found" instead of the "No record with datasetId ... and ingestionId ..." template) and an emulator-synthesized fully-qualified ARN in place of the request's two bare identifiers.
Why: an HTTP status and an error code are the error contract clients branch on. A caller that treats ResourceNotFoundException as "the data set is gone" (stop, re-create, or drop the resource from its inventory) and InvalidParameterValueException as "the data set is fine, this ingestion id is simply not one of its runs" (continue, pick another id) takes the wrong branch here; retry/alarm policies keyed on 404 versus 400 likewise misfire, and any client matching or surfacing the documented wording sees a sentence AWS never emits plus the emulator's own region/account rendering leaked into text that should echo only the caller's input.
Fix: the not-found decision in CancelIngestion's handler for the quicksight service (services/service-com-amazonaws-quicksight-quicksight-20180401/src/ops/cancel_ingestion.rs and the ingestion lookup in the service's state): resolve the data set first and only raise 404 ResourceNotFoundException when the DATA SET is absent; when the data set resolves but carries no ingestion record for {IngestionId}, raise InvalidParameterValueException (400) built from the request's bare DataSetId and IngestionId labels using the "No record with datasetId ... and ingestionId ..." template. Hypothesis (not yet exercised by a failing assertion, the check stops at the CancelIngestion assert): DescribeIngestion is GET on the same URI with the same two modeled errors and the same check asserts the identical 400/InvalidParameterValueException/"No record with datasetId ... and ingestionId ..." refusal for it immediately afterwards, so the same lookup-and-classify path there very likely shares this defect and should be fixed with it.
Not covered elsewhere: the open issue 20261204T080038Z-quicksight-cancelingestion-404-resourcenotfoundexception-renders-wrong-message-text-and.md owns only the UNKNOWN-DATA-SET 404 body of CancelIngestion (its Message wording and its unrequested ResourceType member); this cause is the different branch - an EXISTING data set with no record for the ingestion id - which AWS refuses with a different status and a different error shape entirely, and which that issue's fix (rewording the 404 body) would leave refused as a 404.
Traces: behavioral check quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator booted from this checkout: 20/27 passed; service quicksight 20/27 (74%), 7 failed (6 of them blocked by the already-filed unimplemented StartAssetBundleImportJob / StartDashboardSnapshotJob stubs).

Failing check [mismatch] quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected, file check_quicksight_cancel_ingestion_unknown_id_on_direct_query_dataset_rejected.py line 189:

  assert cancelled[:2] == (400, "InvalidParameterValueException") and (
      cancelled[2] == no_record or cancelled[2].startswith(no_record + " "))
  where no_record = f"No record with datasetId {dataset_id} and ingestionId {ingestion_id}"

  AssertionError: cancelling an ingestion with no record answered
  (404, 'ResourceNotFoundException', 'Ingestion arn:aws:quicksight:us-west-2:000000000000:dataset/sim2real-qsing-ds-233ed300cee1/ingestion/sim2real-qsing-run-cc0c33be45f7 is not found')

Expected: HTTP 400, Error.Code InvalidParameterValueException, Error.Message "No record with datasetId <dataSetId> and ingestionId <ingestionId>" (optionally followed by a space and a request-dependent suffix the check leaves ungraded).
Actual:   HTTP 404, Error.Code ResourceNotFoundException, Error.Message "Ingestion <dataset-ingestion ARN> is not found".

The region (us-west-2), account (000000000000), the data set id sim2real-qsing-ds-233ed300cee1 and the ingestion id sim2real-qsing-run-cc0c33be45f7 are that run's values and are NOT part of the requirement: the requirement is the 400 status, the InvalidParameterValueException code, and the fixed "No record with datasetId " / " and ingestionId " text interpolating the request's own two URI labels.

Context from the same check that did pass before this assertion: CreateIngestion on the DIRECT_QUERY data set was correctly refused (400, InvalidParameterValueException, "DataSet is not accelerated. Will not refresh. datasetId: <arn>"), so the data set exists and demonstrably holds no ingestion record for the id - exactly the branch under test.

Model evidence: CancelIngestion errors = AccessDeniedException(401), InternalFailureException(500), InvalidParameterValueException(400), ResourceExistsException(409), ResourceNotFoundException(404), ThrottlingException(429); DescribeIngestion models the same set on the same URI.

## Steps to Reproduce
Boot the emulator from this checkout and replay the behavioral check quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected, or drive it directly against the quicksight endpoint:

1. Create a data source and a data set with ImportMode=DIRECT_QUERY (CreateDataSet with a CustomSql physical table), so the data set exists and can never hold an ingestion record.
2. Confirm CreateIngestion on it is refused 400 InvalidParameterValueException ("DataSet is not accelerated. Will not refresh. datasetId: <arn>") - no ingestion record is created.
3. Send DELETE /accounts/<12-digit account id>/data-sets/<that existing dataSetId>/ingestions/<an ingestionId matching ^[a-zA-Z0-9-_]+$ that was never recorded> (CancelIngestion).
4. Observe HTTP 404 with Error.Code ResourceNotFoundException and Error.Message "Ingestion arn:aws:quicksight:<region>:<account>:dataset/<dataSetId>/ingestion/<ingestionId> is not found".
5. AWS answers HTTP 400 with Error.Code InvalidParameterValueException and Error.Message "No record with datasetId <dataSetId> and ingestionId <ingestionId>" (bare request identifiers, possibly followed by a request-dependent suffix).
6. For contrast, the data-set-absent branch (GET/DELETE under a dataSetId that does not exist) must stay 404 ResourceNotFoundException "PreparedDataSource <dataSetId> is not found." - do not fix this by moving that branch.

Re-replay check quicksight.cancel-ingestion-unknown-id-on-direct-query-dataset-rejected to confirm the fix; it continues on to assert the identical 400/InvalidParameterValueException refusal for DescribeIngestion on the same ids.
