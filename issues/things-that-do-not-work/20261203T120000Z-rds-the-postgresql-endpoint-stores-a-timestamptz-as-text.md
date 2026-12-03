Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte|run#7|AssertionError|assert got == [("2024-06-01 19:00:00+00",)], (
Issue-Commit: c1d9816a93b546c798cb32e942bf1201b389247e

# rds: the PostgreSQL endpoint stores a timestamptz as the text it was written in rather than as an instant, and the rest of the dialect leg — jsonb containment, array constructors, RETURNING / ON CONFLICT and WITH RECURSIVE — is still unreached

> _Split out of `issues/things-that-now-work/20261105T224225Z-rds-5-net-new-causes-the-postgresql-endpoint.md`, whose cause 3 this is the remainder of. That issue's own statements — the `::` cast, exact-decimal arithmetic, the `interval` type and the arithmetic over it, and the quantified array comparison `= ANY (…)` — are served and tested (`src/state/data_plane/pg_numeric.rs`, `src/state/data_plane/pg_expressions/`, `tests/all/engine_pg_expression_forms.rs`). What is below is what the same behavioural check reaches AFTER them, filed here so it is not recorded as working._

## Operation
CreateDBInstance

## Description
One cause, in the data plane a PostgreSQL DB instance endpoint serves: a value of a date or time type is held as the TEXT the client wrote rather than as the instant it denotes, so neither the type's own rendering nor anything built on it is right. The legs after it in the same check have not been observed yet, because the check stops at the first of them; they are listed so a fixer knows what the rest of that flow asks for.

=== Cause 1 of 1: a `timestamptz` value is the text the client wrote, not the instant it denotes ===
AWS: `timestamp with time zone` "stores the instant"; the value is held as a point in time and RENDERED in the session's own time zone, so a value written at one offset reads back at the session's offset — in a UTC session, `'2024-06-01 12:00:00-07'` reads back as `2024-06-01 19:00:00+00`. A cast to `date` or to `timestamp without time zone` likewise answers the fields of the type it names, not the text it was given.
Emulator: the cast to a date or time type is rendered for the embedded engine as a cast to TEXT (`src/state/data_plane/dialect.rs`, `engine_type`), so the value reaches the engine, and comes back, exactly as the client spelled it: the replay reads `2024-06-01 12:00:00-07` where AWS answers `2024-06-01 19:00:00+00`. For the same reason a column produced by such a cast is described to the client as `text` (OID 25) rather than under the type the cast named, so a driver decodes a string where it should decode an instant.
Why: every client that writes an instant at its own offset and reads it back — a migration, an ORM, a report — sees a different value from the one AWS answers, and cannot tell the session's zone from the value's. Nothing downstream of the type can be right either: `age`, `date_trunc`, an ordering over mixed offsets and the `EXTRACT` of a difference all read the value this holds.
Fix: the PostgreSQL date and time TYPES in the engine data plane — a cast to `timestamptz`/`timestamp`/`date`/`time` is the reading of its operand as a value of that type (the instant it denotes, rendered in the session's zone, reported under that type's own OID), which is where the reading `src/state/data_plane/pg_expressions/interval.rs` already has for an instant and its offset belongs. NOTE: the Data API reads the same stored text through another door (`tests/all/engine_exact_values_across_surfaces.rs` asserts `2026-10-23 12:34:56.789` for a column written as `'2026-10-23T12:34:56.789+00:00'::timestamptz`), so that surface's rendering has to be read together with this change. The shared reader in `services/common/src/sql_dialect_time.rs` (`epoch_seconds_of`, `split_offset`, `postgres_timestamp_text_in_zone`) is where the format table for it should live, so this crate carries no second copy.
Traces: rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte.

### Still to find, after the cause above
The same check continues past the assertion it now fails on, and none of these legs has been observed: `'{"a":1}'::jsonb @> '{"a":1}'` (the containment operator, which the embedded engine has no reading for), an ARRAY constructor read as a VALUE rather than as the elements of a comparison, `INSERT … RETURNING` and `INSERT … ON CONFLICT`, `WITH RECURSIVE`, and the two data errors the dialect leg is documented to refuse with — numeric field overflow (SQLSTATE 22003) and invalid input syntax for type json (22P02). A fixer should re-run the check after the cause above is served and work from the next divergence it reports rather than from this list.

## Evidence
Replay of `rds.pg-dialect-numeric-timestamptz-jsonb-arrays-returning-recursive-cte` against the emulator built from this checkout:
`AssertionError: timestamptz stores the instant and renders it in the session zone: [('2024-06-01 12:00:00-07',)]`, where the check asserts `[("2024-06-01 19:00:00+00",)]`. The offsets in those values are the recorded run's; the requirement is that the value read back is the same INSTANT rendered in the session's zone, not that any particular offset appears.

## Steps to Reproduce
1. `CreateDBInstance(Engine=postgres, MasterUsername=<u>, MasterUserPassword=<p>, DBName=<db>)`, poll to `available`, open a session on `DescribeDBInstances`' `Endpoint.Address`/`Port`.
2. `SET TIME ZONE 'UTC'`, then read a value written at another offset back as text — `SELECT ('2024-06-01 12:00:00-07'::timestamptz)::text` — and through a column: `CREATE TABLE t (at timestamptz)`, `INSERT INTO t VALUES ('2024-06-01 12:00:00-07')`, `SELECT at FROM t`. Both answer the text as written instead of `2024-06-01 19:00:00+00`, and the column is described under OID 25 rather than 1184.
3. Then continue through the dialect leg (`jsonb @>`, an array constructor, `INSERT … RETURNING`, `INSERT … ON CONFLICT`, `WITH RECURSIVE`, a `numeric(12,4)` overflow and an invalid `json` literal) and work from the first divergence that reports.
