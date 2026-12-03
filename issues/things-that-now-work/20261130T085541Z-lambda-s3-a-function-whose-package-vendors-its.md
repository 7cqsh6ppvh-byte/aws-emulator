Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3.lambda-vendored-boto3-puts-and-gets-s3-objects-by-default-endpoint
Issue-Key: lambda__s3.lambda-vendored-boto3-puts-and-gets-s3-objects-by-default-endpoint|_invoke#14|Timeout|response = lam.invoke(FunctionName=name, Payload=json.dumps(event).encode())
Issue-Commit: b6f1029511b52322eb5682b1207f3f91ebaf0b50

# lambda__s3: a function whose package vendors its own boto3 never answers — the CreateFunction/Invoke round trip blocks past the whole check budget

> _Note: this issue was identified against the code base at commit `b6f1029511b52322eb5682b1207f3f91ebaf0b50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
1 cause. Cause 1 of 1: a python3.13 function whose deployment package carries its own boto3/botocore (plus s3transfer, jmespath, dateutil, urllib3, six) is never served — the scenario reaches no verdict because a single Lambda call blocks until the check's whole budget is spent.
AWS: Smithy (services/service-com-amazonaws-lambda-awsgirapiservice): CreateFunction is POST /2015-03-31/functions with success 201 and Invoke is a synchronous request/response operation; neither is modelled as a long poll, and the only modelled refusals for an oversized or unusable package are CodeStorageExceededException (400) and InvalidParameterValueException (400) — AWS either answers the call or refuses it, it does not leave it open. For the timing itself this is recorded behavior only: the recording expects bucket creation, role creation, CreateFunction with the vendored-SDK ZipFile, one RequestResponse Invoke and the S3 read-back to all complete inside the check's budget, with the function reporting botocore.__file__ == '/var/task/botocore/__init__.py', reading back the runner's object and its ETag, and the object it wrote reading back with ContentType 'text/plain'.
Emulator: the check ends with 'Check timed out after 60.0s' and no assertion is ever reached. Every wait in this check is budget-aware (its helpers bound their deadlines by the runner's remaining time and raise 'run budget ended ...' when that is what expired), so the budget was not consumed by a poll expiring: one request — CreateFunction carrying the multi-megabyte vendored package, or the Invoke of the resulting function — never returned. No status, no error code and no payload were served.
Why: a client that packages its own AWS SDK in the ZIP (the documented Python packaging path) gets neither a response nor a refusal; its SDK call hangs until the client's own timeout, and nothing in the emulator reports why. A refusal would at least be actionable; silence is not.
Fix: the lambda CreateFunction code-ingest path (accepting and unpacking a large ZipFile package) and the invoke path that starts a python3.13 environment from such a package — whichever of the two blocks must either complete or answer one of the modelled 400 refusals.
Traces: lambda__s3.lambda-vendored-boto3-puts-and-gets-s3-objects-by-default-endpoint.

Not covered by an open issue: 20261128T011751Z-lambda-s3-s3-sourced-code-errors-the-enum.md names a vendored-boto3 import cause but does not carry this check's replay key (the suite does not list this check as owned by it), and 20261127T143715Z-lambda-sqs-5-causes-in-lambda-s-sqs-surface-fifo.md is the SQS surface. The precedent for filing a budget-exhausting hang as a defect is 20261118T133637Z-cloudwatch-dynamodb-lambda-the-lambda-logging-permission-boundary.md.

## Evidence
Check lambda__s3.lambda-vendored-boto3-puts-and-gets-s3-objects-by-default-endpoint
  expected: CreateFunction (python3.13, ZipFile = index.py + the runner's boto3/botocore/s3transfer/jmespath/dateutil/urllib3/six trees with only the s3 models kept) reaches Active, then one RequestResponse Invoke returns {'botocore_file': '/var/task/botocore/__init__.py', 'read': <the runner-written object body>, 'etag': <the PutObject ETag>} and the object the handler wrote reads back with ContentType 'text/plain'.
  actual:   replay detail 'Error: Check timed out after 60.0s' — no response, no error code, no verdict.
  The check's own helpers are budget-aware: _function() bounds its create-retry and Active-wait with _budget_s(ctx, ...) and raises TimeoutError('run budget ended while ...') when the runner's remaining time is what ran out, and _invoke() does the same. Neither of those messages appears, so a single in-flight request blocked rather than a bounded poll expiring.

## Steps to Reproduce
1. CreateBucket (with LocationConstraint outside us-east-1) and PutBucketTagging.
2. CreateRole trusting lambda.amazonaws.com with an inline policy granting s3:PutObject and s3:GetObject on arn:<partition>:s3:::<bucket>/*.
3. Build a ZipFile containing index.py (a handler that does boto3.client('s3').put_object(...) then get_object(...) and returns botocore.__file__) plus the full boto3/botocore/s3transfer/jmespath/dateutil/urllib3/six package trees.
4. CreateFunction(Runtime='python3.13', Handler='index.handler', Code={'ZipFile': <that zip>}, Timeout=30, MemorySize=512) and wait for State=Active.
5. PutObject a 'runner.txt' object, then Invoke the function once with {'bucket': ..., 'put_key': 'function.txt', 'put_body': ..., 'get_key': 'runner.txt'}.
6. Observe that the scenario never completes: one of the two Lambda calls does not return within the check's 60 s budget, so no response or refusal is ever served.

Replay: run the behavioral suite and re-run the check listed in trace_ids.
