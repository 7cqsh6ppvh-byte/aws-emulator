Issue-Source: trace-sweep-divergence
Issue-Trace: simpledbv2-export-domain-to-s3-succeeds
Issue-Step: teardown#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: simpledbv2-export-domain-to-s3-succeeds
Issue-Shape-Id: com.amazonaws.simpledbv2#SimpleDBv2
Issue-Key: s3|DeleteBucket|2xx->4xx|status
Issue-Commit: b68a7c5f18058292cbc0d45e6f2cf63d32e3605f

# S3 DeleteBucket refuses an emptied bucket with 409 BucketNotEmpty after a SimpleDBv2 domain export

> _Note: this issue was identified against the code base at commit `b68a7c5f18058292cbc0d45e6f2cf63d32e3605f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteBucket

## Description
One cause.

Cause 1 of 1: DeleteBucket answers 409 instead of the modelled 204 when the bucket the fixture's teardown has already emptied is deleted at the end of a SimpleDBv2 domain-export flow (fixture simpledbv2-export-domain-to-s3-succeeds, step teardown#8).

AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) models DeleteBucket as DELETE /{Bucket} with HTTP code 204 and declares NO error shapes for the operation; its own documentation states only that "All objects (including all object versions and delete markers) in the bucket must be deleted before the bucket itself can be deleted". AWS therefore answers 204 No Content with an empty body once nothing remains in the bucket, and answers 409 with error code BucketNotEmpty (a code S3 documents but the model carries no shape for) ONLY while the bucket still holds a current object, a non-current version or a delete marker. The recorded response for this step is 204 with no body: on AWS the bucket was genuinely empty at that point in the sequence, i.e. everything the export flow put in it was accounted for by the preceding deletes of the same fixture.

Emulator: the same step gets HTTP 409. The emptiness gate in the DeleteBucket handler still regards the bucket as holding something: it refuses with error code BucketNotEmpty and the service's BucketNotEmpty message text whenever `!bucket.holds_no_versions()` — emptiness taken over the bucket's whole version history, including versions retained behind a delete marker. So after the export flow the emulator's S3 store still contains object state that the fixture's own cleanup did not (and on AWS did not have to) remove. The residue is consistent with the artifacts the SimpleDBv2 export writes into the bucket through the in-process S3 client — a data object `<s3KeyPrefix>/data/items.json` plus a separate manifest-summary object — surviving the cleanup the recording performed, and/or with a deleted object leaving a retained version or delete marker that the gate counts where AWS's bucket had none. Hypothesis: the emulator's export artifact key set and/or the version residue left by the preceding object deletes do not match what the recorded AWS run left behind, so the gate fires on state AWS did not have.

Why: a client that follows the documented lifecycle — delete the export artifacts, then delete the bucket — can never complete it against the emulator. 409 BucketNotEmpty is not a retryable condition, so teardown code, test harnesses and CloudFormation-style stack deletes that remove an export bucket wedge permanently and leak the bucket; any suite that exports a SimpleDB domain to S3 and then cleans up fails at cleanup even though every preceding call succeeded.

Fix: the S3 DeleteBucket handler's emptiness gate and the S3 object state that feeds it — `services/service-com-amazonaws-s3-amazons3/src/ops/delete_bucket.rs` (the `!bucket.holds_no_versions()` refusal) together with the object/version bookkeeping its deletes maintain, and the set of artifacts an export leaves in the bucket (`services/service-com-amazonaws-simpledbv2-simpledbv2/src/state/domain_export_run.rs::export_objects`). The requirement is that a bucket whose objects have all been deleted reports empty and DeleteBucket answers 204 No Content with an empty body; 409 with code BucketNotEmpty must be reserved for a bucket that really still holds an object, a version or a delete marker. In the BucketNotEmpty message the fixed text is the sentence S3 publishes for that code; only the bucket name is a value taken from the request.

No other open issue covers this step; the only other divergence in this corpus (sdb StartDomainExport domainName syntax) is already owned by 20261127T164127Z-sdb-startdomainexport-never-enforces-simpledb-s-domainname-syntax-rule.md.

## Evidence
Fixture simpledbv2-export-domain-to-s3-succeeds, step teardown#8, operation DeleteBucket (service s3).
Expected (recorded AWS): HTTP 204, empty body (model: DeleteBucket http code 204, no modelled errors).
Actual (emulator): HTTP 409 — replay detail "status: expected 204, got 409"; divergence_key service=s3|DeleteBucket|status=204->409|keys=status; verdict mismatch; affected_count 1.
The 409 is the handler's BucketNotEmpty refusal (services/service-com-amazonaws-s3-amazons3/src/ops/delete_bucket.rs: `if !bucket.holds_no_versions() { ... BUCKET_NOT_EMPTY_CODE, 409 ... }`), reached although the recorded run deleted the bucket's contents in the same teardown before this step.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Replay fixture simpledbv2-export-domain-to-s3-succeeds: create the S3 bucket, create the SimpleDB domain, StartDomainExport into the bucket (so the export writes its data and manifest artifacts), then run the fixture's teardown, which removes the objects it created and finally issues DELETE /<bucket>.
3. Observe step teardown#8: the emulator answers 409 (BucketNotEmpty) where the recording has 204 No Content.
4. Equivalently by hand: PutObject-free check — after the export flow, list the bucket and delete every key the fixture deletes, then DELETE /<bucket>; the emulator still refuses with 409 because object/version state remains in its store.
