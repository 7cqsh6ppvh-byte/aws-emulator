Issue-Severity: HIGH
Issue-Commit: 90befd928d0e6a7cd2f97c4801305c46462a52dc

# cognito-idp__iam__logs: the user-import job's PreSignedUrl refuses its CSV upload with HTTP 403, so no import job can ever be started, logged or re-started

> _Note: this issue was identified against the code base at commit `90befd928d0e6a7cd2f97c4801305c46462a52dc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserImportJob

## Description
ONE root cause, grounded in 2 failing checks (Cause 1 of 1).

NOTE ON PRIOR FILINGS. Neither check id is marked OWNED or ALREADY FILED by the replay report, so they are filed here. Two OPEN issues are adjacent and are named so a fixer can land them together, but neither covers this cause or carries these replay keys: 20261127T155721Z-cognito-idp-iam-logs-cognito-idp-a-user-import-job-never-reaches.md reports that a job 'never reaches a terminal state' with no per-line results in CloudWatch Logs — a defect DOWNSTREAM of the upload, which cannot even be reached now because the upload itself is refused; and 20261128T150754Z-cognito-idp-s3-the-user-import-presigned-url.md reports that the presigned URL 'ignores its signed SSE header', i.e. an upload that is ACCEPTED and mis-honoured, which is a different observation from the outright 403 seen here. This is deliberately NOT written as a REOPENS of either: both are still OPEN, so neither has a landed fix to reopen.

Cause 1 of 1: the pre-signed URL that CreateUserImportJob publishes in UserImportJob.PreSignedUrl is not accepted for the upload it exists for. A plain HTTP PUT of the CSV body to that exact URL, carrying the header x-amz-server-side-encryption: aws:kms that the URL is signed for, is refused with HTTP 403 Forbidden. Everything the import feature does is downstream of that one PUT, so nothing after it is observable: StartUserImportJob has no CSV to read, DescribeUserImportJob never reports a Succeeded job with ImportedUsers/FailedUsers/SkippedUsers counts, no per-line result record is delivered to the job's CloudWatch Logs stream <JobId>/<JobName> under the CloudWatchLogsRoleArn, no imported user can be read back with AdminGetUser, and a finished job can never be re-started so its refusal cannot be observed either.
Failing checks for this cause: cognito-idp__iam__logs.restart-of-finished-import-job-rejected-and-logs-nothing-more and cognito-idp__iam__logs.user-import-job-role-delivers-per-line-results-to-logs. Both fail at the identical statement — `urllib.request.urlopen(PUT <PreSignedUrl>)` — with `urllib.error.HTTPError: HTTP Error 403: Forbidden`.

AWS: Smithy (cognito-identity-provider, services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json). CreateUserImportJob takes required JobName (@length 1..128, @pattern ^[\w\s+=,.@-]+$), UserPoolId (@pattern ^[\w-]+_[0-9a-zA-Z]+$) and CloudWatchLogsRoleArn, and returns UserImportJobType, whose PreSignedUrl member is documented exactly as 'The pre-signed URL target for uploading the CSV file.' GetCSVHeader returns the CSVHeader column list the uploaded CSV must use. StartUserImportJob (JobId @pattern ^import-[0-9a-zA-Z-]+$) then runs the job, and DescribeUserImportJob reports its Status and its ImportedUsers/FailedUsers/SkippedUsers counts. Neither operation models the upload itself, so the upload is recorded behaviour only: a PUT of the CSV bytes to the URL as returned — with the x-amz-server-side-encryption: aws:kms header the URL is signed with, and no SigV4 credentials of the caller's own, because the signature is already in the URL — answers HTTP 200 and nothing else; the modelled refusal codes on this path (InvalidParameterException, NotAuthorizedException, ResourceNotFoundException, PreconditionNotMetException) all belong to the Cognito API calls, not to the upload.
Emulator: the PUT to the URL the emulator itself just minted answers HTTP 403 Forbidden — a refusal of the emulator's own pre-signed URL, not of a caller-signed request. The body carries no AWS error code the checks could read; the client sees only the status line, surfaced as `urllib.error.HTTPError: HTTP Error 403: Forbidden`. Hypothesis: the signature or expiry the emulator embeds in PreSignedUrl is not the one its upload endpoint verifies, or the signed x-amz-server-side-encryption header is not part of what it verifies, so the URL it publishes can never be redeemed; the replay output shows only the status, so which of those is not attributable from this run.
Why: Cognito's bulk user import is completely unusable. The pre-signed URL is the ONLY documented way to supply the CSV — there is no API member that takes the rows — so a 403 on that PUT blocks the whole feature: no users can be imported, the CloudWatchLogsRoleArn log-delivery contract (one result line per CSV row in the stream named <JobId>/<JobName>) can never be exercised, and the refusal AWS gives for re-starting an already-finished job is unreachable. A client that follows the documented sequence gets an opaque 403 from a URL the service handed it, with no error code to act on, and cannot tell whether its credentials, its headers or the URL itself is at fault.
Fix: the cognito-identity-provider service crate's user-import-job path — the minting of UserImportJob.PreSignedUrl in the CreateUserImportJob handler and the upload endpoint that URL addresses must agree on what is signed and verified (including the x-amz-server-side-encryption: aws:kms header the URL is signed for), so that a PUT of the CSV bytes to the URL exactly as published answers HTTP 200 and the bytes become the job's input for StartUserImportJob.
Traces: cognito-idp__iam__logs.restart-of-finished-import-job-rejected-and-logs-nothing-more and cognito-idp__iam__logs.user-import-job-role-delivers-per-line-results-to-logs, both 'urllib.error.HTTPError: HTTP Error 403: Forbidden' raised at the PUT to PreSignedUrl. Code: services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/src/state.rs (user-import-job state, including the published PreSignedUrl) and the same crate's ops handler for CreateUserImportJob/StartUserImportJob.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 1025/1300 passed (78.8%), 206 mismatched, 69 errored, 0 skipped, 0 unloadable; bootstrap_signal false. Service heading cognito-idp__iam__logs: both of its failing checks are listed below, and neither is marked OWNED or ALREADY FILED.

### cognito-idp__iam__logs
[error] cognito-idp__iam__logs.restart-of-finished-import-job-rejected-and-logs-nothing-more
  File "request.py", line 492, in _call_chain
    result = func(*args)
  File "request.py", line 639, in http_error_default
    raise HTTPError(req.full_url, code, msg, hdrs, fp)
  urllib.error.HTTPError: HTTP Error 403: Forbidden

[error] cognito-idp__iam__logs.user-import-job-role-delivers-per-line-results-to-logs
  File "request.py", line 492, in _call_chain
    result = func(*args)
  File "request.py", line 639, in http_error_default
    raise HTTPError(req.full_url, code, msg, hdrs, fp)
  urllib.error.HTTPError: HTTP Error 403: Forbidden

The failing statement is identical in both checks:
    url, route = ctx.endpoint_route(job["PreSignedUrl"])
    request = urllib.request.Request(url, data=_csv(header, rows), method="PUT",
                                     headers={"x-amz-server-side-encryption": "aws:kms", **route})
    with urllib.request.urlopen(request, timeout=60) as resp:
        assert resp.status == 200, f"the CSV upload to the job's pre-signed URL answered {resp.status}"
The assertion on resp.status is never reached: urlopen raises on the 403 first.

Expected (AWS): CreateUserImportJob(UserPoolId, JobName, CloudWatchLogsRoleArn) returns a UserImportJob echoing the CloudWatchLogsRoleArn and carrying PreSignedUrl, 'the pre-signed URL target for uploading the CSV file'. A PUT of a CSV whose columns are GetCSVHeader's CSVHeader (minus password_hash when the job declares no PasswordHashingAlgorithm) to that URL, with the x-amz-server-side-encryption: aws:kms header the URL is signed for and no caller SigV4 of its own, answers HTTP 200. StartUserImportJob then runs it; DescribeUserImportJob settles on Status 'Succeeded' with the row counts (ImportedUsers/FailedUsers/SkippedUsers), one result line per CSV row reaches the log stream <JobId>/<JobName>, each imported user is readable with AdminGetUser, and a second StartUserImportJob on the finished job is refused.
Actual (emulator): the PUT to the emulator's own published PreSignedUrl answers HTTP 403 Forbidden with no AWS error code the client can read — only the status line reaches the caller. Nothing downstream of the upload is reached in either check.
Status/code/message divergence: 403 Forbidden where AWS answers 200 on a correctly redeemed pre-signed PUT, and with no error code where AWS's refusals on this path all carry one. The only variable parts of the request are the user pool id, job id/name, the generated URL and the CSV rows; the expected 200 status is fixed.

Smithy consulted: cognito-identity-provider CreateUserImportJob (required JobName @length 1..128 @pattern ^[\w\s+=,.@-]+$, UserPoolId @pattern ^[\w-]+_[0-9a-zA-Z]+$, CloudWatchLogsRoleArn; output UserImportJobType), UserImportJobType member PreSignedUrl ('The pre-signed URL target for uploading the CSV file.'), GetCSVHeader (output CSVHeader), StartUserImportJob and DescribeUserImportJob (JobId @pattern ^import-[0-9a-zA-Z-]+$). The upload wire behaviour is not modelled, so the HTTP 200 on the PUT is recorded behaviour.

## Steps to Reproduce
1. Clone the repo and let the behavioral suite build and boot the emulator from it, then replay the ids in trace_ids.
2. Create a user pool, and an IAM role whose trust policy allows cognito-idp.amazonaws.com to assume it and whose policy allows logs:CreateLogStream and logs:PutLogEvents.
3. Call CreateUserImportJob(UserPoolId=<pool>, JobName=<name>, CloudWatchLogsRoleArn=<role arn>) and keep UserImportJob.JobId and UserImportJob.PreSignedUrl.
4. Call GetCSVHeader(UserPoolId=<pool>) and build a CSV using those columns (dropping password_hash, since the job declares no PasswordHashingAlgorithm) with one or two rows setting cognito:username, email, email_verified and cognito:mfa_enabled.
5. PUT the CSV bytes to PreSignedUrl exactly as returned, with the single header x-amz-server-side-encryption: aws:kms and no SigV4 credentials of your own. Expected: HTTP 200. Actual: HTTP 403 Forbidden, with no AWS error code in the response the client can read.
6. Call StartUserImportJob(UserPoolId, JobId) and poll DescribeUserImportJob. Expected: Status 'Succeeded', CloudWatchLogsRoleArn echoed, and ImportedUsers equal to the number of CSV rows with FailedUsers and SkippedUsers 0. Actual: unreachable — the job has no CSV because step 5 was refused.
7. Read the log stream <JobId>/<JobName> in the job's log group. Expected: one result line per CSV row. Actual: unreachable.
8. Call StartUserImportJob again on the finished job and expect its refusal. Actual: unreachable.
9. Re-replay exactly the ids in trace_ids to confirm the fix.
