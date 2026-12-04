Issue-Source: trace-sweep-divergence
Issue-Trace: bucket-policy-document-syntax-refusals-keep-stored-policy
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bucket-policy-document-syntax-refusals-keep-stored-policy s3-bucket-policy-missing-resource-element s3-bucket-policy-version-element-validation s3-cfoac-oac-grant-policy-document-mistakes s3-replication-and-filter-repeated-tag-key-refused s3-replication-rule-existing-object-replication-refused-at-any-status s3-replication-sse-kms-selection-status-enum-refused s3-replication-owner-override-closed-enum s3-replication-rule-status-outside-enum-refused s3-replication-time-control-status-closed-enum s3-sse-c-copy-object-rekeys-an-object-to-a-new-customer-key
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|PutBucketPolicy|4xx->2xx|$headers.content-type
Issue-Key: s3|PutBucketReplication|4xx->2xx|$headers.content-type
Issue-Key: s3|PutBucketVersioning|4xx->2xx|$headers.content-type
Issue-Key: s3|GetObject|4xx->2xx|$
Issue-Key: s3|GetObject|4xx->2xx|$headers.content-type
Issue-Key: s3|GetObject|4xx->2xx|status
Issue-Related: 20261128T022809Z-s3-bucket-policy-and-replication-documents-are-stored.md
Issue-Commit: d88637b76140a11a30662c46103715cfed992ddb

# s3 accepts policy, replication, versioning and SSE-C requests AWS refuses

> _Note: this issue was identified against the code base at commit `d88637b76140a11a30662c46103715cfed992ddb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketPolicy

## Description
4 net-new causes sharing ONE fault: a request AWS refuses is answered with success, so the guard never fires and the state change (or the object read) goes through. Three of them sit on bucket sub-resource writes and one on the SSE-C object read path. Smithy declares errors: [] on PutBucketPolicy, PutBucketReplication, PutBucketVersioning and GetObject (model_path services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json), so every code/message below is recorded behavior only; in each quoted message the sentence is the fixed text of its error class and only names/ids/limits come from the request or from emulator state.

Cause 1 of 4 — PutBucketPolicy accepts a statement that has no Principal. AWS: refuses 400 with Code 'MalformedPolicy' and Message 'Missing required field Principal' (fixed text, naming the absent field), body served as application/xml, and the previously stored policy is left untouched. Smithy: PutBucketPolicyRequest.Policy is the required httpPayload (PUT /{Bucket}?policy). Emulator: 204 No Content, empty body, no content-type, and the policy is stored. Why: a caller probing whether a generated policy is legal is told yes, then depends on a bucket policy AWS would never have accepted — a silent authorization gap that only appears against real S3. Fix: the PutBucketPolicy validation step, which must check required statement members and emit the XML error envelope before the state write.

Cause 2 of 4 — PutBucketReplication accepts an And-filter carrying a repeated Tag Key. AWS: refuses 400 with Code 'InvalidRequest' and Message 'Duplicate Tag Keys are not allowed.' (fixed text, no variable part), as application/xml, and stores nothing. Smithy: PutBucketReplicationRequest.ReplicationConfiguration is the required XML httpPayload (PUT /{Bucket}?replication). Emulator: 200 with an empty body and no content-type; the configuration is stored. Why: a replication rule with duplicate tag keys has undefined matching semantics, and the caller believes a rule S3 rejects is live. Fix: the replication-configuration validator — duplicate-key detection across the And block of each rule's Filter.

Cause 3 of 4 — PutBucketVersioning does not refuse a versioning change while a replication configuration is present on the bucket. AWS: refuses 409 with Code 'InvalidBucketState' and Message 'A replication configuration is present on this bucket, so you cannot change the versioning state. To change the versioning state, first delete the replication configuration.' (fixed text). Emulator: 200, empty body, no content-type, and the versioning state changes. Why: replication requires versioning, so the emulator lets a bucket reach a state AWS makes unreachable, and a test asserting the guard passes wrongly. Fix: the PutBucketVersioning handler must consult the bucket's replication state before applying the change.

Cause 4 of 4 — GetObject on an SSE-C object served to a request presenting the WRONG customer key returns the plaintext. AWS: an SSE-C read must present the same customer key the object was sealed with; a different key is refused 403 with Code 'AccessDenied' and Message 'Requests specifying Server Side Encryption with Customer provided keys must provide the correct secret key.' (fixed text), as application/xml. Emulator: 200 with the object body and content-type text/plain — the key is not checked on this path (the same emulator does produce that exact message on the sibling step of the fixture, so the check exists but is applied to the wrong key). Why: an object whose whole point is that only the holder of the customer key can read it is handed to a caller holding a different key — a confidentiality divergence, and after a rekeying CopyObject the emulator's notion of which key seals the object is inverted. Fix: GetObject's SSE-C branch must compare the presented x-amz-server-side-encryption-customer-key(-MD5) against the key recorded on the stored object version, and refuse otherwise.

Related open issue: 20261128T022809Z-s3-bucket-policy-and-replication-documents-are-stored.md describes the same fault family for Causes 1-3, but the replay reports these three clusters UNOWNED — its replay keys do not include the $headers.content-type member these clusters diverge on, so a fixer replaying that issue's pointer never exercises them. 20261128T022809Z-s3-server-side-encryption-key-checks-diverge-sse.md covers other SSE divergences but not the wrong-key read of Cause 4.

Traces: bucket-policy-document-syntax-refusals-keep-stored-policy#task#9 (Cause 1), s3-replication-and-filter-repeated-tag-key-refused#task#7 (Cause 2), s3-replication-owner-override-closed-enum#task#10 (Cause 3), s3-sse-c-copy-object-rekeys-an-object-to-a-new-customer-key#task#6 (Cause 4).

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout (score 97.8%, 4363 steps).
Cause 1 — representative bucket-policy-document-syntax-refusals-keep-stored-policy#task#9 (PutBucketPolicy): status expected 400, got 204; body empty_body — expected {'Error': {'Code': 'MalformedPolicy', 'Message': 'Missing required field Principal', ...}}, got {}; $headers.content-type missing (expected 'application/xml', got None). Cluster also covers bucket-policy-document-syntax-refusals-keep-stored-policy#task#10, s3-bucket-policy-missing-resource-element#task#2, s3-bucket-policy-version-element-validation#task#2, s3-cfoac-oac-grant-policy-document-mistakes#task#6 and #task#7 (6 steps).
Cause 2 — s3-replication-and-filter-repeated-tag-key-refused#task#7 (PutBucketReplication): status expected 400, got 200; expected {'Error': {'Code': 'InvalidRequest', 'Message': 'Duplicate Tag Keys are not allowed.'}}, got {}; content-type missing. Cluster also covers s3-replication-rule-existing-object-replication-refused-at-any-status#task#8 and s3-replication-sse-kms-selection-status-enum-refused#task#9.
Cause 3 — s3-replication-owner-override-closed-enum#task#10 (PutBucketVersioning): status expected 409, got 200; expected {'Error': {'Code': 'InvalidBucketState', 'Message': 'A replication configuration is present on this bucket, so you cannot change the versioning state. To change the versioning state, first delete the replication configuration.'}}, got {}; content-type missing. Cluster also covers s3-replication-rule-existing-object-replication-refused-at-any-status#task#11, s3-replication-rule-status-outside-enum-refused#task#11, s3-replication-time-control-status-closed-enum#task#10.
Cause 4 — s3-sse-c-copy-object-rekeys-an-object-to-a-new-customer-key#task#6 (GetObject): status expected 403, got 200; body type_mismatch — expected {'Error': {'Code': 'AccessDenied', 'Message': 'Requests specifying Server Side Encryption with Customer provided keys must provide the correct secret key.'}}, got the object's plaintext; $headers.content-type expected 'application/xml', got 'text/plain'.

## Steps to Reproduce
1. Replay fixture bucket-policy-document-syntax-refusals-keep-stored-policy; at step task#9 assert the Principal-less PutBucketPolicy is 400 MalformedPolicy ('Missing required field Principal') served as application/xml and that the bucket's stored policy is unchanged.
2. Replay s3-replication-and-filter-repeated-tag-key-refused; at task#7 assert PutBucketReplication with a repeated Tag Key in the And filter is 400 InvalidRequest 'Duplicate Tag Keys are not allowed.' and that GetBucketReplication still reports no configuration.
3. Replay s3-replication-owner-override-closed-enum; at task#10 assert PutBucketVersioning on a bucket that has a replication configuration is 409 InvalidBucketState with the replication-present sentence and that the versioning state did not change.
4. Replay s3-sse-c-copy-object-rekeys-an-object-to-a-new-customer-key; at task#6 assert GetObject presenting a customer key other than the one sealing the object is 403 AccessDenied with the correct-secret-key sentence and serves no object bytes (and that task#5, presenting the correct key, returns 200).
