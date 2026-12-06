Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected
Issue-Key: cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected|run#30|AssertionError|assert status == 200, f"a PUT with the encryption header answered {status}: {raw[:300]!r}"
Issue-Commit: 25f3fd226c18b3ae37675c07ae5674c8d31e47a1

# REOPENS cognito-idp__s3: the user-import PreSignedUrl still refuses the PUT it signed — a CSV upload carrying exactly x-amz-server-side-encryption: aws:kms answers 403 SignatureDoesNotMatch instead of 200

> _Note: this issue was identified against the code base at commit `25f3fd226c18b3ae37675c07ae5674c8d31e47a1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserImportJob

## Description
REOPENS 20261201T103337Z-cognito-idp-s3-the-user-import-presigned-upload.md: its fix left the call refused.

That issue is marked fixed and carried this same check's replay key; it corrected the refusal BODY on the header-less PUT (the 403 is now a well-formed S3 REST XML <Error> document, and the check's first leg now passes). The next leg of the same check is now refused: the identical PUT that DOES carry the header the URL signs is answered 403 SignatureDoesNotMatch, so no CSV can ever be uploaded and nothing after the upload is reachable.

Cause 1 of 1: the presigned import-upload endpoint refuses a PUT that carries exactly the headers its own signature names.
AWS: CreateUserImportJob returns UserImportJob.PreSignedUrl (Smithy: CreateUserImportJob -> UserImportJobType.PreSignedUrl; CreateUserImportJob input JobName/UserPoolId/CloudWatchLogsRoleArn all @required; errors InvalidParameterException 400, PreconditionNotMetException 400, NotAuthorizedException 403, ResourceNotFoundException 404). That URL is a SigV4 query-signed S3 PUT whose signed-header set includes x-amz-server-side-encryption: aws:kms (AWS documents the procedure at https://docs.aws.amazon.com/cognito/latest/developerguide/cognito-user-pools-using-import-tool.html). A PUT to that URL sending exactly the signed headers is accepted with HTTP 200 and the response reports x-amz-server-side-encryption: aws:kms together with x-amz-server-side-encryption-aws-kms-key-id naming the key; StartUserImportJob (Smithy: StartUserImportJob, JobId pattern ^import-[0-9a-zA-Z-]+$) then moves the job out of Created and the named user is imported with UserStatus RESET_REQUIRED. Only a PUT that OMITS the signed header is refused, and then with HTTP 403, Code SignatureDoesNotMatch and Message 'The request signature we calculated does not match the signature you provided. Check your key and signing method.' — that Code and Message are fixed text with no request- or state-derived parts (the envelope's AWSAccessKeyId/StringToSign/RequestId/HostId are per-request values and are not part of the requirement).
Emulator: the PUT that carries Content-Type: text/csv plus x-amz-server-side-encryption: aws:kms is refused with HTTP 403 and body <?xml version="1.0" encoding="UTF-8"?><Error><Code>SignatureDoesNotMatch</Code><Message>The request signature we calculated does not match the signature you provided. Check your key and signing method.</Message><RequestId>...</RequestId></Error>. The refusal is now correctly shaped but is served for the request AWS accepts: the endpoint's signature verification does not include the X-Amz-SignedHeaders set in the canonical request it recomputes, so supplying the signed SSE header makes the computed signature diverge instead of match. Nothing is stored, StartUserImportJob can never leave Created, and the imported-user/KMS-report legs of the check are unreachable.
Why: a client that follows AWS's documented import procedure — take PreSignedUrl verbatim and PUT the CSV with x-amz-server-side-encryption: aws:kms — can never upload a CSV. The whole user-import feature (CreateUserImportJob -> upload -> StartUserImportJob -> DescribeUserImportJob -> user in RESET_REQUIRED) is unusable, and a client cannot distinguish 'my request was wrong' from 'the service mis-verifies', because the same SignatureDoesNotMatch is served for the correct request and the incorrect one.
Fix: the SigV4 query-signature verification of the user-import presigned-upload endpoint — the header names listed in X-Amz-SignedHeaders must be folded into the canonical request and honoured, so a PUT carrying exactly those headers verifies; the upload handler must then store the object and report x-amz-server-side-encryption: aws:kms and x-amz-server-side-encryption-aws-kms-key-id on the 200.
Related, not covering: open issues 20261201T103337Z-cognito-idp-2-net-new-causes-the-user.md, 20261201T103337Z-cognito-idp-iam-logs-the-user-import-job.md and 20261201T101526Z-cognito-idp-iam-logs-the-user-import-job.md describe the same signed-header verification defect under the cognito-idp and cognito-idp__iam__logs service tokens; none carries this check's replay key, and open issue 20261128T150754Z-cognito-idp-s3-the-user-import-presigned-url.md describes two earlier forms of this check's failure (the header-less PUT answering 200). This is the surviving divergence on the cognito-idp__s3 check.
Traces: cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected.

## Evidence
Failing check cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected [mismatch]:

  File "check_cognito_idp__s3_import_csv_put_without_kms_encryption_header_rejected.py", line 206, in run
    assert status == 200, f"a PUT with the encryption header answered {status}: {raw[:300]!r}"
  AssertionError: a PUT with the encryption header answered 403: b'<?xml version="1.0" encoding="UTF-8"?>\n<Error><Code>SignatureDoesNotMatch</Code><Message>The request signature we calculated does not match the signature you provided. Check your key and signing method.</Message><RequestId>F4F02FB1877B4353</RequestId></Error>'

Expected (AWS): HTTP 200, response header x-amz-server-side-encryption: aws:kms and a present x-amz-server-side-encryption-aws-kms-key-id; then StartUserImportJob succeeds, DescribeUserImportJob settles Succeeded with ImportedUsers/SkippedUsers/FailedUsers = (1, 0, 0), and AdminGetUser reports UserStatus RESET_REQUIRED.
Actual (emulator): HTTP 403 with Code SignatureDoesNotMatch and the fixed message 'The request signature we calculated does not match the signature you provided. Check your key and signing method.' (RequestId is a per-request value, not part of the requirement). The preceding leg — the PUT that omits the header — is now refused correctly, so only the signed-header-bearing PUT diverges.

## Steps to Reproduce
1. cognito-idp: CreateUserPool, GetCSVHeader(UserPoolId), CreateUserImportJob(UserPoolId, JobName, CloudWatchLogsRoleArn = a role trusting cognito-idp.amazonaws.com). Keep UserImportJob.PreSignedUrl verbatim.
2. PUT the CSV body to that URL sending only Content-Type: text/csv (omit the signed header). Both AWS and the emulator refuse this with HTTP 403 / SignatureDoesNotMatch — this leg passes.
3. PUT the identical body to the same URL with Content-Type: text/csv AND x-amz-server-side-encryption: aws:kms. AWS answers HTTP 200 and reports x-amz-server-side-encryption: aws:kms plus x-amz-server-side-encryption-aws-kms-key-id; the emulator answers HTTP 403 SignatureDoesNotMatch.
4. StartUserImportJob(UserPoolId, JobId): on AWS the job runs and AdminGetUser shows the imported user in RESET_REQUIRED; on the emulator the job is still 'Created' with no CSV.
Replay cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected.
