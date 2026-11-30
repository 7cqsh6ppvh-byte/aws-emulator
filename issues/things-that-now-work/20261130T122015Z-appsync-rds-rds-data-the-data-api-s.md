Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__rds__rds-data.rds-select-utility-table-qualified-column-names-the-from-table
Issue-Key: appsync__rds__rds-data.rds-select-utility-table-qualified-column-names-the-from-table|run#9|AssertionError|assert errors == [(
Issue-Commit: a748a415871193aa90c7560fa387c54e101b684d

# appsync__rds__rds-data: the Data API's engine-diagnostic message omits the Position field, so an AppSync RDS resolver's missing-FROM-clause refusal loses the offset of the offending qualifier

> _Note: this issue was identified against the code base at commit `a748a415871193aa90c7560fa387c54e101b684d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteStatement

## Description
Cause 1 of 1: a PostgreSQL engine diagnostic surfaced through the RDS Data API (and from there through an AppSync RDS resolver) is rendered without its `Position` field.

AWS: Smithy (services/service-com-amazonaws-rdsdata-rdsdataservice): ExecuteStatement POST /Execute, errors include BadRequestException (httpError 400) and DatabaseErrorException (httpError 400); the model says nothing about the engine-diagnostic text, so for the message itself this is recorded behavior only. The recording shows that when a statement names a column qualified by a table absent from the FROM clause, Aurora PostgreSQL refuses the statement and the Data API carries the engine diagnostic as a 400 whose message is a semicolon-separated diagnostic list: the fixed text `ERROR: missing FROM-clause entry for table "<qualifier>"`, then `Position: <n>`, then `SQLState: 42P01`. AppSync re-serves that refusal to the GraphQL client as a single error with errorType `400 Bad Request` and message `RDSHttp:{"message":"<that diagnostic list>"}`, and resolves the field to null. The fixed parts of the message are `ERROR: missing FROM-clause entry for table`, `Position:`, `SQLState:` and the 42P01 SQLState; the variable parts are the qualifier name, taken from the request's SQL, and `<n>`, the 1-based character offset of the offending qualifier inside the submitted SQL text (so it is a function of the request, not a per-run value: for the statement the rds-utils `select` helper builds for columns ['id','widgets.label'] from table 'gadgets' the qualifier starts at offset 14).

Emulator: the status, the errorType and the data shape are right and the first two diagnostics are right, but the `Position` diagnostic is dropped entirely. The replayed GraphQL error is ('400 Bad Request', 'RDSHttp:{"message":"ERROR: missing FROM-clause entry for table \\"widgets\\"; SQLState: 42P01"}') where AWS serves 'RDSHttp:{"message":"ERROR: missing FROM-clause entry for table \\"widgets\\"; Position: 14; SQLState: 42P01"}'. The happy leg of the same check passes (a column qualified by the FROM table reads correctly), so only the diagnostic rendering of the refusal diverges.

Why: clients and ORMs parse the Data API diagnostic list to point a developer (or a log line) at the exact character in the statement that failed; with `Position` absent the offset is unavailable, any consumer that requires the field sees a malformed diagnostic, and an equality assertion on the refusal message fails even though the refusal itself is correct.

Fix: the rds-data ExecuteStatement error path — the component that formats an engine diagnostic into the Data API exception message must emit `Position: <1-based character offset in the submitted sql>` between the `ERROR: ...` text and `SQLState: ...` for diagnostics that carry a position (42P01 missing-FROM-clause among them); the AppSync RDS resolver's RDSHttp wrapper passes the message through unchanged and needs no change. Prior art: the resolved issue 20261127T155934Z-appsync-rds-rds-data-4-net-new-causes.md fixed the identifier parsing so that the qualifier is now diagnosed instead of a bogus column, but left the Position field out of the rendered diagnostic; a resolved issue does not cover this, hence this new one.

Traces: appsync__rds__rds-data.rds-select-utility-table-qualified-column-names-the-from-table

## Evidence
Check appsync__rds__rds-data.rds-select-utility-table-qualified-column-names-the-from-table, assertion at line 290 of check_appsync__rds__rds_data_rds_select_utility_table_qualified_column_names_the_from_table.py.

Expected (AWS): errors == [('400 Bad Request', 'RDSHttp:{"message":"ERROR: missing FROM-clause entry for table \\"widgets\\"; Position: 14; SQLState: 42P01"}')]

Actual (emulator): AssertionError: a column qualified by an absent table was refused with [('400 Bad Request', 'RDSHttp:{"message":"ERROR: missing FROM-clause entry for table \\"widgets\\"; SQLState: 42P01"}')]

Difference: the `Position: <offset>;` diagnostic is missing. HTTP status (400), errorType ('400 Bad Request'), SQLState (42P01), the fixed diagnostic text and data == {"misqualified": null} all match.

## Steps to Reproduce
1. Create an Aurora PostgreSQL Serverless v2 cluster with the Data API enabled, plus the managed master-user secret, and a table: CREATE TABLE gadgets (id int PRIMARY KEY, label text NOT NULL); INSERT INTO gadgets VALUES (1,'alpha'),(2,'beta').
2. Create an AWS_IAM-authorized AppSync GraphQL API with schema `type Gadget { id: Int label: String } type Query { qualified: [Gadget] misqualified: [Gadget] }` and a RELATIONAL_DATABASE (RDS_HTTP_ENDPOINT) data source pointing at the cluster, with a service role granting rds-data:ExecuteStatement and secretsmanager:GetSecretValue.
3. Attach an APPSYNC_JS resolver on Query.misqualified whose request is createPgStatement(select({ table: 'gadgets', columns: ['id', 'widgets.label'], orderBy: [{column:'id', dir:'ASC'}] })) and whose response calls util.error(ctx.error.message, ctx.error.type) when ctx.error is set.
4. POST `{ misqualified { id label } }` to the GraphQL endpoint (SigV4-signed).
5. Read errors[0].message: it is 'RDSHttp:{"message":"ERROR: missing FROM-clause entry for table \"widgets\"; SQLState: 42P01"}' and must be 'RDSHttp:{"message":"ERROR: missing FROM-clause entry for table \"widgets\"; Position: 14; SQLState: 42P01"}', where 14 is the 1-based offset of the qualifier in the generated SQL.

Or simply replay the check in trace_ids.
