Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mgn__s3.exported-inventory-reimport-updates-application-in-place
Issue-Key: mgn__s3.exported-inventory-reimport-updates-application-in-place|run#16|KeyError|assert export["s3BucketOwner"] == ctx.account, "the export defaulted to another bucket owner"
Issue-Commit: 9296c6d95769e7cd94dedc2f2b7f8b30cc133ea5

# mgn StartExport omits s3BucketOwner from the ExportTask when the request does not supply it, instead of defaulting it to the calling account

> _Note: this issue was identified against the code base at commit `9296c6d95769e7cd94dedc2f2b7f8b30cc133ea5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExport

## Description
Cause 1 of 1: StartExport's answer drops the modeled `exportTask.s3BucketOwner` member whenever the request omits the optional `s3BucketOwner` input, so a client reading the bucket owner of the export it just started gets a response with no such key at all.

AWS: Smithy (services/service-com-amazonaws-mgn-applicationmigrationservice/smithy-model/com-amazonaws-mgn-applicationmigrationservice.json) models StartExport -> StartExportResponse.exportTask : ExportTask, whose member `s3BucketOwner` targets `com.amazonaws.mgn#AccountID` (@length min 12 max 12, @pattern [0-9]{12,}); the input member `s3BucketOwner` of StartExportRequest is OPTIONAL. The model does not state a default, so: recorded behavior only — the recording shows that when the request supplies no `s3BucketOwner`, Application Migration Service resolves the expected bucket owner to the account the request is signed for and REPORTS it on the returned ExportTask, i.e. `exportTask.s3BucketOwner` is present and equals the caller's 12-digit account id. The value is a value of request context (the signing account), not a fixed string; the requirement is that the member is present and carries the resolved owner account.

Emulator: StartExport copies the input member through verbatim (`let bucket_owner = input.s3_bucket_owner.clone();`) and stores it as `ExportRecord.s3_bucket_owner`, which stays `None` for a request that omitted it; `ExportRecord::to_shape` then serializes no `s3BucketOwner`, so the 202 body for a request without the input member has no `s3BucketOwner` key. Replay: `export = mgn.start_export(s3Bucket=..., s3Key="export/plan.csv")["exportTask"]` followed by `export["s3BucketOwner"]` raises `KeyError: 's3BucketOwner'`.

Why: a client that reads back the owner the export was pinned to — to confirm the export is writing into its own account's bucket, to log it, or to echo it into a later StartExport/ListExports comparison — gets a KeyError / absent field rather than its account id, and cannot tell "defaulted to my account" from "pinned to someone else's account". The same gap also means the emulator never sends an expected-bucket-owner condition on the S3 PutObject for the defaulted case, so a cross-account bucket mix-up that AWS would refuse is silently accepted.

Fix: StartExport's handler — resolve the effective bucket owner when the input member is absent (the account the request is signed for, the same value `crate::state::account_key(None)` already yields in this handler) before building `ExportRecord`, so the stored record and the serialized `ExportTask` both carry it, and so the S3 write carries that expected bucket owner. The state record/serializer (`ExportRecord` / `ExportRecord::to_shape`) must then always emit the member for a stored export.

Traces: behavioral check mgn__s3.exported-inventory-reimport-updates-application-in-place (the assertion at check line 93, `assert export["s3BucketOwner"] == ctx.account`). Code sites: services/service-com-amazonaws-mgn-applicationmigrationservice/src/ops/start_export.rs:183 (input copied through), :266 (`s3_bucket_owner: bucket_owner`), :278 (`export.to_shape(started_at)`), and `ExportRecord::to_shape` in services/service-com-amazonaws-mgn-applicationmigrationservice/src/state.rs.

Note: this check's service could be read from the suite heading `### mgn__s3`; the defect itself is in the mgn StartExport handler. No open issue covers it — the nearest open mgn issues (20261204T172452Z-mgn-account-initialization-gate-never-refuses-the-served.md, 20261023T003710Z-mgn-tag-api-and-createlaunchconfigurationtemplate-answer-501-notimplemented.md) concern the account-initialization gate and the tag/launch-template 501s, not StartExport's response shape.

## Evidence
Expected (AWS, per recording): StartExport returns HTTP 202 with exportTask containing s3BucketOwner = the calling account's 12-digit id (AccountID: @length 12..12, @pattern [0-9]{12,}) when the request omits the optional s3BucketOwner input.

Actual (emulator): HTTP 202, exportTask has no s3BucketOwner key at all. Replay failure:
  File "check_mgn__s3_exported_inventory_reimport_updates_application_in_place.py", line 93, in run
    assert export["s3BucketOwner"] == ctx.account, "the export defaulted to another bucket owner"
  KeyError: 's3BucketOwner'

Fixed text of the assertion message vs variable parts: the requirement is the presence of the member and that its value is the caller's account id (a request-context value, never the literal account digits from one run).

## Steps to Reproduce
1. Boot the emulator and initialize the mgn account.
2. Create an S3 bucket in the request Region, e.g. `s3.create_bucket(Bucket=<bucket>, CreateBucketConfiguration={"LocationConstraint": <region>})`.
3. Call `mgn.start_export(s3Bucket=<bucket>, s3Key="export/plan.csv")` with NO `s3BucketOwner` input member.
4. Inspect the 202 response's `exportTask`: the `s3BucketOwner` key is absent (KeyError in botocore's dict). AWS returns it set to the calling account id.
5. Equivalent full replay: run behavioral check mgn__s3.exported-inventory-reimport-updates-application-in-place.
