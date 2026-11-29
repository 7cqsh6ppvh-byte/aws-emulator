Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: opensearchserverless.cancel-completed-ingestion-job-conflict-rejected
Issue-Shape-Id: com.amazonaws.opensearchserverless#OpenSearchServerless
Issue-Key: opensearchserverless.cancel-completed-ingestion-job-conflict-rejected|run#44|AssertionError|assert stats.get("objectsIngested") == 1 and stats.get("objectsFailed") == 0, (
Issue-Commit: 1ea36e61deaf4d0e083334cf72bc7ca56bcbe084

# opensearchserverless ingestion jobs count every newline-delimited-JSON (NDJSON) source object as FAILED instead of ingested, so a COMPLETED job reports objectsIngested 0 / objectsFailed 1 and indexes nothing

> _Note: this issue was identified against the code base at commit `1ea36e61deaf4d0e083334cf72bc7ca56bcbe084`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateIngestionJob

## Description
1 net-new cause. Note on prior art: open issue 20261128T021332Z-opensearchserverless-2-net-new-causes-createingestionjob-is-unimplemented.md is grounded in this same check, but it describes CreateIngestionJob answering 501 NotImplemented and CancelIngestionJob's COMPLETED-job ConflictException being unreachable. Neither is what fails now: CreateIngestionJob is served, the job runs and reaches COMPLETED, and the check now fails strictly later, on the ingestion STATISTICS the completed job reports. That statistics defect is not named by that issue (nor by 20261127T161519Z-aoss-ingestion-job-plane-unimplemented... or 20261129T141750Z-aoss-ingestion-job-not-found-wording-and-idempotent...), so it is filed here as a distinct root cause.

Cause 1 of 1: an S3 source object whose body is newline-delimited JSON is accounted for as a failed object and never indexed.

AWS: recorded behavior only for the document format — the Smithy model (services/service-com-amazonaws-opensearchserverless-opensearchserverless/smithy-model/com-amazonaws-opensearchserverless-opensearchserverless.json) models CreateIngestionJob.source as IngestionJobSource{s3: IngestionJobS3Source{bucket, bucketOwnerAccountId, keyPrefix}} and the completed job's IngestionJobDetail.statistics as IngestionStatistics{s3: S3Statistics{objectsDiscovered, objectsIngested, objectsFailed}}, documented as "The number of Amazon S3 objects discovered for ingestion / successfully ingested / that failed to be ingested"; CreateIngestionJob's own doc says the job "scans the source bucket, indexes the documents it finds, and then completes". The model says nothing about the on-object encoding. What the recording establishes: a bulk ingestion over a key prefix holding ONE object of newline-delimited JSON (one JSON object per line, Content-Type application/x-ndjson — the bulk format OpenSearch ingestion consumes) ingests that object. When the job reaches status COMPLETED / state INGESTION_COMPLETE, GetIngestionJob reports statistics.s3.objectsIngested == 1 and statistics.s3.objectsFailed == 0 for that one object, and the records it held are in the target index. objectsFailed is reserved for objects the service genuinely could not read or index.

Emulator: the job settles to COMPLETED but reports statistics.s3 == {objectsDiscovered: 1, objectsIngested: 0, objectsFailed: 1}; the object's records are never written to the index. Root cause: the ingestion worker admits only a body that parses as a SINGLE JSON object. services/service-com-amazonaws-opensearchserverless-opensearchserverless/src/state/ingestion_worker.rs fn ingested_document (lines 600-607) does `serde_json::from_slice::<serde_json::Value>(bytes)` over the WHOLE object body and returns None unless the single parsed value `is_object()`. A multi-line NDJSON body is not one JSON value, so from_slice fails, ingested_document answers None, and fn ingest_chunk (lines 524-591) pushes the key onto `failures` with the reason "the object does not hold a JSON document" (line 539) — so it lands in objectsFailed (lines 587-589) and nothing is offered to ServiceState::write_collection_index_documents (line 556). Every NDJSON object is therefore mis-accounted, independent of how many lines it holds.

Why: a client gets a job that claims success while having ingested nothing. Status is COMPLETED and no failureReasons are set, so a caller that polls to a terminal status and treats COMPLETED as "my data is in the index" proceeds against an empty index; a caller that instead trusts statistics sees objectsFailed equal to every object it staged and concludes its bucket, its permissions or its data are broken, when the request was exactly what AWS accepts. Because NDJSON is the normal bulk-ingestion encoding, this makes the whole ingestion-job plane unusable for real payloads, and it also hides any genuinely failed object inside a count that is wrong for every object.

Fix: the ingestion worker's document decoding and the accounting that depends on it — crate::state::ingestion_worker::ingested_document must decode an object body into the sequence of documents it holds (a single JSON object as one document, and a newline-delimited JSON body as one document per non-empty line), and ingest_chunk must offer those documents to write_collection_index_documents and count the OBJECT as ingested when its documents were taken, leaving objectsFailed for objects that truly could not be read, parsed or indexed. objectsDiscovered must stay the key count the source listing answered. Same path serves CreateIngestionStream, so the stream statistics are affected identically.

Traces: opensearchserverless.cancel-completed-ingestion-job-conflict-rejected.

## Evidence
Behavioral suite simparity-behavioral-aws-v1: 113/120 passed. Failing check [mismatch] opensearchserverless.cancel-completed-ingestion-job-conflict-rejected.

Assertion that failed (check source line 269):
  assert stats.get("objectsIngested") == 1 and stats.get("objectsFailed") == 0
  AssertionError: expected one object ingested and none failed, got {'objectsDiscovered': 1, 'objectsIngested': 0, 'objectsFailed': 1}

Expected (recorded AWS): after the job created over keyPrefix 'catalog/' reaches a terminal status, GetIngestionJob.ingestionJobDetail.status == 'COMPLETED' and .statistics.s3 == {objectsDiscovered: 1, objectsIngested: 1, objectsFailed: 0}.
Actual (emulator): status == 'COMPLETED' (that part matches) but .statistics.s3 == {objectsDiscovered: 1, objectsIngested: 0, objectsFailed: 1}.

The single staged object is s3://<bucket>/catalog/items.ndjson, Content-Type application/x-ndjson, body = two JSON objects, one per line, newline-terminated:
  {"sku": "kettle-01", "title": "Stovetop kettle", "price": 29}\n{"sku": "mug-07", "title": "Stoneware mug", "price": 12}\n
Everything before the statistics assertion succeeds: the encryption security policy, the NEXTGEN collection group, the SEARCH collection polled to ACTIVE, the S3 bucket and objects, the IAM caller role + data access policy, CreateIngestionJob (200, ingestionJobDetail with a 20-64 char lowercase ingestionJobId and the echoed ingestionJobName), and the poll to a terminal status. So the divergence is isolated to the ingestion the job performs and the counters it reports — no transport, credential or provisioning failure is involved.

Source evidence in the checkout:
  services/service-com-amazonaws-opensearchserverless-opensearchserverless/src/state/ingestion_worker.rs:600-607 — ingested_document(): serde_json::from_slice over the entire body, then `if !value.is_object() { return None }`. An NDJSON body fails from_slice.
  ...ingestion_worker.rs:536-539 — ObjectRead::Served(bytes) => match ingested_document(&bytes) { Some => documents.push(...), None => failures.push((key, "the object does not hold a JSON document")) }.
  ...ingestion_worker.rs:556-560, 584-590 — only `documents` is offered to write_collection_index_documents; objects_failed = failures.len() + not_taken, so the NDJSON object is counted failed.
  ...ingestion_worker.rs:264-272 — the job is then set to INGESTION_JOB_COMPLETED / INGESTION_STATE_COMPLETE regardless of how the objects were accounted for, and no failureReasons are recorded.

Model: S3Statistics{objectsDiscovered, objectsIngested, objectsFailed} (all Long) and IngestionJobDetail.statistics -> IngestionStatistics{s3} exist in the on-disk model; the status enum IngestionJobStatus includes COMPLETED ("Bulk ingestion finished; job is complete") and FAILED. Nothing in the model restricts a source object to a single JSON value — hence 'recorded behavior only' for the format rule.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay behavioral suite simparity-behavioral-aws-v1.
2. Run check opensearchserverless.cancel-completed-ingestion-job-conflict-rejected, or reproduce by hand:
   a. CreateSecurityPolicy(type='encryption') for collection/<coll-name>; CreateCollectionGroup(generation='NEXTGEN', standbyReplicas='ENABLED'); CreateCollection(name=<coll-name>, type='SEARCH', collectionGroupName=<group>); poll BatchGetCollection until status ACTIVE.
   b. S3: CreateBucket(<bucket>), then PutObject(Bucket=<bucket>, Key='catalog/items.ndjson', ContentType='application/x-ndjson', Body=two JSON objects separated by '\n' and newline-terminated).
   c. IAM: create a role trusted by the account, with aoss:CreateIngestionJob/GetIngestionJob/ListIngestionJobs/CancelIngestionJob + aoss:APIAccessAll on the collection and s3:GetObject/s3:ListBucket on the bucket; CreateAccessPolicy(type='data') granting that role aoss:CreateIndex/DescribeIndex/UpdateIndex/WriteDocument on index/<coll-name>/products*; AssumeRole.
   d. As that role: CreateIngestionJob(collectionId=<coll id>, ingestionJobName=<name>, indexName='products', source={'s3': {'bucket': 'arn:aws:s3:::<bucket>', 'bucketOwnerAccountId': <account>, 'keyPrefix': 'catalog/'}}).
3. Poll GetIngestionJob(collectionId=<coll id>, ingestionJobId=<job id>) until status is terminal.
   -> observed: status 'COMPLETED' with statistics.s3 == {objectsDiscovered: 1, objectsIngested: 0, objectsFailed: 1}.
   -> expected: status 'COMPLETED' with statistics.s3 == {objectsDiscovered: 1, objectsIngested: 1, objectsFailed: 0}, and the two records readable from index 'products'.
4. Control for the root cause: PutObject a body that is a SINGLE JSON object ({"sku":"kettle-01",...}) under the same prefix and run another job — that object is counted ingested, confirming the decoder admits only one JSON value per object rather than newline-delimited JSON.
5. The same decoder serves CreateIngestionStream, so a stream fed NDJSON objects mis-accounts them the same way.
