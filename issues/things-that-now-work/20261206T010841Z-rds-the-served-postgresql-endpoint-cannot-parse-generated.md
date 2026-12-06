Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte rds.rds-sql-connectivity-postgres-mysql
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte|_rows#7|SyntaxError|cur = conn.execute(sql, params)
Issue-Key: rds.rds-sql-connectivity-postgres-mysql|_mysql_roundtrip_driver#12|Timeout|conn.close()
Issue-Commit: 6d0e5be4921813092a0f292b44baf742b4b1182e

# rds: the served PostgreSQL endpoint cannot parse GENERATED ALWAYS AS IDENTITY, and the two-engine private-subnet SQL connectivity flow never completes (2 causes)

> _Note: this issue was identified against the code base at commit `6d0e5be4921813092a0f292b44baf742b4b1182e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDBInstance

## Description
Two net-new causes in the data plane the RDS emulator serves behind a DB instance endpoint. Both are grounded in failing behavioral checks of this run; neither is marked ALREADY FILED or OWNED by the suite.

=== Cause 1 of 2: a PostgreSQL identity column (`GENERATED ALWAYS AS IDENTITY`) is refused as a syntax error ===
AWS: an RDS `postgres` DB instance serves PostgreSQL, where an identity column is declared `<col> <int type> GENERATED ALWAYS AS IDENTITY` (PostgreSQL 10 and later; this is the standard spelling RDS engines accept in place of a `serial`). `CREATE TABLE t (id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name TEXT UNIQUE NOT NULL, hits INT NOT NULL DEFAULT 0, parent INT)` succeeds, the column auto-assigns 1, 2, ... on insert, `INSERT ... RETURNING id` answers the assigned values, and an INSERT that supplies the column explicitly is refused with SQLSTATE `428C9` and the message `cannot insert a non-DEFAULT value into column "id"` — fixed text `cannot insert a non-DEFAULT value into column`, variable part the quoted COLUMN NAME taken from the statement (here `id`). The RDS Smithy model says nothing about SQL dialect (recorded/engine behavior only); the status/code above are the PostgreSQL error class the check asserts.
Emulator: the statement never reaches execution. The session's dialect pass hands it to the embedded engine, whose parser does not accept the clause, and the client gets back `psycopg.errors.SyntaxError: syntax error at or near "IDENTITY"`. Everything the same flow builds on the table is therefore unreached: `INSERT ... RETURNING`, `INSERT ... ON CONFLICT ... DO UPDATE`, the `428C9` refusal, and the `WITH RECURSIVE` walk over the parent column.
Why: a client that creates its schema the way every modern PostgreSQL migration tool does — Flyway/Liquibase/Alembic/an ORM emitting an identity column — cannot create a single table against this endpoint. DDL fails at connect-time bootstrap, so the application never starts; against real RDS it succeeds.
Why this is not covered by an existing issue: open issue `20261203T120000Z-rds-the-postgresql-endpoint-stores-a-timestamptz-as-text.md` is grounded in the SAME check but keyed on its earlier timestamptz assertion, and lists the identity/RETURNING/ON CONFLICT legs only under "Still to find". The check now runs PAST that point and fails here, so this is the next, distinct divergence and is filed rather than recorded as working.
Fix: the PostgreSQL branch of the session's dialect TRANSLATION — `services/service-com-amazonaws-rds-amazonrdsv19/src/state/data_plane/dialect.rs`, the same pass that already translates PostgreSQL's `::` cast and MySQL's auto-increment column declaration into the embedded engine's spelling. An identity column is the same kind of rewriting: the column declaration must be rendered in the form the engine parses, the generated values assigned on insert, and an explicitly supplied value for a `GENERATED ALWAYS` column refused with SQLSTATE 428C9 and the message above rather than passed through to the engine's parser.
Traces: rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte.

=== Cause 2 of 2: the postgres+mysql private-subnet SQL round-trip flow never reaches a verdict ===
AWS: `CreateDBInstance` for `postgres` and for `mysql` into a DB subnet group over the caller's own VPC private subnets, each with a VPC security group admitting the caller on 5432/3306, brings both instances to `available` with an `Endpoint.Address`/`Endpoint.Port`, and a native SQL session to each endpoint completes `SELECT 1`, a `CREATE TABLE`/`INSERT`/`SELECT` round-trip and sees its own row. Recorded behavior only — the model carries no timing or data-plane contract; the requirement is that both endpoints accept a session and round-trip a row.
Emulator: the check reaches no verdict at all — it is killed by its budget (`Check timed out after 60.0s`) with no response-level diagnosis, so no status, error code or message is available to quote. The stall is in the emulator's path, not in the check's design: the check has no unconditional wait, and in this SAME run the single-instance postgres flow (cause 1's check) provisioned an instance, reached `available`, opened a session and executed dozens of statements well inside the same budget. What is specific here is the two-engine flow — two instances created to overlap, security-group ingress in the run's own VPC, and a MySQL endpoint session — so the time is being spent either waiting for one of the two instances to report `available` or in the per-engine connect retry loop against an endpoint that does not accept a session.
Why: a client that stands up a postgres and a mysql instance side by side in its own private subnets and connects to both gets no working data plane for at least one of them, and no error either — the connect simply never succeeds, which a caller experiences as a hang rather than a refusal.
Fix: the DB instance provisioning-to-`available` transition and the endpoint listener accept path for a dual-engine create (the RDS crate's instance lifecycle state plus the engine data-plane listener that publishes and serves `Endpoint.Address`/`Port`), with attention to the MySQL-family endpoint, which the postgres-only flow does not exercise.
Traces: rds.rds-sql-connectivity-postgres-mysql.

## Evidence
Replay of the behavioral suite against the emulator built from this checkout (rds: 393/438 passed).

Cause 1 — [error] rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte:
  File "check_rds_pg_dialect_numeric_timestamptz_jsonb_arrays_returning_recursive_cte.py", line 224, in _rows
    cur = conn.execute(sql, params)
  psycopg.errors.SyntaxError: syntax error at or near "IDENTITY"
The statement being run is
  CREATE TABLE sim2real_dialect (id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name TEXT UNIQUE NOT NULL, hits INT NOT NULL DEFAULT 0, parent INT)
Expected: the CREATE TABLE succeeds; then `INSERT INTO ... (name) VALUES ('root'),('child') RETURNING id, name, hits` answers the auto-assigned ids in order, `ON CONFLICT (name) DO UPDATE` updates the existing row, and `INSERT INTO ... (id, name) VALUES (<n>, '<name>')` is refused with SQLSTATE 428C9 / `cannot insert a non-DEFAULT value into column "id"`. In that message `cannot insert a non-DEFAULT value into column` is fixed text and the quoted column name comes from the statement; the table name, row names and id values in this recording are the run's own and are not part of the requirement.
Actual: a parser-level SyntaxError on the CREATE TABLE, so none of the following legs executes.

Cause 2 — [mismatch] rds.rds-sql-connectivity-postgres-mysql:
  Error: Check timed out after 60.0s
Expected: both the postgres and the mysql instance reach `DBInstanceStatus=available` with a non-empty `Endpoint.Address`/`Endpoint.Port`, and a native SQL session to each completes `SELECT 1` plus a CREATE/INSERT/SELECT round-trip.
Actual: no verdict — the flow is still running when its budget expires; no HTTP status, error code or SQL error was returned to quote. Contrast within the same run: the single-instance postgres check above completed provisioning, connect and many statements inside the same 60s budget, so provisioning and the postgres connect path are not themselves slow.

## Steps to Reproduce
Cause 1:
1. `CreateDBInstance(Engine=postgres, DBInstanceClass=db.t3.micro, AllocatedStorage=20, MasterUsername=<u>, MasterUserPassword=<p>, DBName=<db>)`; poll `DescribeDBInstances` to `available`.
2. Open a PostgreSQL session on the reported `Endpoint.Address`/`Endpoint.Port`.
3. Run `CREATE TABLE t (id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name TEXT UNIQUE NOT NULL, hits INT NOT NULL DEFAULT 0, parent INT)` — observe `syntax error at or near "IDENTITY"` instead of success.
4. After it is served, continue with `INSERT INTO t (name) VALUES ('a'),('b') RETURNING id, name, hits`, `INSERT INTO t (name) VALUES ('a') ON CONFLICT (name) DO UPDATE SET hits = t.hits + 1 RETURNING id, hits`, and `INSERT INTO t (id, name) VALUES (9, 'forced')` (must be refused 428C9 / `cannot insert a non-DEFAULT value into column "id"`), then the `WITH RECURSIVE` walk over `parent`.

Cause 2:
1. `CreateDBSubnetGroup` over the caller's own VPC private subnets.
2. For each of `postgres` (5432) and `mysql` (3306): create a VPC security group in that VPC, authorize ingress for the caller on the engine's port, then `CreateDBInstance(Engine=<engine>, EngineVersion=<default from DescribeDBEngineVersions>, DBInstanceClass=db.t3.micro, AllocatedStorage=20, DBSubnetGroupName=<group>, DBName=<db>, PubliclyAccessible=false, VpcSecurityGroupIds=[<sg>])` — both creates issued before any wait, so provisioning overlaps.
3. Poll both instances to `available`, read each `Endpoint.Address`/`Endpoint.Port`, and open a native SQL session to each: `SELECT 1`, then CREATE TABLE / INSERT / SELECT the row back.
4. Observe that the flow does not complete: one of the two instances does not report `available`, or its endpoint does not accept a session, so the retry loop runs until the check's budget expires.
