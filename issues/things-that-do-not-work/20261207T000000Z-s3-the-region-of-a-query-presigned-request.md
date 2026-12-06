Issue-Source: fixer-observation
Issue-Severity: MEDIUM
Issue-Shape-Id: com.amazonaws.s3#AmazonS3

# s3 the Region a QUERY-PRESIGNED request was signed for is read as the default, so every per-Region resolution a presigned write makes reaches the wrong Region

## Operation
PutObject (and every other operation reached by a pre-signed URL)

## Description
Cause 1 of 1: the Region a request was signed for is read only from an `Authorization`
header, so a SigV4 QUERY-PRESIGNED request — which carries its credential scope in
`X-Amz-Credential` and no `Authorization` header at all — is read as having been signed for
the default Region, whatever Region its own scope names.

AWS: a request's credential scope is `<access key id>/<date>/<region>/<service>/aws4_request`
and it travels in the `Authorization` header of a header-signed request and in the
`X-Amz-Credential` query parameter of a query-signed (pre-signed) one (AWS Signature Version
4, *Authenticating requests: using query parameters*). The Region that scope names is the
Region the request was made in, so every per-Region resolution the service makes for it — the
Region of the AWS KMS key an SSE-KMS write is encrypted under among them — is made in that
Region. A pre-signed `PUT` signed for `eu-west-3` is a `eu-west-3` request.

Emulator: `services/service-com-amazonaws-s3-amazons3/src/state/refusals.rs:1165`
(`request_region`) asks `::emulator_server::sigv4_credential_scope(&parts.headers)`, which
reads the `Authorization` header and nothing else, and falls back to `DEFAULT_BUCKET_REGION`
for everything else. A pre-signed request therefore always reads as the default Region. The
visible consequence: a `PUT` to a pre-signed address signed for `eu-west-3` that asks for
`x-amz-server-side-encryption: aws:kms` is answered
`x-amz-server-side-encryption-aws-kms-key-id: arn:aws:kms:us-east-1:<account>:key/<id>` — the
managed key of the default Region — instead of a key of `eu-west-3`. The same misreading
reaches every other caller of `request_region` (the endpoint Region a create or a list is
judged against, the Region a replication role and a metadata-annotation role are assumed in,
and the Region a management or data event records) whenever the request is pre-signed rather
than header-signed.

Why: a client that follows a pre-signed URL a service handed it (an upload or download
address) is making a request in the Region that URL was signed for, and the resources the
service resolves for it have to be that Region's. A key of another Region reported back on a
write is a value no later reader of that object can resolve as its own, and the account's
Region-scoped resources are reached in the wrong Region for every presigned caller.

Fix: `request_region` must read the credential scope wherever it travelled — this crate
already has a reader for both presentations
(`src/service/sigv4.rs::credential_scope`, which hands the query's `X-Amz-Credential` to the
same one scope parser) — so the one reading of a request's Region covers a presigned request
as well, with the default Region kept only for a request that presents no parseable scope at
all.

Observed while fixing
`issues/things-that-now-work/20261202T233823Z-cognito-idp-s3-reopens-cognito-idp-s3-the-user-import-presignedurl.md`,
whose suite
(`services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/tests/all/user_import_presigned_upload_signed_headers.rs`)
drives a pre-signed import upload in two Regions and therefore asserts the FORM of the
reported key rather than its Region until this is fixed.
