Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift-data.list-databases-unissued-next-token-rejected redshift-data.list-schemas-unissued-next-token-rejected redshift-data.list-tables-unissued-next-token-rejected
Issue-Shape-Id: com.amazonaws.redshiftdata#RedshiftData
Issue-Key: redshift-data.list-databases-unissued-next-token-rejected|run#8|AssertionError|assert got == _REFUSAL, f"an unissued NextToken was answered {got!r}, expected {_REFUSAL!r}"
Issue-Key: redshift-data.list-schemas-unissued-next-token-rejected|run#14|AssertionError|assert got == want, f"an unissued NextToken answered {got!r}, expected {want!r}"
Issue-Key: redshift-data.list-tables-unissued-next-token-rejected|run#12|AssertionError|assert (code, message) == ("ValidationException", "Invalid pagination token provided."), (
Issue-Commit: de2dd96964dec2227bf1798c3b33c52bb7e2ac89

# redshift-data catalog listings refuse an unissued NextToken with 'Invalid token value' instead of AWS's 'Invalid pagination token provided.' (ListDatabases, ListSchemas, ListTables)

> _Note: this issue was identified against the code base at commit `de2dd96964dec2227bf1798c3b33c52bb7e2ac89`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDatabases

## Description
REOPENS 20261127T214412Z-redshift-data-refusals-and-pagination-7-net-new.md: its fix left the call refused. That issue's Cause 5 named exactly this defect for ListSchemas, ListTables and ListDatabases; the replay now shows the catalog-listing token validator still answers the emulator's own sentence, so the cause was not closed (its sibling Cause 7, ListDatabases issuing no NextToken, HAS landed — the ListDatabases check now gets as far as the token refusal). Also related but NOT covering it: open issue 20261201T013909Z-redshift-data-3-net-new-causes-unissued-nexttoken.md, whose Cause 1 is the SESSION listing (ListSessions), whose AWS message is the different sentence 'Invalid token value' — ListSessions now passes, which is consistent with the one generic message having been pointed at the session wording rather than each listing family getting its own. The replay marks none of the three checks below ALREADY FILED or OWNED.

Cause 1 of 1: the NextToken decode/validation step shared by the redshift-data catalog listings refuses a token the service never issued with the wrong message.
AWS: ValidationException, HTTP 400, Message `Invalid pagination token provided.` for ListDatabases, ListSchemas and ListTables. That message is entirely FIXED text — it carries no value from the request and does not echo the rejected token, so there is no variable part to fill. Smithy (com.amazonaws.redshiftdata, services/service-com-amazonaws-redshiftdata-redshiftdata/smithy-model/com-amazonaws-redshiftdata-redshiftdata.json): ListDatabases/ListSchemas/ListTables are each @paginated {inputToken: NextToken, outputToken: NextToken, pageSize: MaxResults, items: Databases|Schemas|Tables} and each models ValidationException with httpError 400 (alongside ResourceNotFoundException 404, QueryTimeoutException 400, DatabaseConnectionException 500, InternalServerException 500); the model fixes no message text, so the sentence itself is recorded behavior only. Note that AWS does NOT use one sentence for every token: the result readers use `Failed to process fetch result token.` and ListSessions uses `Invalid token value`, so the three refusal wordings are distinct per family. A token the service DID issue must keep resolving to the same page after such a refusal.
Emulator: HTTP 400 and ValidationException — status and error code are correct — but Message is `Invalid token value` (wholly fixed text of the emulator's own wording) on all three catalog listings.
Why: a client, negative test or log classifier that matches AWS's `Invalid pagination token provided.` never matches, so a forged, stale or cross-listing page cursor is reported with a sentence no AWS-targeting handler recognises; tooling that keys retry-vs-abort (or 'restart the walk from page one') off the message text takes the wrong branch, and the emulator collapses three distinct AWS messages into one so the family a bad token came from is indistinguishable.
Fix: the NextToken decode/validation path behind the redshift-data ListDatabases, ListSchemas and ListTables handlers — each listing family must raise its own ValidationException message rather than a single shared generic pagination sentence; keep the result-reader and ListSessions wordings separate.
Traces: redshift-data.list-databases-unissued-next-token-rejected, redshift-data.list-schemas-unissued-next-token-rejected, redshift-data.list-tables-unissued-next-token-rejected.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 (75/101 passed; redshift-data 38/53, 15 failed). The three failures below are the only redshift-data failures the replay marks neither ALREADY FILED nor OWNED.

- redshift-data.list-databases-unissued-next-token-rejected, check_redshift_data_list_databases_unissued_next_token_rejected.py line 109, `assert got == _REFUSAL`: AssertionError "an unissued NextToken was answered ('ValidationException', 'Invalid token value'), expected ('ValidationException', 'Invalid pagination token provided.')". The check's forged token is a base64 string never issued (_FORGED = 'c2ltMnJlYWwtbmV2ZXItaXNzdWVk'); the earlier assertion that the one-name first page DOES carry a NextToken passed, so token issuance is in place and only the refusal message diverges.
- redshift-data.list-schemas-unissued-next-token-rejected, check_redshift_data_list_schemas_unissued_next_token_rejected.py line 139, `assert got == want`: AssertionError "an unissued NextToken answered ('ValidationException', 400, 'Invalid token value'), expected ('ValidationException', 400, 'Invalid pagination token provided.')". HTTP status 400 and the error code match; only Message differs.
- redshift-data.list-tables-unissued-next-token-rejected, check_redshift_data_list_tables_unissued_next_token_rejected.py line 163, `assert (code, message) == ("ValidationException", "Invalid pagination token provided.")`: AssertionError "an unissued NextToken was refused with ('ValidationException', 'Invalid token value')".

Both strings are wholly fixed text in both directions: nothing in either message comes from the request or from emulator state, so the divergence is purely the sentence the validator raises.

Smithy grounding: ListDatabases input {ClusterIdentifier, Database, SecretArn, DbUser, NextToken, MaxResults (PageSize 0..1000), WorkgroupName} / output {Databases, NextToken}; ListSchemas and ListTables require Database and output {Schemas|Tables, NextToken}; all three list ValidationException with httpError 400 and are @paginated on NextToken/MaxResults.

## Steps to Reproduce
1. Boot the emulator from this checkout. Create a redshift-serverless namespace (dbName 'dev') and a workgroup on it, wait for status AVAILABLE, and point a redshift-data client at the emulator's data listener.
2. ListDatabases: call ListDatabases(WorkgroupName=<wg>, Database='dev', MaxResults=1), confirm the first page carries a NextToken, then call ListDatabases(WorkgroupName=<wg>, Database='dev', NextToken=<any base64 string the service never issued, e.g. 'c2ltMnJlYWwtbmV2ZXItaXNzdWVk'>). Read HTTP status, Error.Code and Error.Message. Observe 400/ValidationException/'Invalid token value'; AWS answers 400/ValidationException/'Invalid pagination token provided.'.
3. ListSchemas: call ListSchemas(WorkgroupName=<wg>, Database='dev', NextToken=<never-issued token>) and read the same three fields. Same divergence.
4. ListTables: call ListTables(WorkgroupName=<wg>, Database='dev', NextToken='page-two-of-nothing') and read the same three fields. Same divergence.
5. For contrast, confirm GetStatementResult/GetStatementResultV2 must answer 'Failed to process fetch result token.' and ListSessions 'Invalid token value' — the catalog listings must not share either sentence.
6. After each refusal, re-send the NextToken the listing DID issue and confirm it still resolves to the same page.
7. Re-replay redshift-data.list-databases-unissued-next-token-rejected, redshift-data.list-schemas-unissued-next-token-rejected and redshift-data.list-tables-unissued-next-token-rejected to confirm the fix.
