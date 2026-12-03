Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-unsigned-and-interior-tab-header-requests-to-a-table
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-unsigned-and-interior-tab-header-requests-to-a-table dynamodb-contributor-insights-index-name-length-limit dynamodb-export-filter-expression-attribute-name-value-length dynamodb-partiql-select-or-non-key-beside-sort-key-branch-rejected
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|DescribeTimeToLive|2xx->4xx|$.TimeToLiveDescription
Issue-Key: dynamodb|DescribeTimeToLive|2xx->4xx|status
Issue-Key: dynamodb|UpdateContributorInsights|4xx->4xx|$.message
Issue-Key: dynamodb|ExportTableToPointInTime|4xx->4xx|$.message
Issue-Key: dynamodb|ExecuteStatement|4xx->2xx|$.__type
Issue-Key: dynamodb|ExecuteStatement|4xx->2xx|$.message
Issue-Key: dynamodb|ExecuteStatement|4xx->2xx|status
Issue-Related: 20261127T204751Z-dynamodb-evaluates-resource-lookup-and-condition-evaluation-before.md
Issue-Commit: fda28f3dd3639e3dff21cc0d82d353c2b43db885

# dynamodb: 4 net-new causes — request validation, refusal precedence and not-found wording diverge from AWS

> _Note: this issue was identified against the code base at commit `fda28f3dd3639e3dff21cc0d82d353c2b43db885`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTimeToLive

## Description
Four net-new DynamoDB divergences, each in the same family: the emulator decides whether/how to refuse a request differently from AWS — it refuses a request AWS accepts, accepts a statement AWS refuses, picks the wrong error class when two faults compete, and words a not-found refusal differently. All four must be closed before this issue is resolved.

Cause 1 of 4 — DescribeTimeToLive refuses a well-formed request (fixture dynamodb-unsigned-and-interior-tab-header-requests-to-a-table, step task#8).
AWS: recorded behavior only. Smithy: DescribeTimeToLive input TableName targets TableArn, @length min 1 max 1024, required; modeled errors are InternalServerError (500), InvalidEndpointException (421) and ResourceNotFoundException (400) — there is no modeled validation refusal for this request shape. The recording shows AWS answering 200 with TimeToLiveDescription = {"TimeToLiveStatus": "DISABLED"} for an existing table whose TTL was never enabled, for a request in this fixture's family of unsigned / interior-whitespace-in-header-value forms: AWS normalizes (trims interior/leading/trailing whitespace in a header value) and serves the call.
Emulator: answers HTTP 400 and the response carries no TimeToLiveDescription member at all.
Why: a client that reads a table's TTL configuration — every SDK's describe_time_to_live, and any TTL-aware cleanup or migration path — gets a hard client error for a table that exists, so TTL state cannot be read at all through that request form.
Fix: the DescribeTimeToLive handler and the request/header normalization layer in front of it, which must accept the header form and fall through to the handler rather than refusing with 400.
Traces: dynamodb-unsigned-and-interior-tab-header-requests-to-a-table#task#8.

Cause 2 of 4 — UpdateContributorInsights words its index-not-found refusal differently (fixture dynamodb-contributor-insights-index-name-length-limit, step task#7).
AWS: Smithy: UpdateContributorInsights input TableName (TableArn, required), IndexName @length min 3 max 255 @pattern ^[a-zA-Z0-9_.-]+$, ContributorInsightsAction (required enum); the only modeled client error is ResourceNotFoundException. Recorded: HTTP 400 with message 'Requested resource not found: Index: <IndexName> not found for table: <TableName>'. The fixed text is 'Requested resource not found: Index: ', ' not found for table: '; the variable parts are the request's IndexName and the table named in the request.
Emulator: HTTP 400 but message 'Requested resource not found: Index not found for table <TableName>: <IndexName>' — the two values are rendered in the opposite order with different fixed connectives.
Why: callers and test suites that match on AWS's refusal text (and humans reading it) cannot tell which index was rejected from the same string position AWS uses; the message is a documented part of the error contract, so a differing wording is a defect.
Fix: the UpdateContributorInsights handler's index-lookup refusal (message construction for ResourceNotFoundException).
Traces: dynamodb-contributor-insights-index-name-length-limit#task#7.

Cause 3 of 4 — ExportTableToPointInTime checks table existence before validating the filter expression-attribute map (fixture dynamodb-export-filter-expression-attribute-name-value-length, step task#1).
AWS: Smithy: ExportTableToPointInTime input TableArn (required, @length 1..1024), FilterSpecification; modeled errors include TableNotFoundException and the service-common ValidationException. Recorded: HTTP 400 with __type 'com.amazon.coral.validate#ValidationException' and message 'Invalid Request: The expression attribute map contains a key that is too long' — i.e. the request-shape/expression validation of FilterSpecification's expression attribute names runs FIRST and wins over resolving the TableArn. Fixed text: 'Invalid Request: The expression attribute map contains a key that is too long' (no variable part).
Emulator: HTTP 400 with __type 'com.amazonaws.dynamodb.v20120810#TableNotFoundException' and message 'Table not found: <tableArn>' — it resolves the table first and never reaches the expression-attribute-name length check.
Why: a client gets the wrong error class (TableNotFoundException instead of ValidationException) and a reason that points at the table rather than at the malformed filter it sent; retry/branching logic keyed on __type takes the wrong branch, and the real defect in the request is never reported.
Fix: the ExportTableToPointInTime handler's validation ordering — expression/FilterSpecification validation must precede table resolution.
Traces: dynamodb-export-filter-expression-attribute-name-value-length#task#1.

Cause 4 of 4 — PartiQL ExecuteStatement accepts overlapping range-key conditions that AWS refuses (fixture dynamodb-partiql-select-or-non-key-beside-sort-key-branch-rejected, steps task#5 and task#6).
AWS: Smithy: ExecuteStatement input Statement (PartiQLStatement, required, @length 1..8192); refusals of an unsupported WHERE clause are reported as the service-common ValidationException. Recorded: HTTP 400 with __type 'com.amazon.coral.validate#ValidationException' and message 'Overlapping conditions with range keys are not supported in where clause' — fixed text, no variable part; AWS rejects a SELECT whose WHERE clause combines an OR branch over a non-key attribute beside a sort-key predicate.
Emulator: answers HTTP 200 with a result set and no error members at all (__type and message absent).
Why: a statement AWS always rejects appears to succeed, so a client developed against the emulator ships a query that fails in production; worse, the emulator returns rows for a predicate whose semantics AWS declines to define, so results silently disagree with the real service.
Fix: the ExecuteStatement PartiQL statement planner/validation — detect overlapping range-key conditions in the WHERE clause and refuse with ValidationException before execution.
Traces: dynamodb-partiql-select-or-non-key-beside-sort-key-branch-rejected#task#5, dynamodb-partiql-select-or-non-key-beside-sort-key-branch-rejected#task#6.

Related but NOT covering these steps: the open issues 20261201T152322Z-dynamodb-validationexception-detail-text-diverges-wrong-reason-wording.md, 20261120T225636Z-dynamodb-validationexception-envelope-diverges-member-paths-value-rendering.md, 20261129T071641Z-dynamodb-refusal-messages-diverge-missing-detail-clauses-wrong.md and 20261127T204751Z-dynamodb-length-constraint-validationexception-messages-abbreviate-the-rejected.md own other DynamoDB message-text clusters; none of them carries the replay keys above.

## Evidence
Replay of trace set simparity-wire-aws-v1 (8595 steps, 198 mismatched):

Cause 1 — service=dynamodb|DescribeTimeToLive|status=200->400: expected status 200, got 400; $.TimeToLiveDescription missing (expected {'TimeToLiveStatus': 'DISABLED'}, got None). Fixture dynamodb-unsigned-and-interior-tab-header-requests-to-a-table step task#8.

Cause 2 — service=dynamodb|UpdateContributorInsights|status=400->400: $.message value_mismatch — expected 'Requested resource not found: Index: ggg not found for table: <table>', got 'Requested resource not found: Index not found for table <table>: ggg' (the table name is the recording's generated name and is not part of the requirement; the ordering and fixed connectives are). Fixture dynamodb-contributor-insights-index-name-length-limit step task#7.

Cause 3 — service=dynamodb|ExportTableToPointInTime|status=400->400: $.__type value_mismatch — expected 'com.amazon.coral.validate#ValidationException', got 'com.amazonaws.dynamodb.v20120810#TableNotFoundException'; $.message value_mismatch — expected 'Invalid Request: The expression attribute map contains a key that is too long', got 'Table not found: <table arn>'. Fixture dynamodb-export-filter-expression-attribute-name-value-length step task#1.

Cause 4 — service=dynamodb|ExecuteStatement|status=400->200: expected status 400, got 200; $.__type missing (expected 'com.amazon.coral.validate#ValidationException'); $.message missing (expected 'Overlapping conditions with range keys are not supported in where clause'). Fixture dynamodb-partiql-select-or-non-key-beside-sort-key-branch-rejected steps task#5, task#6.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture dynamodb-unsigned-and-interior-tab-header-requests-to-a-table step task#8 — DescribeTimeToLive on an existing table whose TTL was never enabled, sent in the fixture's unsigned / interior-whitespace-header form; AWS answers 200 with TimeToLiveDescription.TimeToLiveStatus = DISABLED, the emulator answers 400.
3. Cause 2: replay fixture dynamodb-contributor-insights-index-name-length-limit step task#7 — UpdateContributorInsights naming an index that does not exist on the table; compare the ResourceNotFoundException message wording.
4. Cause 3: replay fixture dynamodb-export-filter-expression-attribute-name-value-length step task#1 — ExportTableToPointInTime whose FilterSpecification expression-attribute map has an over-long key AND whose TableArn does not resolve; AWS reports ValidationException for the expression attribute map, the emulator reports TableNotFoundException.
5. Cause 4: replay fixture dynamodb-partiql-select-or-non-key-beside-sort-key-branch-rejected steps task#5 and task#6 — ExecuteStatement with a SELECT whose WHERE clause ORs a non-key attribute beside a sort-key predicate; AWS refuses 400 ValidationException 'Overlapping conditions with range keys are not supported in where clause', the emulator answers 200 with rows.
