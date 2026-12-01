Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift.data-api-statement-id-and-target-validation-rejected
Issue-Key: redshift.data-api-statement-id-and-target-validation-rejected|run#22|AssertionError|assert message == "Invalid token value", message
Issue-Commit: a862da0840766aad2ef4f3d69b30ff1a36642539

# redshift: the Data API's ListStatements refuses a malformed NextToken with "Invalid pagination token provided." instead of AWS's "Invalid token value"

> _Note: this issue was identified against the code base at commit `a862da0840766aad2ef4f3d69b30ff1a36642539`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListStatements

## Description
Cause 1 of 1: ListStatements rejects a malformed pagination token with the emulator's own generic sentence rather than the Redshift Data API's message.
AWS: ValidationException, HTTP 400, Message "Invalid token value". That message is entirely FIXED text — it names no member and does not echo the rejected token, so nothing in it comes from the request or from state. Smithy (com.amazonaws.redshiftdata): ListStatements is @paginated (inputToken/outputToken NextToken, pageSize MaxResults, items Statements) and models ValidationException with httpError 400 alongside ResourceNotFoundException 404 and InternalServerException 500; the model fixes no message text, so the wording above is recorded behavior only. A malformed token must be refused rather than silently answered with the first page.
Emulator: the status (400) and the error code (ValidationException) are right, but Message is "Invalid pagination token provided." — a generic page-decoder sentence of the emulator's own wording, also entirely fixed text.
Why: a client or negative test that matches AWS's "Invalid token value" never matches, so a forged or stale page cursor is reported with a sentence no AWS-targeting handler recognises; code that distinguishes a bad cursor (restart the walk) from other validation faults (stop and report) by message text takes the wrong branch. Every other refusal class this check exercises on the same operation family — malformed statement Id, absent statement Id, missing/duplicated target — already matches AWS exactly, which is what makes this one message the whole divergence.
Fix: the NextToken decoding/validation step behind the ListStatements handler of the redshift-data service surface reached by this check — emit the service's own ValidationException message instead of the shared generic pagination sentence. The same wrong sentence is served by ListSessions, filed as Cause 1 of the companion redshift-data issue in this sweep (redshift-data.list-sessions-unissued-next-token-rejected); fixing the token codec's refusal message in one place closes both.
Traces: redshift.data-api-statement-id-and-target-validation-rejected.

Not covered by any open issue: the open redshift/redshift-data issues concern the cluster and Data API SQL engines, DescribeStatement Duration/ResultSize/RedshiftQueryId, the cluster endpoint, and ListStatements target-filter validation (20261128T154847Z-redshift-data-accepts-or-misclassifies-requests-aws-refuses.md) — none of them carries this pagination-token message, and the replay marks this check neither ALREADY FILED nor OWNED.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, check redshift.data-api-statement-id-and-target-validation-rejected (listed under service heading `### redshift`): assertion `assert message == "Invalid token value"` at run() line 164 failed with AssertionError: 'Invalid pagination token provided.'

The failing call is ListStatements(NextToken='not-a-real-token', MaxResults=1): expected (ValidationException, 400, 'Invalid token value'), got (ValidationException, 400, 'Invalid pagination token provided.'). Error code and HTTP status match; only the message text diverges, and both strings are wholly fixed text with no per-run value.

Everything the check asserts before that point passed, i.e. DescribeStatement('not-a-statement-id') -> ValidationException '1 validation error detected: Value ... at \'id\' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-z0-9]{8}(-[a-z0-9]{4}){3}-[a-z0-9]{12}(:\\d{0,2})?'; DescribeStatement/GetStatementResult/CancelStatement on a well-formed absent uuid -> ResourceNotFoundException 'Query does not exist.'; ExecuteStatement/BatchExecuteStatement with no target -> ValidationException 'There should be only one of the following: ClusterIdentifier, WorkgroupName, Glue resource, SessionId'; both targets -> ValidationException 'Redshift endpoint doesn\'t exist in this region.'; and the rejected submits left no statement behind.

Smithy grounding (services/service-com-amazonaws-redshiftdata-redshiftdata/smithy-model/com-amazonaws-redshiftdata-redshiftdata.json): ListStatements errors = [InternalServerException 500, ResourceNotFoundException 404, ValidationException 400]; paginated {inputToken: NextToken, outputToken: NextToken, pageSize: MaxResults, items: Statements}; NextToken is a plain String member with no pattern, so the token's validity is service-side and its refusal is the modelled ValidationException.

## Steps to Reproduce
1. Boot the emulator from this checkout and point a redshift-data client at its data listener.
2. Call ListStatements(NextToken='not-a-real-token', MaxResults=1).
3. Read the HTTP status, Error.Code and Error.Message. Observe 400 / ValidationException / 'Invalid pagination token provided.'; AWS answers 400 / ValidationException / 'Invalid token value'.
4. Control: ListStatements(MaxResults=1) with no token must still answer 200 with a Statements list.
5. Re-replay check redshift.data-api-statement-id-and-target-validation-rejected to confirm.
