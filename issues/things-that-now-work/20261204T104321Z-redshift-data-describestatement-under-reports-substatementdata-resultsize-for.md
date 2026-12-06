Issue-Source: trace-sweep-divergence
Issue-Trace: redshiftserverless-data-api-batch-sql-round-trip
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: redshiftserverless-data-api-batch-sql-round-trip
Issue-Shape-Id: com.amazonaws.redshiftserverless#RedshiftServerless
Issue-Key: redshift-data|DescribeStatement|2xx->2xx|$.SubStatements[*].ResultSize
Issue-Commit: 4267f6598fac7ac1fd3d582cbefbd58fc9998cad

# redshift-data DescribeStatement under-reports SubStatementData.ResultSize for a batch statement that returned rows

> _Note: this issue was identified against the code base at commit `4267f6598fac7ac1fd3d582cbefbd58fc9998cad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStatement

## Description
Cause 1 of 1: DescribeStatement on a BatchExecuteStatement submission reports a SubStatements[n].ResultSize that is smaller than the size AWS reports for the same returned result set. Fixture redshiftserverless-data-api-batch-sql-round-trip, step task#3: every other member of the response (status 200, the batch's Status, each sub-statement's Id/Status/ResultRows/HasResultSet) matched; only $.SubStatements[2].ResultSize diverged, so the row set itself is right and only its byte accounting is wrong.

AWS: Smithy (com.amazonaws.redshiftdata) models SubStatementData.ResultSize and DescribeStatementResponse.ResultSize as Long (default 0), documented as "The size in bytes of the returned results. A -1 indicates the value is null." The model states no formula for that byte count, so beyond the member's type and meaning this is recorded behavior only: the recording of this batch's third statement (the one whose result set the step's ResultRows also describes) reports ResultSize = 47 bytes for exactly the rows the emulator itself returned. The recorded response is a 200 with no error, so there is no status/code/message requirement in play here — the requirement is that the byte count reported for a returned result set is the size AWS reports for that same result set, not a smaller emulator-internal accounting of it.

Emulator: the same step answers 200 and reports $.SubStatements[2].ResultSize = 38 for the same result — 9 bytes short of the recorded 47 — while ResultRows for that sub-statement matches. The value comes from the statement record's result_size, filled from the execution's result_size, which is computed in services/service-com-amazonaws-redshiftdata-redshiftdata/src/state/result_size.rs::result_size(&records): per row, a 2-byte CRLF record terminator, one 1-byte separator between neighbouring values, and per value 2 delimiter bytes plus the length of value_text(field). Hypothesis: that accounting deliberately excludes the column-name header the real result carries — the module's own doc states "The column names are described once, ahead of the rows rather than in a record, so they are no part of it" — and the missing 9 bytes are exactly one more record of that shape (2 CRLF + separators + 2 delimiters per name + the names' characters) for this result's column list; a second, equally consistent reading is that a value's text form (value_text) is shorter than the text the warehouse prints for one of this result's columns (for example an exact-numeric, timestamp or boolean rendering). Either reading is the defect to close; what is established by the recording is only that the number reported is 38 where AWS reports 47 for the same rows.

Why: ResultSize is a required output member clients use as the size of the payload they are about to fetch — sizing buffers before GetStatementResult/GetStatementResultV2, deciding whether to page or to spool a result to disk, charging or logging bytes returned, and asserting that a batch's n-th statement returned data at all. A client relying on AWS's number gets a figure that is consistently low for the same rows, so capacity decisions made from it under-provision, and any client that compares ResultSize against a byte threshold, or cross-checks it against the bytes it actually reads back from GetStatementResult, takes a branch it would not take against AWS. Because the error is in the per-result accounting rather than in the rows, it is silent: nothing else in the response hints that the figure is wrong.

Fix: redshift-data's result-size accounting in the statement state — services/service-com-amazonaws-redshiftdata-redshiftdata/src/state/result_size.rs (result_size(), value_text() and the per-record/per-value constants it sums) and the Execution/Statement record that carries that number through to DescribeStatement's SubStatementData serialisation in src/ops/describe_statement.rs::sub_statement_data. The same accounting feeds the top-level DescribeStatementResponse.ResultSize for a single ExecuteStatement, so fixing it in one place has to keep both reads consistent.

Traces: redshiftserverless-data-api-batch-sql-round-trip#task#3 ($.SubStatements[2].ResultSize). Related but NOT covering this: open issue 20261130T080036Z-redshift-data-describestatement-reports-a-duration-that-does.md is about DescribeStatement.Duration, a different member and a different computation; open issue 20261202T092524Z-redshift-data-2-net-new-causes-pg-tables.md covers catalog contents and a SUPER column's Field member, neither of which is the size accounting.

## Evidence
Replay divergence (verdict: mismatch), service redshift-data, operation DescribeStatement, fixture redshiftserverless-data-api-batch-sql-round-trip, step task#3, expected_status 200 / actual_status 200:

  $.SubStatements[2].ResultSize: value_mismatch (expected 47, got 38)

Expected (recorded AWS response): the third sub-statement of the batch reports ResultSize = 47 for the result set it returned.
Actual (emulator): the same sub-statement reports ResultSize = 38 for the same result set; the delta is 9 bytes.

Everything else in the step matched, including the sub-statement's ResultRows and HasResultSet, so the divergence is confined to the byte figure and not to the rows it is a size of. 47 and 38 are this fixture's values for this one result set, not a universal requirement: the requirement is that the byte count reported equals the size AWS reports for whatever rows the statement returned.

Smithy cited: SubStatementData.ResultSize -> Long (default 0), doc "The size in bytes of the returned results. A -1 indicates the value is null."; DescribeStatementResponse.ResultSize -> Long (default 0), same doc; SubStatementData.ResultRows -> Long (default 0) (matched). Emulator code cited: src/state/result_size.rs (result_size, value_text, VALUE_DELIMITER_BYTES=2, VALUE_SEPARATOR_BYTES=1, RECORD_TERMINATOR_BYTES=2), src/state.rs (Execution.result_size set from result_size(&records)), src/ops/describe_statement.rs::sub_statement_data (result_size: sub_statement.result_size()).

## Steps to Reproduce
1. Boot the emulator and replay fixture redshiftserverless-data-api-batch-sql-round-trip from trace set simparity-wire-aws-v1.
2. The fixture creates/uses a Redshift Serverless workgroup and submits one redshift-data BatchExecuteStatement whose statements include one that returns a result set (the third statement of the batch).
3. At step task#3, call DescribeStatement with the batch's Id and read SubStatements[2].
4. Observed: SubStatements[2].ResultSize = 38 while SubStatements[2].ResultRows matches the recording.
   Expected: ResultSize = 47, i.e. the size in bytes AWS reports for the rows that statement returned (9 bytes more than the emulator's accounting for the identical rows).
5. Cross-check by fetching the same statement's rows with GetStatementResult: the reported ResultSize must be the size of the returned result as AWS measures it, consistently for a single ExecuteStatement and for each entry of a batch's SubStatements.
