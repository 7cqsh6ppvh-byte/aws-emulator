Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected
Issue-Key: dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected|_create_crawler_until_stable#24|Timeout|time.sleep(interval_s)
Issue-Commit: 868e4288ce7e443643c5642aba696bbe643bf960

# REOPENS 20261119T044139Z: the DynamoDB-target CreateCrawler permission check still reaches no verdict — CreateCrawler is refused for the whole propagation-retry window

> _Note: this issue was identified against the code base at commit `868e4288ce7e443643c5642aba696bbe643bf960`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCrawler

## Description
REOPENS 20261119T044139Z-dynamodb-glue-iam-glue-createcrawler-on-a-dynamodb-target-the-role.md: its fix left the call refused.

That fixed issue named this exact check in its Issue-Trace-Ids (dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected). Its sibling check, dynamodb__glue__iam.glue-crawler-missing-table-scan-permission-fails-crawl, now passes, so the relayed message text landed. This check still does not pass: it reaches no graded assertion at all and is cut off at the harness cap ("Check timed out after 60.0s"), so the entire DynamoDB-target crawler authorization contract it grades is unverifiable.

Cause 1 of 1: Glue CreateCrawler on a DynamoDB target whose Role cannot read the table keeps answering the same InvalidInputException refusal for the whole of the caller's bounded propagation-retry window, so a client that (as AWS's own guidance requires) retries CreateCrawler while a just-created role or a just-attached policy propagates never gets a settled answer inside its budget.

AWS: Smithy (glue CreateCrawler; Name/Role/Targets required; modeled errors AlreadyExistsException, InvalidInputException, OperationTimeoutException, ResourceNumberLimitExceededException, all HTTP 400). The model states only the error classes; the rest is recorded behavior only. The recording shows two CreateCrawler calls with byte-identical input, separated only by an IAM PutRolePolicy that grants dynamodb:DescribeTable and dynamodb:Scan on the target table ARN:
  - Before the grant: HTTP 400, Error.Code InvalidInputException, Error.Message = the relayed DynamoDB denial, whose fixed text is "User: ", " is not authorized to perform: dynamodb:DescribeTable on resource: ", " because no identity-based policy allows the dynamodb:DescribeTable action (Service: AmazonDynamoDBv2; Status Code: 400; Error Code: AccessDeniedException; Request ID: ", "; Proxy: null)". Its variable parts come from the request and from state: the assumed-role ARN is arn:aws:sts::<account-id>:assumed-role/<role name from the Role ARN in the request>/AWS-Crawler (AWS-Crawler is Glue's fixed session name), the resource is the ARN of the table named by Targets.DynamoDBTargets[].Path, and the embedded Request ID is the DynamoDB request id of the denied DescribeTable — DynamoDB-shaped, i.e. uppercase alphanumeric with no hyphens (the check matches it with /Request ID: ([A-Z0-9]+);/), never a lowercase hyphenated UUID. No single run's account id, role name, table name or request id is part of the requirement.
  - After the grant: HTTP 200 and the crawler exists; the subsequent StartCrawler drives LastCrawl.Status SUCCEEDED and the catalog table carries Parameters.classification == "dynamodb".
AWS settles each of those two calls on its first attempt against the state in effect at that moment; the caller's retry loop therefore exits immediately on the terminal refusal or on the success, and never burns its window.

Emulator: the check never gets past CreateCrawler. It is killed at the harness cap of 60s while still inside the bounded CreateCrawler retry loop (budget 120s, 3s interval), i.e. every attempt in that window came back refused with Error.Code InvalidInputException and a Message containing "is not authorized to perform" / "unable to assume provided role", so the loop never saw a settled answer and the check reported no verdict rather than an assertion. Hypothesis (neither the model nor the recording states which of the two calls is the one stuck): the emulator keeps answering 400 InvalidInputException for calls it should settle — either it never treats the refusal as terminal, or its CreateCrawler role evaluation does not observe the inline policy PutRolePolicy just attached to the role and so refuses the post-grant call that AWS answers 200. Because the check is cut off here, the assertion it reaches next is also still ungraded: the embedded Request ID of the relayed denial must be DynamoDB-shaped (uppercase alphanumeric), which was the un-closed remainder of 20261119T044139Z, and a lowercase UUID there is a defect.

Why: a client cannot provision a DynamoDB-sourced Glue crawler. The documented pattern — create a role, attach the target-read permission, call CreateCrawler and retry while IAM propagates — never terminates against the emulator: the caller sees an unbroken run of 400 InvalidInputException for a request that is correctly permissioned, so it either gives up and reports a permission problem that does not exist, or hangs until its own deadline. The downstream contract (StartCrawler reaching LastCrawl.Status SUCCEEDED and the catalog table classified "dynamodb") is consequently never exercised at all.

Fix: the Glue CreateCrawler handler's role/target validation path for Targets.DynamoDBTargets — it must resolve the Role's effective permissions (attached managed policies AND inline role policies, as they stand at call time) against dynamodb:DescribeTable/dynamodb:Scan on the target table ARN and then settle: 400 InvalidInputException carrying the relayed DynamoDB denial when the permission is absent, 200 and a created crawler when it is present. A refusal must not be re-derived from stale role state, so that an identical retry after a PutRolePolicy grant succeeds.

Traces: dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected (no verdict; cut off at the harness cap inside the CreateCrawler retry loop).

## Evidence
Suite report, ### dynamodb__glue__iam:
  #### [mismatch] dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected
  Error: Check timed out after 60.0s

The check never reaches an assertion. Its CreateCrawler wrapper is:

    def _create_crawler_until_stable(glue, timeout_s=120.0, interval_s=3.0, **kwargs):
        deadline = time.time() + timeout_s
        while True:
            try:
                glue.create_crawler(**kwargs)
                return None, None
            except ClientError as exc:
                err = exc.response.get("Error", {})
                message = err.get("Message", "")
                retryable = ("unable to assume provided role" in message
                             or "is not authorized to perform" in message)
                if err.get("Code") == "InvalidInputException" and retryable and time.time() < deadline:
                    time.sleep(interval_s); continue
                return err.get("Code"), err.get("Message")

So the only way the check can be cut off here is that every CreateCrawler attempt in the window answered HTTP 400 / Error.Code InvalidInputException with a Message containing "is not authorized to perform" (or "unable to assume provided role"): a settled answer — either a 200 or a refusal outside that predicate — would have returned and let the check grade.

Expected (per the recording), for the two byte-identical CreateCrawler calls the check makes:
  1. with the role holding only arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole — HTTP 400, Error.Code InvalidInputException, Error.Message "User: arn:aws:sts::<account-id>:assumed-role/<role-name>/AWS-Crawler is not authorized to perform: dynamodb:DescribeTable on resource: <table-arn> because no identity-based policy allows the dynamodb:DescribeTable action (Service: AmazonDynamoDBv2; Status Code: 400; Error Code: AccessDeniedException; Request ID: <uppercase-alphanumeric DynamoDB request id>; Proxy: null)", settled on the first attempt; and GetCrawler/GetTable afterwards both refuse with EntityNotFoundException (GetTable Message exactly "Entity Not Found").
  2. after PutRolePolicy grants dynamodb:DescribeTable + dynamodb:Scan on <table-arn> — HTTP 200, crawler created; StartCrawler then drives Crawler.State back to READY with LastCrawl.Status "SUCCEEDED" and GetTable shows Parameters.classification == "dynamodb".
Fixed text vs values: the quoted sentence above is fixed except for <account-id>, <role-name>, <table-arn> (all taken from the request/state) and <request-id> (per-call, shape-constrained only).

Actual: no settled response for CreateCrawler at all within the check's budget — the call is served 400 InvalidInputException repeatedly and the check is terminated at 60.0s with no assertion graded. The sibling check dynamodb__glue__iam.glue-crawler-missing-table-scan-permission-fails-crawl passes (it calls CreateCrawler once, without the retry window), which is why the stuck behavior surfaces only as a timeout here.

## Steps to Reproduce
1. DynamoDB CreateTable <table> with AttributeDefinitions [{itemId,S}], KeySchema [{itemId,HASH}], BillingMode PAY_PER_REQUEST; wait for ACTIVE; PutItem one item; note TableDescription.TableArn.
2. IAM CreateRole <role> with a trust policy allowing glue.amazonaws.com to sts:AssumeRole, then AttachRolePolicy arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole. Grant NO dynamodb:DescribeTable / dynamodb:Scan.
3. Glue CreateDatabase <db>.
4. Glue CreateCrawler Name=<crawler> Role=<role ARN> DatabaseName=<db> Targets={"DynamoDBTargets":[{"Path":"<table>"}]}, and retry the identical call every 3s for up to 120s for as long as it answers InvalidInputException with a Message containing "is not authorized to perform" or "unable to assume provided role" (the propagation-retry pattern the check uses).
   Expected: the very first attempt returns the terminal refusal — HTTP 400, InvalidInputException, Message = the relayed DynamoDB AccessDeniedException template above with an uppercase-alphanumeric embedded Request ID — so the loop exits at once.
   Observed: attempts keep coming back 400 InvalidInputException with that retryable wording and the loop never settles; the check is killed at the 60s harness cap with no assertion graded.
5. Then (to see the second half, which the timeout currently hides) IAM PutRolePolicy on <role> allowing ["dynamodb:DescribeTable","dynamodb:Scan"] on <table ARN> and repeat the identical CreateCrawler.
   Expected: HTTP 200 and the crawler exists; StartCrawler then returns the crawler to READY with LastCrawl.Status "SUCCEEDED" and GetTable(<db>, <table with '-' replaced by '_'>).Table.Parameters.classification == "dynamodb".
6. Also confirm, after the refused create in step 4, that GetCrawler(<crawler>) and GetTable(<db>, <catalog table>) both refuse with EntityNotFoundException and that GetTable's Message is exactly "Entity Not Found".
