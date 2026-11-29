Issue-Source: trace-sweep-divergence
Issue-Trace: opensearchserverless-cancel-ingestion-job-not-found
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: opensearchserverless-cancel-ingestion-job-not-found opensearchserverless-create-access-policy-idempotent-clienttoken
Issue-Shape-Id: com.amazonaws.opensearchserverless#OpenSearchServerless
Issue-Key: aoss|CancelIngestionJob|4xx->4xx|$.message
Issue-Key: aoss|GetIngestionJob|4xx->4xx|$.message
Issue-Key: aoss|GetAccessPolicy|2xx->4xx|$.accessPolicyDetail
Issue-Key: aoss|GetAccessPolicy|2xx->4xx|status
Issue-Key: aoss|DeleteAccessPolicy|2xx->4xx|status
Issue-Commit: 5b26baa1cd447c6bc267521e934e33d40b656505

# aoss ingestion-job not-found wording and idempotent-clientToken access policy reads diverge (4 causes)

> _Note: this issue was identified against the code base at commit `5b26baa1cd447c6bc267521e934e33d40b656505`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelIngestionJob

## Description
4 net-new causes on the AOSS refusal plane: both ingestion-job readers re-word the absent-job refusal, and an access policy created with a clientToken cannot afterwards be read or deleted. A fixer must close all four.

Cause 1 of 4: CancelIngestionJob's absent-job refusal message is re-worded.
  AWS: ResourceNotFoundException ("Thrown when accessing or deleting a resource that does not exist", modelled httpError 404, served by aoss on the wire as HTTP 400 — the recorded expected status is 400 and the emulator matches it). The recorded message is "Ingestion Job ID <ingestionJobId> is not found". Fixed text: "Ingestion Job ID " and " is not found"; the only variable part is the ingestionJobId taken verbatim from the request (the recording happens to carry nojobwiththisidexists0, which is a request value and not part of the template).
  Emulator: HTTP 400 with $.message = "Ingestion job with ID <ingestionJobId> is not found" — "Ingestion job with ID" instead of AWS's "Ingestion Job ID".
  Why: a client or operator matching the refusal text (log triage, retry classification, test assertions on the service's documented wording) does not match AWS's sentence, and the wording difference is the only signal distinguishing this refusal from a malformed-id ValidationException in the same body shape.
  Fix: the shared message helper state::ingestion_job_not_found_message in services/service-com-amazonaws-opensearchserverless-opensearchserverless/src/state.rs, which both ingestion-job handlers call (see src/ops/get_ingestion_job.rs around line 170).
  Traces: opensearchserverless-cancel-ingestion-job-not-found#task#6.

Cause 2 of 4: GetIngestionJob's absent-job refusal message is re-worded identically.
  AWS: same ResourceNotFoundException and the same recorded sentence "Ingestion Job ID <ingestionJobId> is not found", served with HTTP 400.
  Emulator: HTTP 400 with $.message = "Ingestion job with ID <ingestionJobId> is not found".
  Why: same as cause 1 — the read path is where a poller discovers a job id is gone, so the mis-worded sentence is the one clients see most.
  Fix: same shared helper; it is listed as its own cause because GetIngestionJob is a separate handler and its own replay step must be re-run to confirm the fix.
  Traces: opensearchserverless-cancel-ingestion-job-not-found#task#7.

Cause 3 of 4: GetAccessPolicy cannot read the access policy the fixture's idempotent-clientToken CreateAccessPolicy accepted.
  AWS: GetAccessPolicy(type=data, name=<policy name>) answers HTTP 200 with accessPolicyDetail carrying type, name, policyVersion, description, the parsed policy document, createdDate and lastModifiedDate (Smithy: GetAccessPolicy -> AccessPolicyDetail; errors ResourceNotFoundException/ValidationException). The recording answers 200 with the policy created earlier in the same fixture (description "idempotent clientToken probe", a single data statement granting aoss:DescribeCollectionItems on collection/*).
  Emulator: answers HTTP 400 with no accessPolicyDetail at all, i.e. the policy the preceding CreateAccessPolicy steps reported as created is not resolvable by (type, name) afterwards.
  Why: the whole point of an @idempotencyToken create is that the retried create and the subsequent read agree; here a client that creates a data access policy with a clientToken, gets 200 back, and then reads it is refused, so the policy is unusable and unmanageable even though the service reported it created.
  Fix: the access-policy store in services/service-com-amazonaws-opensearchserverless-opensearchserverless/src/state.rs together with the clientToken replay path in src/ops/create_access_policy.rs (the replay branch renders a detail from replayed_access_policy and the create branch inserts under (type, name) + remember_token) — the record a tokened create reports must be the record a later lookup finds. Hypothesis: the tokened create path answers from the token index without leaving the record under its (type, name) key, so src/ops/get_access_policy.rs takes its ResourceNotFoundException branch.
  Traces: opensearchserverless-create-access-policy-idempotent-clienttoken#task#4.

Cause 4 of 4: DeleteAccessPolicy cannot delete that same access policy.
  AWS: DeleteAccessPolicy(type=data, name=<policy name>) on an existing policy answers HTTP 200 with an empty body (Smithy: DeleteAccessPolicyResponse has no members; errors ConflictException/ResourceNotFoundException/ValidationException).
  Emulator: answers HTTP 400 instead of 200, so the teardown of the fixture cannot remove the policy.
  Why: the resource leaks — a client that created the policy can neither read it (cause 3) nor delete it, and a later create of the same name is then liable to be refused ConflictException by a record no API call can address.
  Fix: same store/lookup seam as cause 3, in src/ops/delete_access_policy.rs plus the access-policy key resolution in src/state.rs.
  Traces: opensearchserverless-create-access-policy-idempotent-clienttoken#teardown#5.

Related already-filed issues (none owns these steps): 20261127T161519Z-aoss-ingestion-job-plane-unimplemented-listingestionjobs-cancelingestionjob-and.md and 20261128T021332Z-opensearchserverless-2-net-new-causes-createingestionjob-is-unimplemented.md cover the ingestion-job plane answering 501, not its refusal wording now that it answers; 20261114T150008Z-aoss-6-net-new-wire-causes-collection-group.md is marked fixed and also described an idempotent-clientToken access policy that could not be read or deleted, so causes 3-4 are a regression of that fix.

## Evidence
Replay of trace set simparity-wire-aws-v1 (aoss):

1) CancelIngestionJob — expected HTTP 400, got HTTP 400, message diverges:
   $.message: value_mismatch (expected 'Ingestion Job ID nojobwiththisidexists0 is not found', got 'Ingestion job with ID nojobwiththisidexists0 is not found')
   fixture opensearchserverless-cancel-ingestion-job-not-found step task#6.

2) GetIngestionJob — expected HTTP 400, got HTTP 400, message diverges:
   $.message: value_mismatch (expected 'Ingestion Job ID nojobwiththisidexists0 is not found', got 'Ingestion job with ID nojobwiththisidexists0 is not found')
   fixture opensearchserverless-cancel-ingestion-job-not-found step task#7.

3) GetAccessPolicy — expected HTTP 200, got HTTP 400:
   status: expected 200, got 400
   $.accessPolicyDetail: missing (expected the created policy detail: type 'data', name '<policy name>', description 'idempotent clientToken probe', policy [{'Rules':[{'Resource':['collection/*'],'Permission':['aoss:DescribeCollectionItems'],'ResourceType':'collection'}],'Principal':['arn:aws:iam::<account>:root']}], policyVersion, createdDate, lastModifiedDate; got None)
   fixture opensearchserverless-create-access-policy-idempotent-clienttoken step task#4.

4) DeleteAccessPolicy — expected HTTP 200 (empty body), got HTTP 400:
   status: expected 200, got 400
   fixture opensearchserverless-create-access-policy-idempotent-clienttoken step teardown#5.

Model evidence: smithy_query(query="operation", operation="CancelIngestionJob,GetIngestionJob,GetAccessPolicy,DeleteAccessPolicy") — all four model ResourceNotFoundException; GetAccessPolicy returns AccessPolicyDetail and DeleteAccessPolicy returns an empty output. Handler evidence: src/ops/get_ingestion_job.rs:170 calls the shared ingestion_job_not_found_message; src/ops/create_access_policy.rs:243-322 holds the clientToken replay/insert path; src/ops/get_access_policy.rs:182-197 is the lookup that misses.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Causes 1-2: in fixture opensearchserverless-cancel-ingestion-job-not-found, call CancelIngestionJob (step task#6) and GetIngestionJob (step task#7) for an ingestionJobId that exists on no collection; both answer 400 with 'Ingestion job with ID <id> is not found' instead of AWS's 'Ingestion Job ID <id> is not found'.
3. Causes 3-4: in fixture opensearchserverless-create-access-policy-idempotent-clienttoken, run the CreateAccessPolicy steps that pass a clientToken (type=data, description 'idempotent clientToken probe'), then GetAccessPolicy for the same (type, name) at step task#4 — 400 instead of 200 — and DeleteAccessPolicy for it at step teardown#5 — 400 instead of 200.
4. Re-replay both fixtures after the fix: the two ingestion-job steps must carry AWS's sentence, and the access-policy read and delete must both answer 200.
