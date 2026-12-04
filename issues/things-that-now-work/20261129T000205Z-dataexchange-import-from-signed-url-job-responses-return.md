Issue-Source: trace-sweep-divergence
Issue-Trace: start-job-job-id-pattern-validation
Issue-Step: setup#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: start-job-job-id-pattern-validation
Issue-Shape-Id: com.amazonaws.dataexchange#DataExchange
Issue-Key: dataexchange|CreateJob|2xx->2xx|$.Details.ImportAssetFromSignedUrl.SignedUrl
Issue-Key: dataexchange|GetJob|2xx->2xx|$.Details.ImportAssetFromSignedUrl.SignedUrl
Issue-Commit: 7e1fe40398b551e143940f3bb8e46c9205199f35

# DataExchange import-from-signed-url job responses return a non-presigned asset URL

> _Note: this issue was identified against the code base at commit `7e1fe40398b551e143940f3bb8e46c9205199f35`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateJob

## Description
Two causes, one root fault: every DataExchange response that carries ResponseDetails.ImportAssetFromSignedUrl.SignedUrl serves a plain, unsigned service-local URL instead of a presigned object-upload URL, so the value fails the fixture's shape assertion on both the create and the read path.

Cause 1 of 2 — CreateJob (fixture start-job-job-id-pattern-validation, step setup#3): the 201 response's $.Details.ImportAssetFromSignedUrl.SignedUrl is not a presigned URL.
Cause 2 of 2 — GetJob (fixture start-job-job-id-pattern-validation, step task#8): reading the same job back, the 200 response's $.Details.ImportAssetFromSignedUrl.SignedUrl is likewise not a presigned URL — the same stored/derived value is echoed, confirming the fault is in how the value is minted or stored, not in one serializer.

AWS: Smithy (services/service-com-amazonaws-dataexchange-dataexchange) models CreateJob as POST /v1/jobs (code 201) and GetJob as GET /v1/jobs/{JobId} (code 200), both returning Details: ResponseDetails. ImportAssetFromSignedUrlResponseDetails declares AssetName, DataSetId, RevisionId (all @required), Md5Hash, SignedUrl: __string documented only as "The signed URL", and SignedUrlExpiresAt documented as "The time and date at which the signed URL expires, in ISO 8601 format". The model imposes no pattern on SignedUrl, so its form is recorded behavior only: the recording asserts SignedUrl by SHAPE (the fixture's expected value is the marker '<shaped-not-asserted>', i.e. the literal is deliberately not compared), and AWS's recorded value is a SigV4 query-presigned object-upload URL — an https URL to an S3-style object endpoint whose query string carries the presigning parameters (X-Amz-Algorithm=AWS4-HMAC-SHA256, X-Amz-Credential, X-Amz-Date, X-Amz-Expires, X-Amz-SignedHeaders, X-Amz-Signature), paired with SignedUrlExpiresAt. The host, bucket, key, expiry and signature are per-run values and are NOT requirements; the presigned FORM — an absolute https URL bearing a complete SigV4 query-string signature that a plain HTTP PUT can upload the asset to without any AWS credentials — is the requirement.
Emulator: both responses carry a bare service-local job path with no query string at all, of the form https://<emulator host:port>/v1/jobs/<jobId>/asset (replay detail: value_mismatch, expected '<shaped-not-asserted>', got 'https://127.0.0.1:39279/v1/jobs/14233b58bc111ce7e18e5fac79346623/asset'). Neither the host/port nor the job id in that sample is the complaint — they differ per run; the defect is that the value carries none of the presigning query parameters and is therefore not a signed URL in any sense.
Why: a client relying on AWS's behavior treats SignedUrl as a self-authorizing upload target: it PUTs the asset bytes straight at the URL with no credentials and no signing of its own, and it may validate or inspect the signature/expiry (or compare against SignedUrlExpiresAt) before using it. Against the emulator the handed-out URL is unsigned, so credential-free upload tooling that expects to find and honour the SigV4 query parameters has nothing to work with, any client that parses the query string for X-Amz-Expires/X-Amz-Signature fails, and the import flow silently diverges from the documented "upload to the signed URL" contract.
Fix: DataExchange's CreateJob handler/state for Type=IMPORT_ASSET_FROM_SIGNED_URL — the component that mints the asset upload target and stores it on the job must produce a query-presigned URL (SigV4 query parameters, matching expiry recorded in SignedUrlExpiresAt) rather than a raw job-asset path, and GetJob's response serializer must echo that same minted value. The surrounding job fields (Id, State, Type, timestamps) are not implicated.
Traces: start-job-job-id-pattern-validation#setup#3 (CreateJob, representative), start-job-job-id-pattern-validation#task#8 (GetJob).

## Evidence
Cause 1 — fixture start-job-job-id-pattern-validation, step setup#3, CreateJob, verdict mismatch. Expected status 201, actual 201 (status correct). $.Details.ImportAssetFromSignedUrl.SignedUrl: value_mismatch — expected '<shaped-not-asserted>' (shape-asserted, literal deliberately not compared), got 'https://127.0.0.1:39279/v1/jobs/14233b58bc111ce7e18e5fac79346623/asset'.
Cause 2 — fixture start-job-job-id-pattern-validation, step task#8, GetJob, verdict mismatch. Expected status 200, actual 200 (status correct). Same member, same unsigned value echoed back.
Smithy: ImportAssetFromSignedUrlResponseDetails.SignedUrl -> __string, doc 'The signed URL'; SignedUrlExpiresAt -> Timestamp (date-time), doc 'The time and date at which the signed URL expires, in ISO 8601 format'. No pattern is modeled, so the presigned form is taken from the recording, not invented.
The emulator's value has NO query string: none of X-Amz-Algorithm, X-Amz-Credential, X-Amz-Date, X-Amz-Expires, X-Amz-SignedHeaders, X-Amz-Signature is present. Host, port and job id in the sample are per-run values and are not part of the requirement.

## Steps to Reproduce
1. git_clone the repo and boot the emulator built from it.
2. Replay fixture start-job-job-id-pattern-validation (replay_wire_corpus); inspect step setup#3 (CreateJob) and step task#8 (GetJob).
3. Equivalently by hand: create a data set with AssetType=S3_SNAPSHOT and a revision, then POST /v1/jobs with Type=IMPORT_ASSET_FROM_SIGNED_URL and Details.ImportAssetFromSignedUrl={AssetName, DataSetId, RevisionId, Md5Hash}.
4. Read Details.ImportAssetFromSignedUrl.SignedUrl from the 201 response, then GET /v1/jobs/{JobId} and read it again.
5. Observe in both responses an unsigned 'https://<host>/v1/jobs/<JobId>/asset' with no query string, instead of a SigV4 query-presigned object-upload URL carrying X-Amz-Algorithm/X-Amz-Credential/X-Amz-Date/X-Amz-Expires/X-Amz-SignedHeaders/X-Amz-Signature.
6. Re-replay start-job-job-id-pattern-validation steps setup#3 AND task#8 to confirm a fix — both causes must be closed.
