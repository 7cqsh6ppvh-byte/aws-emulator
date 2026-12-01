Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp__iam__logs.user-import-job-role-delivers-per-line-results-to-logs cognito-idp__iam__logs.restart-of-finished-import-job-rejected-and-logs-nothing-more
Issue-Key: cognito-idp__iam__logs.user-import-job-role-delivers-per-line-results-to-logs|run#25|HTTPError|with urllib.request.urlopen(request, timeout=60) as resp:
Issue-Key: cognito-idp__iam__logs.restart-of-finished-import-job-rejected-and-logs-nothing-more|run#25|HTTPError|with urllib.request.urlopen(request, timeout=60) as resp:
Issue-Commit: 0012b9524adc8bc9b215de65d0faf27a78c82def

# cognito-idp__iam__logs: the user-import job's presigned upload URL refuses the correctly signed PUT with HTTP 403, so no import ever runs and no per-line result reaches CloudWatch Logs

> _Note: this issue was identified against the code base at commit `0012b9524adc8bc9b215de65d0faf27a78c82def`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserImportJob

## Description
Cause 1 of 1: the presigned upload URL handed out by CreateUserImportJob refuses a PUT that carries exactly the headers the URL signed, so the import-logging behaviour behind it is unreachable.
AWS: CreateUserImportJob answers UserImportJob.PreSignedUrl (Smithy: UserImportJobType.PreSignedUrl, "The pre-signed URL target for uploading the CSV file"). That URL is a SigV4 query-signed S3 PUT whose signed headers include x-amz-server-side-encryption: aws:kms; a PUT carrying exactly those headers is accepted with HTTP 200. StartUserImportJob, once the CloudWatchLogsRoleArn role is assumable, then runs the job (Smithy: StartUserImportJob; UserImportJobStatusType Created->Pending->InProgress->Succeeded) and Cognito writes one log event per CSV line into /aws/cognito/userpools/<pool id>/<pool name> under the supplied role; a restart of a finished job is refused PreconditionNotMetException (HTTP 400) and writes nothing further.
Emulator: the identical PUT — URL verbatim from PreSignedUrl, headers {"x-amz-server-side-encryption": "aws:kms"} plus the harness's routing headers — is refused with HTTP 403 Forbidden (urllib.error.HTTPError: HTTP Error 403: Forbidden). The CSV is never stored, so the job never starts and no log group, log stream or per-line result is ever produced.
Why: a client following AWS's documented import procedure cannot upload a CSV at all; the entire import-to-CloudWatch-Logs delivery path, and the refusal of restarting a finished job, are unobservable.
Fix: the SigV4 query-signature verification of the user-import presigned-upload endpoint — the headers named in X-Amz-SignedHeaders must take part in the canonical request rather than causing a mismatch — and then the upload handler that stores the CSV for the job. This is the same root cause as the import-upload cause filed under service cognito-idp (cognito-idp issue, causes list, Cause 1 of 2); it is filed separately here because an issue carries one service token and these checks are reported under cognito-idp__iam__logs.
Traces: cognito-idp__iam__logs.user-import-job-role-delivers-per-line-results-to-logs, cognito-idp__iam__logs.restart-of-finished-import-job-rejected-and-logs-nothing-more.

## Evidence
Both checks die on the CSV upload to the job's PreSignedUrl: "File \"request.py\", line 639, in http_error_default / raise HTTPError(req.full_url, code, msg, hdrs, fp) / urllib.error.HTTPError: HTTP Error 403: Forbidden". The check asserts `resp.status == 200, "the CSV upload to the job's pre-signed URL answered {status}"` for a PUT sending headers={"x-amz-server-side-encryption": "aws:kms", **route}; the emulator answers 403.

## Steps to Reproduce
1. IAM: create a role trusting cognito-idp.amazonaws.com with logs:CreateLogGroup/CreateLogStream/DescribeLogStreams/PutLogEvents on arn:aws:logs:<region>:<account>:log-group:/aws/cognito/*.
2. cognito-idp: CreateUserPool, GetCSVHeader, CreateUserImportJob(CloudWatchLogsRoleArn=<that role>).
3. PUT the CSV to UserImportJob.PreSignedUrl with header x-amz-server-side-encryption: aws:kms — AWS answers 200, the emulator answers HTTP 403 Forbidden.
4. (Unreachable today) StartUserImportJob, wait for Succeeded and read the per-line events from /aws/cognito/userpools/<pool id>/..., then restart the finished job and expect PreconditionNotMetException with no further log events.
Replay cognito-idp__iam__logs.user-import-job-role-delivers-per-line-results-to-logs and cognito-idp__iam__logs.restart-of-finished-import-job-rejected-and-logs-nothing-more.
