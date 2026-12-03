Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: simpledbv2.export-lifecycle-lands-verified-data-in-s3
Issue-Shape-Id: com.amazonaws.simpledbv2#SimpleDBv2
Issue-Key: simpledbv2.export-lifecycle-lands-verified-data-in-s3|run#20|AssertionError|assert code == "404", (
Issue-Commit: a7cf861ccf28f613e64e2b43b28c5e8fd4200451

# GetExport.exportManifest resolves to a real S3 object because the export writes its artifacts at the very key it reports, instead of the AWSSimpleDB/<exportId>/<domainName> layout

> _Note: this issue was identified against the code base at commit `a7cf861ccf28f613e64e2b43b28c5e8fd4200451`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetExport

## Description
One root cause.

Cause 1 of 1: a domain export derives the key it WRITES its objects to from the same composition it reports in GetExport.exportManifest, so the advertised manifest key resolves to a live object and no object exists at the layout AWS actually writes.
Failing check id: simpledbv2.export-lifecycle-lands-verified-data-in-s3

AWS: StartDomainExport (POST /v2/StartDomainExport, HTTP 200; input domainName required, s3Bucket required, optional s3KeyPrefix @length 1..850) writes the export's artifacts into the caller's bucket under the service-fixed layout rooted at the caller's prefix, recorded as <s3KeyPrefix>/AWSSimpleDB/<exportId>/<domainName>/{manifest-summary.json, manifest-file.json, the data object(s) manifest-file.json names in its dataFileS3Key members}; manifest-summary.json carries domainName and itemsCount (the domain's REAL item count). GetExport (POST /v2/GetExport, HTTP 200) answers the optional member exportManifest (Smithy: GetExportResponse.exportManifest -> ExportManifestSummary, @length min 1) once the export is SUCCEEDED, and the recorded behavior is that this value names NO object the export wrote: it spells a different service segment and swaps the domain/id order relative to the real write layout, so a HEAD of that key is answered 404 NoSuchKey by S3. That mismatch is recorded behavior only — the Smithy model states nothing about either key template — and it is load-bearing for clients: on AWS the manifest must be located by LISTING the prefix, never by trusting exportManifest. No error code is involved on either call; both are 200 in the recording.

Emulator: the written keys and the reported field are one and the same string. StoredExport::export_key_prefix composes <s3KeyPrefix>/AmazonSimpleDB/<domainName>/<full exportArn>/ and StoredExport::manifest_key appends manifest-summary.json; settle() then stores exactly that value into export_manifest, and domain_export_run::export_objects writes the manifest object at export.manifest_key() plus one data object at .../data/items.json. The consequence the check caught: s3.head_object(Bucket=<bucket>, Key=GetExport.exportManifest) SUCCEEDS (HTTP 200) where AWS answers 404, and nothing at all exists under the AWS layout <s3KeyPrefix>/AWSSimpleDB/<exportId>/<domainName>/ — no manifest-summary.json, no manifest-file.json (the emulator writes none; it inlines a dataFileS3Keys list into the summary and spells the count member itemCount instead of itemsCount).

This is the same key-composition area as the open issue 20261128T071602Z-simpledbv2-domain-export-writes-its-s3-objects-under-the.md, which carries only the replay key of the sibling check simpledbv2.export-client-token-reused-for-other-domain-rejected and does not carry this check's: that issue asserts the missing AWSSimpleDB layout, this check additionally pins the resolvability INVARIANT of the reported field (exportManifest must not resolve). Closing one without the other leaves this check red, so both must be re-replayed.

Why: a client calibrated against AWS consumes an export by listing <prefix>/AWSSimpleDB/<exportId>/<domainName>/ and reading manifest-file.json to learn which data objects to fetch; against the emulator that prefix is empty, so a SUCCEEDED export looks like it produced nothing. Conversely, code written against the emulator learns that GetExport.exportManifest is a fetchable key and that the summary alone lists the data files — in production that HEAD/GET is a 404 and there is no dataFileS3Keys member, so the consumer breaks on the first real export.

Fix: the export key-space composition and the export run's object set in the simpledbv2 state layer (not the serializer): export_key_prefix must root the caller's s3KeyPrefix verbatim, then the service segment AWS uses, then the export id, then the domain name, and the run must write the manifest summary, a manifest file enumerating the data objects (dataFileS3Key per entry), and those data objects, with the summary's real item count under the member name AWS uses. The value reported in exportManifest must stay the non-resolving rendering AWS publishes, i.e. it must NOT be derived from the corrected write key.

Traces: simpledbv2.export-lifecycle-lands-verified-data-in-s3 (one domain with two items, export polled to SUCCEEDED, then head_object on the reported exportManifest). File/line citations: services/service-com-amazonaws-simpledbv2-simpledbv2/src/state.rs:143 (EXPORT_KEY_SERVICE_SEGMENT = "AmazonSimpleDB"), state.rs:213 (export_manifest = manifest_key()), state.rs:247-267 (export_key_prefix / manifest_key), src/state/domain_export_run.rs:155-188 (export_objects writes at manifest_key() and .../data/items.json, emits itemCount/dataFileS3Keys, writes no manifest-file.json).

## Evidence
Check: simpledbv2.export-lifecycle-lands-verified-data-in-s3 (mismatch)

Setup: s3.create_bucket(Bucket=B); sdb.create_domain(DomainName=D); two PutAttributes (widget-1 color=red, widget-2 color=blue); simpledbv2.start_domain_export(domainName=D, s3Bucket=B, s3KeyPrefix="exports/"); poll get_export(exportArn=...) to SUCCEEDED; then s3.head_object(Bucket=B, Key=GetExport.exportManifest).

Expected (recorded AWS): head_object on the reported exportManifest raises ClientError with code "404" — the field names no object the export wrote. The export's real artifacts are listed under Prefix="exports/" at keys containing the fixed segment /AWSSimpleDB/, with exactly one manifest-summary.json, a manifest-file.json beside it whose entries' dataFileS3Key values are keys that exist, and a manifest-summary.json whose domainName is the exported domain and whose itemsCount is the domain's real item count (2 here).

Actual (emulator): head_object returned success, so the reported key is a live object. Reported field this run:
  exports//AmazonSimpleDB/<domain>/arn:aws:sdb:us-west-2:000000000000:domain/<domain>/export/<exportId>/manifest-summary.json
and the export wrote its objects at exactly that key plus .../data/items.json. Nothing exists under exports//AWSSimpleDB/<exportId>/<domain>/.

Failure text (the quoted key's bucket, domain, account 000000000000, region us-west-2 and export uuid are this run's values, not requirements):
  File "check_simpledbv2_export_lifecycle_lands_verified_data_in_s3.py", line 150, in run
    assert code == "404", ...
  AssertionError: expected GetExport.exportManifest 'exports//AmazonSimpleDB/sim2real-behav-sdbexp-a2b31d1d626e/arn:aws:sdb:us-west-2:000000000000:domain/sim2real-behav-sdbexp-a2b31d1d626e/export/bf598750-0970-4e41-9bff-eacb6841aa30/manifest-summary.json' to NOT resolve to a real S3 object (a known AWS defect), but head_object returned success or a different error

Requirements vs values: fixed text is the write-layout segment AWSSimpleDB and the artifact names manifest-summary.json / manifest-file.json, the manifest member names (domainName, itemsCount, dataFileS3Key), and the invariant that the HEAD of exportManifest is a 404/NoSuchKey. Variable, taken from the request and state: the bucket, the s3KeyPrefix, the domain name, the export id, the account and the region.

HTTP status and error code: StartDomainExport and GetExport are 200 in AWS and in the emulator; the diverging status is S3's answer to the HEAD of the advertised manifest key — AWS 404 (NoSuchKey), emulator 200.

## Steps to Reproduce
1. Boot the emulator and point botocore at it with clients for `sdb`, `simpledbv2` and `s3`.
2. s3.create_bucket(Bucket=B) (with CreateBucketConfiguration.LocationConstraint outside us-east-1).
3. sdb.create_domain(DomainName=D); sdb.put_attributes(DomainName=D, ItemName="widget-1", Attributes=[{"Name":"color","Value":"red"}]); same for widget-2/blue.
4. r = simpledbv2.start_domain_export(domainName=D, s3Bucket=B, s3KeyPrefix="exports/"); arn = r["exportArn"].
5. Poll simpledbv2.get_export(exportArn=arn) until exportStatus leaves PENDING/IN_PROGRESS; it reaches SUCCEEDED.
6. s3.head_object(Bucket=B, Key=get_export(exportArn=arn)["exportManifest"]) -> AWS raises ClientError with code "404"; the emulator returns success.
7. s3.list_objects_v2(Bucket=B, Prefix="exports/") -> AWS returns keys containing /AWSSimpleDB/<exportId>/<D>/ including exactly one manifest-summary.json and a manifest-file.json; the emulator returns only exports//AmazonSimpleDB/<D>/<full exportArn>/manifest-summary.json and .../data/items.json.
8. Equivalent single command: replay the behavioral check simpledbv2.export-lifecycle-lands-verified-data-in-s3.
