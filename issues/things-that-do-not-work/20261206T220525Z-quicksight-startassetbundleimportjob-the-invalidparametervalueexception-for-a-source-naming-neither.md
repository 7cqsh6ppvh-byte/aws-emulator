Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: quicksight.asset-bundle-import-requires-exactly-one-source-rejected
Issue-Shape-Id: com.amazonaws.quicksight#QuickSight_20180401
Issue-Key: quicksight.asset-bundle-import-requires-exactly-one-source-rejected|run#17|AssertionError|assert got == ("InvalidParameterValueException", _NEITHER), (
Issue-Commit: 70e99a9e99605403b538e75cb320f2da0ce76f8e

# StartAssetBundleImportJob: the InvalidParameterValueException for a source naming neither/both of Body and S3Uri uses one invented message instead of AWS's two distinct texts

> _Note: this issue was identified against the code base at commit `70e99a9e99605403b538e75cb320f2da0ce76f8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartAssetBundleImportJob

## Description
One net-new cause in quicksight.

Cause 1 of 1: StartAssetBundleImportJob correctly refuses an AssetBundleImportSource that names no file, and one that names both Body and S3Uri, with 400 InvalidParameterValueException — but it renders a SINGLE emulator-authored message for both cases instead of the two distinct messages AWS answers, so a client cannot tell the two negative classes apart from the error. Failing check: quicksight.asset-bundle-import-requires-exactly-one-source-rejected.

AWS: Smithy (services/service-com-amazonaws-quicksight-quicksight-20180401/smithy-model/com-amazonaws-quicksight-quicksight-20180401.json) models StartAssetBundleImportJob.AssetBundleImportSource as @required, targeting structure AssetBundleImportSource with exactly two optional members — Body (AssetBundleImportBodyBlob, @length 0..20971520, @sensitive) and S3Uri (S3Uri, pattern ^(https|s3)://([^/]+)/?(.*)$) — and lists InvalidParameterValueException (HTTP 400, "One or more parameters has a value that isn't valid") among its errors. The model does not state the wording; recorded behavior supplies it, and AWS words the two classes differently:
  - source names NEITHER member -> 400 InvalidParameterValueException, Message "Both AssetBundleInputSource.S3Uri and AssetBundleInputSource.Body are null in the request - one or the other must be set"
  - source names BOTH members    -> 400 InvalidParameterValueException, Message "Both AssetBundleInputSource.S3Uri and AssetBundleInputSource.Body are present in the request - only one should be set"
In both messages the entire text is FIXED: there are no request- or state-derived values in them (the member names AssetBundleInputSource.S3Uri and AssetBundleInputSource.Body are literal parts of AWS's text, note AWS's own spelling "AssetBundleInputSource", not the modeled shape name "AssetBundleImportSource"). Neither request is recorded as starting a job.

Emulator: both classes are refused with the same single text. The replay observed, for the no-source request, ('InvalidParameterValueException', 'Invalid AssetBundleImportSource. Exactly one of Body and S3Uri must name the asset bundle file to import'). The code shows one shared constant for both: services/service-com-amazonaws-quicksight-quicksight-20180401/src/ops/start_asset_bundle_import_job.rs line 228-238 maps `ImportSource::named_by(...) == None` — which collapses the (None, None) and (Some, Some) arms together at lines 477-483 — onto `crate::state::asset_bundle_import_source_message()`. So the status (400) and the code (InvalidParameterValueException) match AWS, but the message is emulator-authored and identical for the two classes.

Why: the message is the only thing distinguishing the two negative classes on this error (same status, same code). A client, SDK retry/branching logic or test that matches on AWS's documented text — "... are null in the request - one or the other must be set" vs "... are present in the request - only one should be set" — never matches, and tooling that surfaces the error to a user reports wording AWS never emits, so the user is not told whether to add a source or to remove one.

Fix: the input validation of the StartAssetBundleImportJob handler (services/service-com-amazonaws-quicksight-quicksight-20180401/src/ops/start_asset_bundle_import_job.rs) together with the message helper it calls in crate::state: the source check must distinguish the empty source from the over-specified source and render AWS's own fixed text for each, rather than one shared string for both arms.

Traces: quicksight.asset-bundle-import-requires-exactly-one-source-rejected (the no-source assertion is the one that fired; the both-sources assertion in the same check asserts the second text and is blocked behind it).

## Evidence
Check quicksight.asset-bundle-import-requires-exactly-one-source-rejected, run.py BODY phase, check_quicksight_asset_bundle_import_requires_exactly_one_source_rejected.py line 146:

    assert got == ("InvalidParameterValueException", _NEITHER)
    AssertionError: an import with no source was refused with ('InvalidParameterValueException', 'Invalid AssetBundleImportSource. Exactly one of Body and S3Uri must name the asset bundle file to import')

Expected (AWS), StartAssetBundleImportJob with AssetBundleImportSource={}:
  HTTP 400, Code InvalidParameterValueException,
  Message "Both AssetBundleInputSource.S3Uri and AssetBundleInputSource.Body are null in the request - one or the other must be set"

Expected (AWS), same call with BOTH Body and S3Uri set:
  HTTP 400, Code InvalidParameterValueException,
  Message "Both AssetBundleInputSource.S3Uri and AssetBundleInputSource.Body are present in the request - only one should be set"

Actual (emulator), BOTH of the above classes:
  HTTP 400, Code InvalidParameterValueException,
  Message "Invalid AssetBundleImportSource. Exactly one of Body and S3Uri must name the asset bundle file to import"

Fixed vs variable text: in both AWS messages every character is fixed text — no request value, id, name, limit or timestamp appears in either. The divergence is therefore purely in wording, and in the emulator collapsing two distinct messages into one.

Code: services/service-com-amazonaws-quicksight-quicksight-20180401/src/ops/start_asset_bundle_import_job.rs:228-238 (single InvalidParameterValueException built from crate::state::asset_bundle_import_source_message()) and :477-483 (ImportSource::named_by returns None for both (None,None) and (Some,Some)).

## Steps to Reproduce
1. Create a QuickSight theme and export it with StartAssetBundleExportJob so a valid bundle exists (not required to see the divergence, but it is what the check does first).
2. Call StartAssetBundleImportJob with AwsAccountId=<account>, a fresh AssetBundleImportJobId, AssetBundleImportSource={} (neither Body nor S3Uri), OverrideParameters={"ResourceIdOverrideConfiguration":{"PrefixForAllResources":"<prefix>-"}}, FailureAction="ROLLBACK".
   Observe HTTP 400 / InvalidParameterValueException with Message "Invalid AssetBundleImportSource. Exactly one of Body and S3Uri must name the asset bundle file to import"; AWS answers "Both AssetBundleInputSource.S3Uri and AssetBundleInputSource.Body are null in the request - one or the other must be set".
3. Call it again with another fresh job id and AssetBundleImportSource carrying BOTH Body=<exported zip bytes> and S3Uri=<any s3:// uri>.
   Observe the SAME message; AWS answers "Both AssetBundleInputSource.S3Uri and AssetBundleInputSource.Body are present in the request - only one should be set".
4. Confirm no job was recorded for either id via DescribeAssetBundleImportJob.
