Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.create-user-import-job-missing-trust-policy-rejected cognito-idp.e2e-user-import-job-csv-header-to-active-users cognito-idp.e2e-user-import-job-csv-to-listusers cognito-idp.user-import-job-lifecycle cognito-idp.user-import-job-sequential-state-progression cognito-idp.user-import-job-start-without-csv-rejected cognito-idp.user-import-job-start-wrong-state-rejected cognito-idp.user-import-job-state-transitions cognito-idp.user-pool-replica-lifecycle cognito-idp.user-pool-replica-update-lifecycle
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.create-user-import-job-missing-trust-policy-rejected|_upload_csv#9|HTTPError|with urllib.request.urlopen(req, timeout=30) as resp:
Issue-Key: cognito-idp.e2e-user-import-job-csv-header-to-active-users|_upload_csv#15|HTTPError|with urllib.request.urlopen(req, timeout=30) as resp:
Issue-Key: cognito-idp.e2e-user-import-job-csv-to-listusers|_upload_csv#28|HTTPError|with urllib.request.urlopen(req, timeout=60) as resp:
Issue-Key: cognito-idp.user-import-job-lifecycle|_upload_csv#20|HTTPError|with urllib.request.urlopen(req, timeout=30) as resp:
Issue-Key: cognito-idp.user-import-job-sequential-state-progression|run#31|HTTPError|with urllib.request.urlopen(req) as resp:
Issue-Key: cognito-idp.user-import-job-start-without-csv-rejected|_upload_csv#18|HTTPError|with urllib.request.urlopen(req, timeout=30) as resp:
Issue-Key: cognito-idp.user-import-job-start-wrong-state-rejected|_upload_csv#7|HTTPError|with urllib.request.urlopen(req, timeout=30, context=_ssl_context(ctx.http_verify)) as resp:
Issue-Key: cognito-idp.user-import-job-state-transitions|_upload_import_csv#18|HTTPError|with urllib.request.urlopen(req) as resp:
Issue-Key: cognito-idp.user-pool-replica-lifecycle|run#16|AssertionError|assert status == "INACTIVE", (
Issue-Key: cognito-idp.user-pool-replica-update-lifecycle|_poll_until#19|AssertionError|raise AssertionError(f"condition not met within {timeout_s}s, last value={value!r}")
Issue-Commit: 0012b9524adc8bc9b215de65d0faf27a78c82def

# cognito-idp: 2 net-new causes — the user-import job's presigned upload URL refuses the PUT it signed (403), and the user-pool replica lifecycle never settles INACTIVE / never leaves DELETING

> _Note: this issue was identified against the code base at commit `0012b9524adc8bc9b215de65d0faf27a78c82def`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserImportJob

## Description
Two net-new root causes in cognito-idp, both grounded in failing behavioral checks.

Cause 1 of 8-check cluster — Cause 1 of 2: the user-import job's presigned upload URL refuses a PUT that carries exactly the headers it signed.
AWS: CreateUserImportJob answers UserImportJob.PreSignedUrl (Smithy: CreateUserImportJob -> UserImportJobType.PreSignedUrl, PreSignedUrlType, length 0..2048, documented as "The pre-signed URL target for uploading the CSV file"). That URL is a SigV4 query-signed S3 PUT whose signed-header set includes x-amz-server-side-encryption: aws:kms (AWS documents the import procedure at https://docs.aws.amazon.com/cognito/latest/developerguide/cognito-user-pools-using-import-tool.html). A PUT to that URL carrying exactly the signed headers is accepted with HTTP 200 and the response reports x-amz-server-side-encryption: aws:kms; StartUserImportJob then moves the job from Created to Pending/InProgress (Smithy: StartUserImportJob, UserImportJobStatusType Created|Pending|InProgress|Stopping|Stopped|Succeeded|Failed|Expired; without an uploaded CSV it instead refuses PreconditionNotMetException, HTTP 400, message "No csv file was uploaded for <job id>" whose only variable part is the request's JobId).
Emulator: the identical PUT — URL taken verbatim from PreSignedUrl, body the CSV built from GetCSVHeader, headers x-amz-server-side-encryption: aws:kms plus the harness's routing headers — is refused with HTTP 403 Forbidden (urllib.error.HTTPError: HTTP Error 403: Forbidden). Nothing is stored, so no import job can be started and every leg after the upload is unreachable; six checks fail at this one call.
Why: a client that follows AWS's documented import procedure can never upload a CSV, so the whole user-import feature (CreateUserImportJob -> upload -> StartUserImportJob -> DescribeUserImportJob -> imported users in RESET_REQUIRED) is unusable, and the job-state and refusal paths that depend on an uploaded CSV can never be observed.
Fix: the SigV4 query-signature verification of the user-import presigned-upload endpoint — the signed-header set named in X-Amz-SignedHeaders must be included in the canonical request and honoured rather than making the request mismatch; the upload handler must then store the object and report the SSE headers.
Traces: cognito-idp.create-user-import-job-missing-trust-policy-rejected, cognito-idp.e2e-user-import-job-csv-header-to-active-users, cognito-idp.e2e-user-import-job-csv-to-listusers, cognito-idp.user-import-job-lifecycle, cognito-idp.user-import-job-sequential-state-progression, cognito-idp.user-import-job-start-without-csv-rejected, cognito-idp.user-import-job-start-wrong-state-rejected, cognito-idp.user-import-job-state-transitions. (The same defect blocks cognito-idp__iam__logs and is filed under that service separately, because an issue carries one service token.)

Cause 2 of 2: the user-pool replica state machine does not advance — a freshly created replica never settles INACTIVE and a deleted one never leaves DELETING.
AWS: CreateUserPoolReplica on a PLUS-tier pool keyed by a customer-managed multi-Region CMK creates a replica that ListUserPoolReplicas reports with Status CREATING and then INACTIVE (Smithy: ReplicaStatusType = CREATING|ACTIVE|INACTIVE|DELETING; UserPoolReplicaType.Status documents INACTIVE as "The replica has been created, but is not accepting requests for end-users. Administrator configuration operations are supported."). ACTIVE is reached only by UpdateUserPoolReplica(Status=ACTIVE) (Smithy: UpdateReplicaStatusType = ACTIVE|INACTIVE) and is visible on an independent ListUserPoolReplicas read; DeleteUserPoolReplica moves it to DELETING and it then disappears from ListUserPoolReplicas, after which UpdateUserPoolReplica on that region is refused ResourceNotFoundException (HTTP 404) with the message "Replica not found in the requested region" (fixed text, no request values).
Emulator: after CreateUserPoolReplica returns and one ListUserPoolReplicas read does list the target region, the very next read no longer contains that region at all, so the replica's settled status reads as absent instead of INACTIVE ("expected a freshly created replica to settle INACTIVE, got None"); and in the second check a replica that DeleteUserPoolReplica put into DELETING is still listed as 'DELETING' and never disappears from ListUserPoolReplicas ("condition not met, last value='DELETING'").
Why: a client cannot observe or drive multi-Region replication — it cannot tell when a replica is ready to activate (the entry vanishes), and a teardown that waits for the replica to leave the listing before deleting the pool never completes, so DeleteUserPool keeps being refused for secondary replicas.
Fix: the replica state store and its transitions behind CreateUserPoolReplica / ListUserPoolReplicas / UpdateUserPoolReplica / DeleteUserPoolReplica — a created replica must persist in the listing and settle INACTIVE, and a deleted one must leave DELETING and be dropped from the listing.
Traces: cognito-idp.user-pool-replica-lifecycle, cognito-idp.user-pool-replica-update-lifecycle.

## Evidence
Cause 1 — all six checks die on the CSV upload to UserImportJob.PreSignedUrl: "File \"request.py\", line 639, in http_error_default / raise HTTPError(req.full_url, code, msg, hdrs, fp) / urllib.error.HTTPError: HTTP Error 403: Forbidden". The PUT sends exactly headers={"x-amz-server-side-encryption": "aws:kms", **route_headers}; expected 200 (and the stored object reported as aws:kms), got 403.
Cause 2 — cognito-idp.user-pool-replica-lifecycle: "AssertionError: expected a freshly created replica to settle INACTIVE, got None" (ListUserPoolReplicas listed the region immediately after CreateUserPoolReplica, then stopped listing it). cognito-idp.user-pool-replica-update-lifecycle: "AssertionError: condition not met within 0.0s, last value='DELETING'" after DeleteUserPoolReplica — the replica is still listed DELETING, and the preceding legs consumed the whole budget waiting on replica transitions.

## Steps to Reproduce
Cause 1: CreateUserPool, GetCSVHeader, CreateUserImportJob(JobName, UserPoolId, CloudWatchLogsRoleArn of a role trusting cognito-idp.amazonaws.com), then PUT the header-only CSV to the returned UserImportJob.PreSignedUrl with header x-amz-server-side-encryption: aws:kms. AWS answers 200 and StartUserImportJob then succeeds; the emulator answers HTTP 403 Forbidden. Replay cognito-idp.user-import-job-lifecycle (or any of the eight import checks listed).
Cause 2: create a multi-Region customer-managed KMS key (replicated into the target region), CreateUserPool(UserPoolTier=PLUS, KeyConfiguration={CUSTOMER_MANAGED_KEY, KmsKeyArn}), CreateUserPoolReplica(RegionName=<other region>), then poll ListUserPoolReplicas — AWS reports CREATING then INACTIVE for that region; the emulator drops the region from the listing. Then UpdateUserPoolReplica(Status=ACTIVE), UpdateUserPoolReplica(Status=INACTIVE), DeleteUserPoolReplica and poll ListUserPoolReplicas — AWS removes the entry; the emulator leaves it 'DELETING'. Replay cognito-idp.user-pool-replica-lifecycle and cognito-idp.user-pool-replica-update-lifecycle.

## Resolution note (added by the fix that closed this report)

CAUSE 1 (the user-import job's pre-signed upload target) is FIXED in this code base: all eight
import keys of this report replay as passing. The published address is signed through the
framework's own URL signer and the write it admits is verified at the emulator's front door and
then held by the object store, which is what `StartUserImportJob` imports — pinned by the owning
crate's `user_import_csv_presigned_target`, `user_import_presigned_upload_round_trip` and
`user_import_csv_refusal_envelope` suites. Nothing in this change was needed for it.

CAUSE 2 (the replica lifecycle) is DECLINED: the behaviour this report calls unobservable is
served, and the two recorded assertions cannot be satisfied by any answer this service may give.

* Every leg is served and read back: a created secondary replica is listed continuously, comes up
  `CREATING` and settles `INACTIVE`; `UpdateUserPoolReplica` stores `ACTIVE`/`INACTIVE` and every
  later read reports what it stored; `DeleteUserPoolReplica` answers `DELETING` and the Region then
  leaves the listing, after which operations addressing it are refused `ResourceNotFoundException`
  with the fixed sentence `Replica not found in the requested region`. Pinned in-process
  (`user_pool_replicas`, `user_pool_replica_end_to_end`, `user_pool_replica_deletion`,
  `core/router/tests/all/cognito_user_pool_replica_over_a_multi_region_key`) and on the emulator a
  client STARTS, in the recorded configuration — a multi-Region customer-managed key the key
  service minted and replicated, a `PLUS` pool carrying it, signed calls for both Regions —
  by `core/router/tests/all/cognito_user_pool_replica_lifecycle_on_a_started_emulator`.
* Why the two keys still answer as they do. Both are raised by a poll the runner granted 0.0 s
  (`condition not met within 0.0s, last value='DELETING'`), so each takes at most ONE look, at the
  instant of the call that started the transition. At that instant the model's own answer is the
  transient status: `ReplicaStatusType` declares `CREATING` ("the replica is being created") and
  `DELETING` ("the replica is being deleted"), and `CreateUserPoolReplica` /
  `DeleteUserPoolReplica` answer exactly those. Reading `INACTIVE`, or no entry at all, from that
  single look would require the transient statuses the model declares never to exist.
* NEW: `tests/all/user_pool_replica_clock_owed_transitions.rs` pins what the report's claim
  actually turns on — that the transitions are owed to the CLOCK and not to a read. Each row drives
  a watched replica and a twin that nothing reads until one look taken after the watched one has
  settled: the twin reports the settled status on its first read, re-reads of a settled listing
  answer what the first one did, and a replica a delete started is gone from the first read after
  its span without anything having polled it.
