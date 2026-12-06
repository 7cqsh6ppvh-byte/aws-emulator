Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected
Issue-Key: dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected|_create_crawler_until_stable#24|Timeout|time.sleep(interval_s)
Issue-Commit: e5b73cd7ae78a2d9c2b6b0f59e91fb5714a4f2ae

# dynamodb__glue__iam: the DynamoDB-crawler permission differential reaches no verdict — the whole deny→grant→crawl scenario is cut off at the 60 s cap, so neither the CreateCrawler AccessDenied relay nor the recovered dynamodb crawl is observable

> _Note: this issue was identified against the code base at commit `e5b73cd7ae78a2d9c2b6b0f59e91fb5714a4f2ae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCrawler

## Description
1 net-new root cause, grounded in 1 failing behavioral check whose replay key is carried by no open issue.

Cause 1 of 1: the DynamoDB-target crawler permission differential never produces a graded observation. The replay reports only `Error: Check timed out after 60.0s`, so no assertion in the scenario is reached: not the CreateCrawler refusal for a role without dynamodb:DescribeTable, not the proof that the refused create persisted neither a crawler nor a catalog table, and not the recovered crawl after dynamodb:DescribeTable + dynamodb:Scan are granted. Failing check id: dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected.

AWS: Smithy (services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json) — CreateCrawler input {Name (NameString, @required, length 1..255), Role (Role, @required), DatabaseName, Targets (CrawlerTargets, @required, carrying DynamoDBTargets[].Path), Tags}; its modeled errors are AlreadyExistsException, InvalidInputException, OperationTimeoutException, ResourceNumberLimitExceededException (all HTTP 400). StartCrawler input {Name (@required)} with CrawlerRunningException / EntityNotFoundException / OperationTimeoutException; GetCrawler returns Crawler (State, LastCrawl{Status, ErrorMessage}); GetTable's miss is EntityNotFoundException. The runtime behavior is recorded behavior only: (a) a CreateCrawler naming a DynamoDBTarget whose table the Role may not read is refused 400 InvalidInputException whose message is the RELAYED DynamoDB answer, not Glue's own wording — fixed text `User: <principal> is not authorized to perform: dynamodb:DescribeTable on resource: <table arn> because no identity-based policy allows the dynamodb:DescribeTable action (Service: AmazonDynamoDBv2; Status Code: 400; Error Code: AccessDeniedException; Request ID: <id>; Proxy: null)`, whose variable parts are the crawl session principal `arn:aws:sts::<account>:assumed-role/<role name>/AWS-Crawler` (role name from the request's Role), the target table's ARN, and the per-call relayed request id (a per-run value, not part of the requirement); (b) that refusal persists nothing — GetCrawler(Name) is EntityNotFoundException and GetTable(DatabaseName, <table name with '-' replaced by '_'>) is EntityNotFoundException with message `Entity Not Found`; (c) once an inline policy grants dynamodb:DescribeTable and dynamodb:Scan on the table ARN, the IDENTICAL CreateCrawler succeeds, StartCrawler's crawl returns the crawler to State READY with LastCrawl.Status SUCCEEDED, and the catalog table it writes carries Parameters.classification = `dynamodb`.

Emulator: the replay carries only `Error: Check timed out after 60.0s`; no step of the scenario is observed. The emulator does implement this surface (services/service-com-amazonaws-glue-awsglue/src/ops/create_crawler.rs resolves DynamoDB target grants through crate::state::crawl_target_grant_refusal, and src/state/messages.rs::dynamodb_target_read_denied composes the relayed AmazonDynamoDBv2/AccessDeniedException clause), so what diverges is that the sequence never settles inside the client's budget. Hypothesis: the client's bounded create window — which re-issues CreateCrawler every 3 s for up to 120 s while the refusal's message is of the `is not authorized to perform` / `unable to assume provided role` class, i.e. while the refusal may still be IAM propagation — is never exited early, and the subsequent crawl convergence poll (crawler back to READY with LastCrawl.Status SUCCEEDED) is never reached, so the whole 60 s budget is spent before any verdict. Either the refusal the emulator answers in that window is held for the full window, or it is worded in that same retry class for a reason other than the missing grant (e.g. the role being reported unassumable by crate::state::glue_role_is_unassumable); the replay output distinguishes neither, because no response body is captured.

Why: a client cannot establish, against this emulator, either half of the contract it depends on for DynamoDB crawlers — that Glue refuses the create up front with DynamoDB's own AccessDenied sentence when the crawler role cannot DescribeTable the target (so CI can assert the exact message and know nothing was created), or that granting DescribeTable+Scan makes the identical call succeed and the crawl classify the table as `dynamodb`. A deployment whose crawler role is under-privileged is therefore indistinguishable from a correct one within any realistic client timeout, and no catalog table is ever observed for a DynamoDB target.

Fix: the Glue crawler create-time target-authorization path and the crawl's DynamoDB source in services/service-com-amazonaws-glue-awsglue (src/ops/create_crawler.rs with crate::state::crawl_target_grant_refusal / messages::dynamodb_target_read_denied, and src/ops/start_crawler.rs with crate::state::dynamodb_crawl_source / apply_crawl) — answer the create refusal immediately and only for the missing DynamoDB grant, with the relayed AmazonDynamoDBv2 AccessDeniedException sentence named above and the AWS-Crawler session principal; leave no crawler and no catalog table behind; and let the identical create succeed and its crawl settle to READY / LastCrawl.Status SUCCEEDED with the written table carrying Parameters.classification = `dynamodb`, all inside a client's ordinary budget.

Traces: dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected (suite report: "Error: Check timed out after 60.0s"). Note for the fixer: this check's own windows are generous (a 120 s create-retry window and a 280 s crawl poll), so confirming a fix means the sequence must settle well inside the 60 s replay cap, not merely eventually. Related but NOT attributed to this failure by the replay: open issues 20261201T232736Z-glue-sqs-an-event-mode-crawler-with-an.md and 20261111T052620Z-glue-sqs-3-net-new-causes-an-event.md (S3 event-mode crawling), and 20261126T182550Z-emr-glue-s3-the-glue-amazonaws-com-role.md (job-run role trust); none names this check's replay key and none covers the DynamoDB target path.

## Evidence
Check: dynamodb__glue__iam.dynamodb-crawler-missing-scan-permission-rejected (verdict: mismatch)
Replay output, in full: `Error: Check timed out after 60.0s` — no assertion was reached.

Scenario: a PAY_PER_REQUEST DynamoDB table (HASH key itemId, one item put), an IAM role trusting glue.amazonaws.com with arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole attached, a Glue database, and a crawler whose Targets = {"DynamoDBTargets": [{"Path": <table name>}]}.

Expected (AWS):
  * CreateCrawler is refused 400 InvalidInputException with Error.Message exactly:
    "User: arn:aws:sts::<account>:assumed-role/<role>/AWS-Crawler is not authorized to perform: dynamodb:DescribeTable on resource: <table arn> because no identity-based policy allows the dynamodb:DescribeTable action (Service: AmazonDynamoDBv2; Status Code: 400; Error Code: AccessDeniedException; Request ID: <relayed request id>; Proxy: null)"
    — fixed text as quoted; variable parts: the account id, the role name from the request's Role, the target table's ARN, and the relayed Request ID (per-run).
  * GetCrawler(Name) -> EntityNotFoundException; GetTable(DatabaseName, <table name with '-' -> '_'>) -> EntityNotFoundException with Message "Entity Not Found".
  * After PutRolePolicy granting dynamodb:DescribeTable and dynamodb:Scan on the table ARN, the identical CreateCrawler succeeds (no error).
  * StartCrawler, then GetCrawler(...).Crawler.State returns to "READY" and Crawler.LastCrawl.Status == "SUCCEEDED".
  * GetTable on the written catalog table has Parameters["classification"] == "dynamodb".

Actual (emulator): none of the above is observed. The check is killed at the 60 s cap with no captured response, i.e. the deny→grant→crawl sequence never settles inside the client's budget.

## Steps to Reproduce
1. dynamodb:CreateTable T (AttributeDefinitions [{itemId,S}], KeySchema [{itemId,HASH}], BillingMode PAY_PER_REQUEST); wait for the table_exists waiter; dynamodb:PutItem {itemId: "widget-1", label: "Example Corp widget"}. Note TableDescription.TableArn.
2. iam:CreateRole R with AssumeRolePolicyDocument {"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"glue.amazonaws.com"},"Action":"sts:AssumeRole"}]}; iam:AttachRolePolicy arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole. Grant NOTHING on DynamoDB.
3. glue:CreateDatabase D.
4. glue:CreateCrawler(Name=C, Role=R arn, DatabaseName=D, Targets={"DynamoDBTargets":[{"Path":"T"}]}) — re-issuing it every 3 s while the refusal's message contains "is not authorized to perform" or "unable to assume provided role", to absorb IAM propagation. AWS: the same InvalidInputException holds, carrying DynamoDB's relayed AccessDeniedException sentence for dynamodb:DescribeTable on T's ARN under the arn:aws:sts::<account>:assumed-role/R/AWS-Crawler session. Today: the call never yields an observable verdict inside the client's budget.
5. glue:GetCrawler(Name=C) must be EntityNotFoundException, and glue:GetTable(DatabaseName=D, Name=<T with '-' replaced by '_'>) must be EntityNotFoundException with Message "Entity Not Found". Not reached today.
6. iam:PutRolePolicy on R allowing [dynamodb:DescribeTable, dynamodb:Scan] on T's ARN; repeat step 4 — it must now succeed. Not reached today.
7. glue:StartCrawler(Name=C); poll glue:GetCrawler until Crawler.State == "READY": Crawler.LastCrawl.Status must be "SUCCEEDED". Not reached today.
8. glue:GetTable on the written table: Parameters["classification"] must be "dynamodb". Not reached today.
