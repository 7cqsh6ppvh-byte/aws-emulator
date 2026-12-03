Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3__simpledbv2.export-domain-to-s3-contains-written-items
Issue-Key: s3__simpledbv2.export-domain-to-s3-contains-written-items|run#24|AssertionError|assert data_keys, f"export reported SUCCEEDED but wrote no data file under exports/ in {bucket!r}"
Issue-Commit: 720cf1f1ccf891f4fd02253f0abaedf2073c74d9

# A SUCCEEDED domain export writes no data object under a data/ segment, so a prefix listing finds no exported items

> _Note: this issue was identified against the code base at commit `720cf1f1ccf891f4fd02253f0abaedf2073c74d9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartDomainExport

## Description
One root cause.

Cause 1 of 1: the object set a domain export writes into the caller's bucket omits the `data/` segment AWS keys its export data objects under, so a client that lists the prefix it asked for and selects the export's DATA objects by that segment finds none even though GetExport reports the export SUCCEEDED.
Failing check id: s3__simpledbv2.export-domain-to-s3-contains-written-items

AWS: StartDomainExport (POST /v2/StartDomainExport, HTTP 200; Smithy: input `domainName` required, `s3Bucket` required @length 3..255 @pattern ^[a-z0-9A-Z]+[\.\-\w]*[a-z0-9A-Z]+$, optional `s3KeyPrefix` @length 1..850, `s3SseAlgorithm` enum, `s3BucketOwner` @pattern ^[0-9]{12}$, `clientToken` idempotencyToken; output `exportArn`/`clientToken`/`requestedAt`) "initiates the export of a SimpleDB domain to an S3 bucket" and the export IS the write: the artifacts land in the named bucket under the caller's `s3KeyPrefix`. Recorded behavior only for the key layout — the Smithy model constrains `s3KeyPrefix` but states no key template. What the recording shows is that the export's DATA objects are keyed under a `data/` segment inside the export's own key space, i.e. a key of the form `<s3KeyPrefix>/AWSSimpleDB/<exportId>/<domainName>/data/<data file>`, distinct from the manifest objects that sit beside that segment rather than inside it. The fixed text of that layout is the literal segments `AWSSimpleDB` and `data`; the variable parts are the caller's prefix, the export id (last segment of the minted `exportArn`) and the exported domain name, all taken from the request and the export's own record. Each data object is a JSON array with one record per exported item, each record carrying `itemName` and `attributes` as a list of `{name, values:[...]}`. GetExport then answers HTTP 200 with `exportStatus` = SUCCEEDED and the same `domainName`/`s3Bucket` the start named. No error code is involved on either call — the divergence is purely in the S3 object keys the export writes.

Emulator: the export writes exactly three objects, all flat inside the export key space and none under a `data/` segment: `<s3KeyPrefix>/AWSSimpleDB/<exportId>/<domainName>/items.json`, `.../manifest-file.json` and `.../manifest-summary.json`. GetExport still reports `exportStatus` SUCCEEDED, `domainName` and `s3Bucket` as asked, so the export announces that it completed while a listing filtered to the export's data objects by their `data/` segment returns nothing. Replay evidence: after StartDomainExport(s3KeyPrefix="exports/", s3SseAlgorithm="AES256", s3BucketOwner=<account>) polled to SUCCEEDED, `list_objects_v2(Prefix="exports/")` held no key containing `/data/`, and the check failed with `AssertionError: export reported SUCCEEDED but wrote no data file under exports/ in '<bucket>'` (the bucket name in that text is this run's generated value, not a requirement).

Why: a client calibrated against AWS consumes an export by listing the prefix it asked for and reading the objects under `<prefix>/AWSSimpleDB/<exportId>/<domainName>/data/`, treating everything outside that segment as manifest metadata. Against the emulator that selection is empty, so the consumer concludes a SUCCEEDED export carried zero items and either silently processes nothing or fails as if the domain were empty. Any bucket policy, lifecycle rule, S3 notification filter or prefix-scoped IAM statement keyed on the real `data/` sub-space matches nothing here, and code written against the emulator learns a flat layout that does not exist in production.

Fix: the export's object-set composition in the operation's state layer for simpledbv2 — the export key-space helper and the run that writes the objects, not a serializer. The data objects must be keyed inside a `data/` segment of the export's key space while the manifest summary and manifest file stay beside it, and the manifest file's `dataFileS3Key` entries must name the data keys as written so a client that parses the manifest and a client that lists the prefix agree.

Relation to an already-open issue: 20261128T071602Z-simpledbv2-domain-export-writes-its-s3-objects-under-the.md covers the service segment and the export-id/domain ordering of this key space and spells the recorded layout as `<s3KeyPrefix>/AWSSimpleDB/<exportId>/<domainName>/<data file(s) named by manifest-file.json>` — it does NOT name the `data/` segment, and the checkout now composes exactly the flat form that issue asked for, so this cause survives it and is not covered by it.

Traces: s3__simpledbv2.export-domain-to-s3-contains-written-items. File/line citations for the composition: services/service-com-amazonaws-simpledbv2-simpledbv2/src/state.rs:262-272 (export_key_prefix), state.rs:134-147 (MANIFEST_SUMMARY_FILE / MANIFEST_FILE_OBJECT / EXPORT_KEY_SERVICE_SEGMENT), src/state/domain_export_run.rs:46 (DATA_FILE = "items.json"), domain_export_run.rs:159-198 (export_objects composes data_key as export_key_prefix() + DATA_FILE, with no data/ segment).

## Evidence
Check: s3__simpledbv2.export-domain-to-s3-contains-written-items (mismatch)

Setup: sdb.create_domain(D); two PutAttributes — item-widget{color=blue}, item-gadget{size=large}; s3.create_bucket(B) (with CreateBucketConfiguration.LocationConstraint outside us-east-1); simpledbv2.start_domain_export(domainName=D, s3Bucket=B, s3KeyPrefix="exports/", s3SseAlgorithm="AES256", s3BucketOwner=<account>, clientToken=<uuid>); poll simpledbv2.get_export(exportArn=...) until exportStatus leaves PENDING/IN_PROGRESS.

Expected (recorded AWS): GetExport answers HTTP 200 with exportStatus=SUCCEEDED, domainName=D, s3Bucket=B, and list_objects_v2(Bucket=B, Prefix="exports/") returns at least one key whose path carries a `data/` segment — `exports//AWSSimpleDB/<exportId>/<D>/data/<data file>` — whose body is a JSON array of per-item records {itemName, attributes:[{name, values:[...]}]} covering exactly item-widget{color=blue} and item-gadget{size=large}. Fixed text of the key: the literal segments `AWSSimpleDB` and `data`. Variable parts: the caller's prefix ("exports/"), the export id from the minted exportArn, the domain name.

Actual (emulator): GetExport answers 200 SUCCEEDED with the right domainName and s3Bucket, but the only keys under the prefix are exports//AWSSimpleDB/<exportId>/<D>/items.json, exports//AWSSimpleDB/<exportId>/<D>/manifest-file.json and exports//AWSSimpleDB/<exportId>/<D>/manifest-summary.json — none carries a `data/` segment, so the data selection is empty and the exported items are never read.

Failure text (the bucket name is this run's generated value only):
  File "check_s3__simpledbv2_export_domain_to_s3_contains_written_items.py", line 115, in run
    assert data_keys, f"export reported SUCCEEDED but wrote no data file under exports/ in {bucket!r}"
  AssertionError: export reported SUCCEEDED but wrote no data file under exports/ in 'sim2real-behav-sdbv2-bucket-b57b50163112'

HTTP status and error code: none diverge. StartDomainExport and GetExport are both HTTP 200 on AWS and on the emulator; the divergence is the set and keys of the S3 objects the export writes.

Not requirements: the generated bucket and domain names, the account id, the region, the export uuid, the requestedAt/exportDataCutoffTime timestamps, and the data file's own file name. The requirement is that the export's data object(s) are keyed inside a `data/` segment of `<s3KeyPrefix>/AWSSimpleDB/<exportId>/<domainName>/` and carry the exported items in the recorded JSON form.

## Steps to Reproduce
1. Boot the emulator and point botocore at it with clients for `sdb`, `simpledbv2` and `s3`.
2. s3.create_bucket(Bucket=B) (add CreateBucketConfiguration.LocationConstraint=<region> outside us-east-1).
3. sdb.create_domain(DomainName=D); sdb.put_attributes(DomainName=D, ItemName="item-widget", Attributes=[{"Name":"color","Value":"blue","Replace":True}]); sdb.put_attributes(DomainName=D, ItemName="item-gadget", Attributes=[{"Name":"size","Value":"large","Replace":True}]).
4. r = simpledbv2.start_domain_export(domainName=D, s3Bucket=B, s3KeyPrefix="exports/", s3SseAlgorithm="AES256", s3BucketOwner=<account>, clientToken=str(uuid.uuid4())); arn = r["exportArn"].
5. Poll simpledbv2.get_export(exportArn=arn) until exportStatus is SUCCEEDED or FAILED; it reaches SUCCEEDED.
6. s3.list_objects_v2(Bucket=B, Prefix="exports/") and keep the keys containing "/data/": AWS returns the export's data object(s); the emulator returns none (its keys are exports//AWSSimpleDB/<exportId>/<D>/items.json, .../manifest-file.json, .../manifest-summary.json).
7. s3.get_object on a data key and json.loads the body: AWS gives a JSON array of {itemName, attributes:[{name, values:[...]}]} covering both seeded items. Against the emulator step 6 already yielded nothing to fetch.
8. Equivalent single command: replay the behavioral check s3__simpledbv2.export-domain-to-s3-contains-written-items.
