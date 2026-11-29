Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.serverless-v2-open-connection-blocks-auto-pause rds.storage-autoscaling-triggers-on-usage-threshold
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.serverless-v2-open-connection-blocks-auto-pause|_sql_rows#18|OperationalError|cur.execute(statement)
Issue-Key: rds.storage-autoscaling-triggers-on-usage-threshold|_fill_storage_with_retry#20|Timeout|time.sleep(15)
Issue-Commit: 616e510b6c9fc5a742ae081415d2f4cf49efcb62

# rds: 2 data-plane causes still open — an idle Aurora Serverless v2 session is severed by the core's own idle sweep, and no client can fill an instance's storage far enough for autoscaling to fire

> _Note: these two causes were filed with five others in
> `20261123T041052Z-rds-7-net-new-causes-a-copied-snapshot.md`. The other five are fixed
> (the copied snapshot's `KmsKeyId`, the two refusal sentences, the postgres engine-version
> catalogue and the session time zone), so they moved to `issues/things-that-now-work/`;
> these two still fail and are re-filed here so they are not recorded as working. Each
> carries the Issue-Key of the recorded unit that still diverges._

## Operation
CreateDBCluster

## Description

=== Cause 1 of 2: an Aurora Serverless v2 PostgreSQL session is dropped mid-statement — the TLS stream closes without a close_notify ===
AWS: an Aurora Serverless v2 PostgreSQL cluster accepts a session at its endpoint and holds it
open; while a connection is open the cluster does not auto-pause, so a statement issued after
the `SecondsUntilAutoPause` floor (300 s) has elapsed still succeeds on that same session.
Emulator: the session is established but a later `cur.execute(...)` fails with
`psycopg.OperationalError: consuming input failed: SSL error: unexpected eof while reading`.
Why: a client that keeps a pooled connection open loses it without a protocol-level close, and
the documented "an open connection blocks auto-pause" guarantee is inverted.
Where it is: NOT the auto-pause state of this service, which already treats a cluster with any
open session as not idle and resumes a paused one on the next login
(`services/service-com-amazonaws-rds-amazonrdsv19/src/state/serverless_capacity.rs`,
`settle_idle_clocks`). The connection is closed by the CORE: `vendor/server/src/listener_guard.rs:42`
sets `IDLE_TIMEOUT_SECS = 300`, and `vendor/server/src/listeners.rs:234` — `tcp_plaintext`, the
constructor an in-band-TLS wire has to use so the handler sees the client's `SSLRequest` — passes
that constant to `serve_native` with no way to override it, so `idle_elapsed` drops any connection
that has made no byte of progress for 300 s. No handler-side change can prevent it: the PostgreSQL
protocol has no server-initiated keepalive, and writing unsolicited traffic to defeat the sweep
would be protocol noise no real server sends.
Fix: the core needs a `Listeners::tcp_plaintext_with_idle` (or a raised/disabled idle sweep for a
native listener whose protocol holds long-lived sessions); the data plane here can then keep an
idle session open for as long as the client holds it. Until then this is a vendor blocker.
Traces: rds.serverless-v2-open-connection-blocks-auto-pause.

=== Cause 2 of 2: a client cannot fill an instance's storage far enough for autoscaling to fire ===
AWS: with `MaxAllocatedStorage` set above `AllocatedStorage`, RDS autoscales storage once free
space crosses the documented threshold (10% free), raising `AllocatedStorage` and passing the
instance through `storage-optimization`.
Emulator: the check fills the instance over the wire and then waits for the raised
`AllocatedStorage`; nothing changes and the check is ended by its budget
(`Error: Check timed out after 600.0s`, inside its own fill-and-retry loop).
Where it is: the trigger itself is implemented and tested — the published condition (less than
10% free, held for five minutes, past the six-hour cooldown), the published increment and the
raise written on the settle path (`src/state/storage_autoscaling.rs`,
`tests/all/storage_autoscaling.rs`). What is missing is that the storage a client can actually
fill and the storage the condition is measured against are different quantities: each database of
this data plane runs under a 16 384-page ceiling (`src/state/data_plane/sql_engine.rs`,
`MAX_DATABASE_PAGES`, ~64 MiB) while `AllocatedStorage` counts gibibytes, so `stored_bytes` can
never reach 90% of a 20 GiB allocation however much a client writes.
Fix: make the storage an instance HAS in this process the same quantity the low-storage condition
measures — a per-instance engine capacity derived from (and bounded well below) its
`AllocatedStorage`, which the raise then grows, so a client that fills its database crosses the
published threshold and the write that would have failed succeeds after the raise. The condition,
the window, the cooldown and the increment above stay exactly as they are. This is inside this
service crate, so it is neither a vendor nor a platform blocker — it is unimplemented capability.
Traces: rds.storage-autoscaling-triggers-on-usage-threshold.

## Evidence
Cause 1: `psycopg.OperationalError: consuming input failed: SSL error: unexpected eof while reading`,
raised from `cur.execute(statement)` on an already-established session held idle past 300 s.
Cause 2: `Error: Check timed out after 600.0s`, with the instance's `AllocatedStorage` never rising
above its initial value.

## Steps to Reproduce
Cause 1: CreateDBCluster(Engine=aurora-postgresql) with ServerlessV2ScalingConfiguration
SecondsUntilAutoPause=300 and a writer member, poll to available, open a PostgreSQL session, hold it
idle ~360 s, then issue a statement on the SAME session — it must succeed rather than fail with an
SSL EOF.
Cause 2: CreateDBInstance(Engine=postgres, AllocatedStorage=20, MaxAllocatedStorage=<higher>), poll
to available, fill the database over the wire until less than a tenth of the instance's storage is
free, then poll DescribeDBInstances for a raised `AllocatedStorage`.
