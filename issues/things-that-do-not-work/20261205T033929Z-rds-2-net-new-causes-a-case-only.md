Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.modify-db-parameter-group-binlog-row-image-casing-preserved rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.modify-db-parameter-group-binlog-row-image-casing-preserved|run#10|AssertionError|assert lower == "full", f"stored value after sending 'full' was {lower!r}, expected 'full'"
Issue-Key: rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte|_rows#7|SyntaxError|cur = conn.execute(sql, params)
Issue-Commit: 6d33042255db760cddf5b7ff7cee676c2262a503

# rds: 2 net-new causes — a case-only ModifyDBParameterGroup value change leaves the parameter with no user value at all, and the served PostgreSQL engine cannot parse the ARRAY[...] constructor

> _Note: this issue was identified against the code base at commit `6d33042255db760cddf5b7ff7cee676c2262a503`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ModifyDBParameterGroup

## Description
Two net-new root causes on the RDS control plane and data plane, found by replaying simparity-behavioral-aws-v1 against the emulator built from this checkout. Neither check was stub-blocked and neither was reported OWNED by an open issue.

=== Cause 1 of 2: a ModifyDBParameterGroup value that differs from the stored one only in case is not recorded as the user value ===
AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json) models ModifyDBParameterGroup with required DBParameterGroupName and Parameters (ParametersList of Parameter{ParameterName, ParameterValue, ApplyMethod, Source, ...}) and DescribeDBParameters with the Source filter; Parameter$ParameterValue is documented only as "The value of the parameter" and Parameter$Source as "The source of the parameter value", so the model states no normalization of the submitted string. Recorded behavior only: a parameter value is stored exactly as sent and reported back exactly as sent — on a mysql8.0 DB parameter group, ModifyDBParameterGroup(binlog_row_image='FULL', ApplyMethod=immediate) makes DescribeDBParameters(Source='user') report that parameter with Source='user' and ParameterValue='FULL', and a following ModifyDBParameterGroup(binlog_row_image='full') makes the same read report Source='user' with ParameterValue='full'. Each modify leaves exactly one user row for the parameter, carrying the submitted casing.
Emulator: the first modify is right ('FULL' round-trips), but after the second modify, whose value differs from the stored one only in case, the parameter is ABSENT from every DescribeDBParameters(DBParameterGroupName=<group>, Source='user') page for the whole 30 s poll — the check's reader finds no row at all for binlog_row_image and returns None, so neither 'full' nor the previous 'FULL' is reported as a user value any more. Hypothesis: the submitted value is compared case-insensitively against the stored (or engine-default) value, judged unchanged, and the user row is dropped or reset instead of being overwritten with the submitted string.
Why: a client that writes a parameter and reads it back is told it has no user-set value for a parameter it just set, so configuration-drift tooling, CloudFormation-style read-after-write and any diff of user parameters against engine defaults sees the setting silently vanish; a deliberate case change is lost rather than stored.
Fix: the ModifyDBParameterGroup handler in the RDS crate and the user-parameter state it writes (services/service-com-amazonaws-rds-amazonrdsv19/src/ops/modify_db_parameter_group.rs and the parameter state projected by src/ops/describe_db_parameters.rs): store the submitted ParameterValue byte-for-byte, key the row by ParameterName only, and keep Source='user' for every parameter the request names regardless of how its value compares (case-insensitively or not) with the previous or default value.
Traces: rds.modify-db-parameter-group-binlog-row-image-casing-preserved. (The same check's later assertion — DescribeDBParameterGroups after DeleteDBParameterGroup answering DBParameterGroupNotFound with "DBParameterGroup not found: <name>" — is never reached, so it is not graded here.)

=== Cause 2 of 2: the served PostgreSQL engine refuses the ARRAY[...] constructor with a syntax error ===
AWS: recorded behavior only (PostgreSQL dialect served by a postgres DB instance; https://www.postgresql.org/docs/current/arrays.html). A postgres DB instance answers
  SELECT (ARRAY[10,20,30])[1], ARRAY[3,1,2] || 4, array_length(ARRAY[[1,2,3],[4,5,6]], 2), 2 = ANY(ARRAY[1,2,3]), (ARRAY[10,20,30])[4]
with exactly one row — 10, {3,1,2,4}, 3, true, NULL — i.e. 1-based subscripting, element concatenation with ||, array_length over a named dimension of a nested array, = ANY(array), and NULL (not an error) for an out-of-range subscript.
Emulator: the statement is refused by the served engine with a syntax error, SQLSTATE 42601, primary message 'syntax error at or near "[10, 20, 30]"' — the ARRAY constructor is not parsed at all. Everything the check asserts before this statement (numeric arithmetic and overflow 22003, 1/0 as 22012, timestamptz/interval arithmetic and rendering, jsonb ->/->>/#>>/@> and canonical output, 22P02 for malformed json) is served correctly, so array support is the single missing piece, and it also re-renders the offending token with spaces the submitted statement did not contain ('[10, 20, 30]' for 'ARRAY[10,20,30]') instead of quoting the text at the error position.
Why: any client using array columns, array literals or = ANY(...) against a postgres endpoint — ORMs, migrations, and the very common `id = ANY($1)` idiom — gets a syntax error from an engine that advertises itself as PostgreSQL, and the failure aborts the session's remaining work: the INSERT ... RETURNING / ON CONFLICT upsert, the GENERATED ALWAYS refusal (428C9), the WITH RECURSIVE series and tree walk and the text NULL/length assertions that follow in this check are never exercised.
Fix: the SQL frontend of the served PostgreSQL engine behind the RDS data plane — the parser/evaluator the rds crate stands up for a postgres DB instance (services/service-com-amazonaws-rds-amazonrdsv19/src/, or the shared engine crate it delegates to, vendor/engine): parse the ARRAY[...] constructor including nested forms, and implement subscripting (1-based, NULL outside the bounds), || concatenation with a scalar, array_length(arr, dim) and = ANY(arr); and word 42601 with the offending token as it appears in the submitted statement.
Traces: rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout (657/752 passed; rds 376/438).

Cause 1 — [mismatch] rds.modify-db-parameter-group-binlog-row-image-casing-preserved
  check_rds_modify_db_parameter_group_binlog_row_image_casing_preserved.py, run(), line 57:
    assert lower == "full", f"stored value after sending 'full' was {lower!r}, expected 'full'"
  AssertionError: stored value after sending 'full' was None, expected 'full'
  The reader (_describe_parameter) pages DescribeDBParameters(DBParameterGroupName=<group>, Source='user') and returns the entry whose ParameterName == 'binlog_row_image'; None means NO such entry on any page, polled for 30 s. The preceding assertion on 'FULL' passed, so the first modify did record Source='user' with ParameterValue='FULL'.
  Expected: DescribeDBParameters(Source='user') reports binlog_row_image with Source='user' and ParameterValue 'full' after the second modify (and 'FULL' after the first). Actual: no user row for the parameter at all.

Cause 2 — [error] rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte
  check_rds_pg_dialect_numeric_timestamptz_jsonb_arrays_returning_recursive_cte.py, _rows(), line 224: cur = conn.execute(sql, params)
  psycopg.errors.SyntaxError: syntax error at or near "[10, 20, 30]"
  Statement submitted: SELECT (ARRAY[10,20,30])[1], ARRAY[3,1,2] || 4, array_length(ARRAY[[1,2,3],[4,5,6]], 2), 2 = ANY(ARRAY[1,2,3]), (ARRAY[10,20,30])[4]
  Expected one row: (10, [3, 1, 2, 4], 3, True, None). Actual: SQLSTATE 42601 syntax error, with the offending token re-rendered as "[10, 20, 30]".
  The instance was created with Engine=postgres, reached available, and the psycopg connection to its published endpoint succeeded; all numeric, timestamptz/interval and jsonb assertions before this statement passed.

## Steps to Reproduce
Cause 1:
1. CreateDBParameterGroup(DBParameterGroupName=<name>, DBParameterGroupFamily=mysql8.0, Description=...).
2. ModifyDBParameterGroup(Parameters=[{ParameterName: binlog_row_image, ParameterValue: 'FULL', ApplyMethod: immediate}]); poll DescribeDBParameters(DBParameterGroupName=<name>, Source='user') until the entry reads Source='user', ParameterValue='FULL' (this works).
3. ModifyDBParameterGroup the same parameter with ParameterValue 'full' (differs only in case).
4. Page DescribeDBParameters(DBParameterGroupName=<name>, Source='user') again: the binlog_row_image entry is gone entirely, where AWS reports it with ParameterValue='full'.

Cause 2:
1. CreateDBInstance(Engine=postgres, Port=5432, with a DB name and master user) and poll until DBInstanceStatus=available.
2. Connect to Endpoint.Address:Endpoint.Port with a PostgreSQL client (psycopg) as the master user.
3. Execute: SELECT (ARRAY[10,20,30])[1], ARRAY[3,1,2] || 4, array_length(ARRAY[[1,2,3],[4,5,6]], 2), 2 = ANY(ARRAY[1,2,3]), (ARRAY[10,20,30])[4]
4. Observe SQLSTATE 42601 'syntax error at or near "[10, 20, 30]"' where PostgreSQL returns the single row (10, {3,1,2,4}, 3, t, NULL).
