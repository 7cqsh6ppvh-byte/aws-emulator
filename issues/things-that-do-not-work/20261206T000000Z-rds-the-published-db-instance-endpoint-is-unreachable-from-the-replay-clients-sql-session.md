Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.rds-sql-connectivity-postgres-mysql
Issue-Key: rds.rds-sql-connectivity-postgres-mysql|_sql_roundtrip_with_retry#12|Timeout|time.sleep(2)
Issue-Commit: a258c8a07b820c5fe33b23fe1f39aafdc538887e

# rds: the replay client cannot dial the address a postgres or mysql DB instance publishes, so the two-engine native SQL round trip spends its whole budget in the connect-retry loop

> _Split out of `issues/things-that-now-work/20261203T162131Z-rds-2-net-new-causes-the-custom-db.md`, whose cause 1 (the custom DB-proxy-endpoint lifecycle never settling inside a bounded client budget) is fixed — the endpoint a caller adds to a proxy is now charged its span from the instant the proxy BECAME ready rather than from the call that read it, so `rds.db-proxy-endpoint-lifecycle` replays green. This report carries the ONE replay key of that issue that still does not pass, re-filed here so it is not recorded as working. Everything below is what that fix established about it; a later fixer starts from here rather than from scratch._

## Operation
DescribeDBInstances

## Description
The check `rds.rds-sql-connectivity-postgres-mysql` creates a `db.t3.micro` postgres and a
`db.t3.micro` mysql DB instance together (AllocatedStorage=20, DBName, master credentials,
`PubliclyAccessible=False`, a DB subnet group over private subnets, a VPC security group admitting
the runner on 5432/3306), polls both to `DBInstanceStatus` `available`, reads `Endpoint.Address`
and `Endpoint.Port` off each, and opens a native session on each to run `SELECT 1` and a
CREATE TABLE / INSERT / SELECT round trip. It is cut off by the 60 s harness cap inside
`_sql_roundtrip_with_retry` — the loop that retries the CONNECT every 2 s — so no session is ever
opened and none of its own assertions is reached.

What this fix established, and what a later fixer should NOT redo:

* The availability leg is not the problem. A standalone DB instance is provisioned from nothing, so
  it is charged one span from the call (`crate::state::provisioning_to`,
  `STATUS_TRANSITION_DELAY` = 300 ms) and reports `available` to the first or second read of a 2 s
  poll — far inside the check's own 1200 s budget.
* The data plane itself works, for both engines, behind `PubliclyAccessible=false`: nothing in the
  session path reads that member (`grep -rn publicly_accessible services/service-com-amazonaws-rds-amazonrdsv19/src`
  shows it on records and projections only). `tests/all/db_instance_sql_connectivity.rs` provisions
  a postgres, a mysql and a mariadb instance side by side in ONE region, polls each to `available`,
  opens a session on each published `Endpoint` over a REAL TCP connection (one in the clear, two
  upgraded in band to TLS) and round-trips a row, in under two seconds.
* What the replay cannot do is REACH that address. The published pair is the one the core says the
  resource's listener is dialable at (`src/state/data_plane/published_address.rs` ->
  `service_common::data_plane_addressing::listener_authority` -> `ResourceListener::authority()`),
  which is the operator-chosen bind interface — loopback by default — on an OS-assigned port. The
  same observation, with the client's own error, is recorded for Performance Insights in
  `20261120T153000Z-pi-rds-the-published-db-instance-endpoint-is-unreachable-from-the-replay-client.md`:
  `pymysql.err.OperationalError: (2003, "Can't connect to MySQL server on '127.0.0.1' ([Errno 111]
  Connection refused)")`, while an in-process client on that same address is served. A connect that
  is refused from outside the process is exactly what a 2 s retry loop turns into a hang.

Blocked by: `vendor/server/src/listeners.rs` — `bind_std`/`bind_tokio` (lines 67-107) bind every
resource listener on the ONE operator-chosen interface at an OS-assigned port, and
`ResourceListener::host()`/`port()`/`authority()` (lines 718-740) are the only address a service
crate can publish for it. A service crate cannot bind elsewhere, cannot ask for the engine's own
port, and must not announce an authority the core did not bind — the project's data-plane guidance
fixes the published pair at `listener.host()`/`listener.port()` precisely so that no control plane
announces an endpoint nothing serves. So the address a client outside this process can dial cannot
be produced from inside the service crate.

REQUIRED CORE CHANGE: let a service open a resource listener on an address a client OUTSIDE this
process can dial — a per-resource loopback alias, a published host name, or the emulator's own
reachable interface with a forwarded port — and report that address back through
`ResourceListener`. Then the control plane can publish an endpoint the replay client reaches, and
this check, and every other data-plane check that dies at its connect, can be graded.

The same blocker is carried for other rds checks by
`20261118T181500Z-rds-the-published-endpoint-of-a-served-engine-is-the-core-listeners.md` (its
cause 1 and cause 4, the latter being this same check seen from a different replay key) and by the
Performance Insights report above; this report exists so THIS key is not recorded as working while
that core change is outstanding.

## Evidence
[mismatch] rds.rds-sql-connectivity-postgres-mysql — Error: Check timed out after 60.0s
  expected: both instances report `DBInstanceStatus` 'available' with a non-empty `Endpoint.Address`
  and `Endpoint.Port`, and a native session to each (psycopg to 5432, pymysql to 3306, else the
  engine's CLI) completes `SELECT 1` and the CREATE TABLE / upsert / SELECT round trip returning
  'sim2real'.
  actual: no response divergence observed; the check was cut off at the cap while still inside
  `_sql_roundtrip_with_retry` (`time.sleep(2)`, budget 180 s, retried on a connection error). It
  raised NEITHER of its own assertions — not "DB instance <id> (<engine>) did not reach 'available'
  in time" nor "could not complete SQL round-trip to <engine> endpoint <host>:<port> within 180s" —
  so no terminal `DBInstanceStatus` was reported and no refusal was served: the connect simply never
  succeeds from the replay client.

## Steps to Reproduce
1. `CreateDBSubnetGroup` over the private subnets; `CreateDBInstance(Engine=postgres, ...,
   PubliclyAccessible=False, DBSubnetGroupName=<group>)` and the same for `Engine=mysql`, both
   issued before any wait.
2. Poll `DescribeDBInstances` for each at a 2 s interval — each reports `available` within a couple
   of polls — then read `Endpoint.Address` / `Endpoint.Port`. Observe `127.0.0.1:<OS-assigned port>`.
3. From the replay client, open a session on each address: the connect is refused, so the check's
   retry loop never ends.
4. From inside the emulator process, open a session on the same two addresses and round-trip a row:
   it is served (`services/service-com-amazonaws-rds-amazonrdsv19/tests/all/db_instance_sql_connectivity.rs`).
