Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift.rsql-ddl-dml-readback-visible-to-a-second-session redshift.rsql-not-null-violation-rejected redshift.rsql-distkey-changes-the-join-plan redshift.redshift-native-sql-rollback-leaves-only-the-committed-rows redshift.get-cluster-credentials-temporary-scoped-access redshift.redshift-native-sql-null-into-a-not-null-column-rejected-and-the-row-absent redshift.rsql-transaction-rollback-leaves-no-row
Issue-Shape-Id: com.amazonaws.redshift#RedshiftServiceVersion20121201
Issue-Key: redshift.rsql-ddl-dml-readback-visible-to-a-second-session|_connect#6|Timeout|time.sleep(2)
Issue-Key: redshift.rsql-not-null-violation-rejected|_connect#6|Timeout|time.sleep(2)
Issue-Key: redshift.rsql-distkey-changes-the-join-plan|_connect#8|Timeout|time.sleep(2)
Issue-Key: redshift.redshift-native-sql-rollback-leaves-only-the-committed-rows|_connect#6|Timeout|time.sleep(interval_s)
Issue-Key: redshift.get-cluster-credentials-temporary-scoped-access|_pg_connect#20|OperationalError|conn = psycopg.connect(host=host, port=int(port), user=user, password=password,
Issue-Key: redshift.redshift-native-sql-null-into-a-not-null-column-rejected-and-the-row-absent|_connect#6|Timeout|time.sleep(interval_s)
Issue-Key: redshift.rsql-transaction-rollback-leaves-no-row|_connect#8|Timeout|time.sleep(2)

# redshift: a cluster publishes `Endpoint.Port` as the port its configuration names, which is not a port the core binds, so no client outside this process can open a session on the endpoint it published

> _Split out of `issues/things-that-now-work/20261121T211635Z-redshift-cluster-native-sql-endpoint-7-net-new.md`, whose seven causes — `version()`, `PG_TABLE_DEF`, `information_schema.columns`, `current_user`, the `DISTSTYLE`/`DISTKEY`/`SORTKEY` clauses and the catalogue that reports them, the `XX000` / `code: 8007` refusal of a null into a `NOT NULL` column, and the per-session transaction — are implemented in the crate and pinned by `tests/all/cluster_engine_sql_surface.rs`, `tests/all/cluster_table_storage_catalogue.rs` and `tests/all/cluster_session_transactions.rs`. This report carries the replay keys of those seven checks, which still do not pass: every one of them now fails BEFORE its first statement, on the TCP connect to the address the control plane published. It is re-filed here so they are not recorded as working while the core change below is outstanding._

## Operation
DescribeClusters (the `Cluster$Endpoint` it publishes, and the cluster SQL data plane behind it)

## Description
`Endpoint$Address` is "the DNS address of the cluster" and `Endpoint$Port` "the port that the
database engine is listening on" (`smithy_query(query="shape", shape="Endpoint")`), and
`CreateClusterMessage$Port` is "the port number on which the cluster accepts incoming connections.
Default: 5439". A client reads the pair and opens a PostgreSQL session there.

This emulator serves that endpoint on a listener the CORE opens
(`services/common/src/sql_wire_planes.rs`, `open_sql_wire_plane_published_on`), and the core
assigns the port from its own range. `Endpoint.Port`, however, reports the port the cluster was
CONFIGURED with — the request's `Port`, or the documented default 5439
(`services/service-com-amazonaws-redshift-redshiftserviceversion20121201/src/state/derived.rs`,
`cluster_endpoint`) — because that is the value the wire corpus records
(`issues/things-that-now-work/20261122T081123Z-redshift-reports-generated-values-instead-of-the-request.md`,
cause 1). The configured port is recorded as a second address the plane answers at, but only in the
register an IN-PROCESS client of this emulator resolves
(`services/common/src/dialable_data_planes.rs`): no socket is bound on it. So a client in another
process — which is what every behavioural check is — dials `127.0.0.1:5439` and is refused.

The two requirements cannot both hold from inside a service crate, and this is the same cause the
open rds report `20261118T181500Z-rds-the-published-endpoint-of-a-served-engine-is-the-core-listeners.md`
carries as its cause 1 (that service resolved it the other way: it publishes the core's own port,
and its divergence is in the port VALUE).

Blocked by: `vendor/server/src/listeners.rs` — `bind_std`/`bind_tokio` (lines 67-107) bind every
resource listener on the one operator-chosen interface at a port the OS or the core's own range
assigns, `Listeners::tcp_plaintext` (line 230) takes no requested port, and
`ResourceListener::host()`/`port()` (lines 718-723) are the only address a service can publish.
REQUIRED CORE CHANGE: let a service open a listener at a REQUESTED port (and, for the neighbouring
rds cause, on a per-resource loopback alias), so a cluster can be dialled at the pair its control
plane publishes. Then `Endpoint` can carry AWS's own values and still be an address that answers.

## Evidence
Replay of the seven checks above, with the SQL surface they were filed for already implemented:

  redshift.get-cluster-credentials-temporary-scoped-access — OperationalError: connection failed:
  connection to server at "127.0.0.1", port 5439 failed: Connection refused. Is the server running
  on that host and accepting TCP/IP connections?

  The other six — Check timed out after 60.0s, inside the check's own `_connect` retry loop, which
  is the same refusal seen from a client that retries.

(The port in those sentences is the published default; a cluster created with a `Port` of its own is
refused on that port instead. The requirement is that whatever `Endpoint.Address`/`Endpoint.Port`
the emulator publishes is a pair it accepts a PostgreSQL connection on.)

## Steps to Reproduce
1. Boot the emulator. `CreateCluster` a single-node cluster, wait for `available`, and read
   `Endpoint.Address` and `Endpoint.Port` from `DescribeClusters` (`127.0.0.1` and `5439`).
2. From ANOTHER process, open a TCP connection to that pair: it is refused.
3. Read the port the core bound for that cluster
   (`StoredCluster::endpoint_plane`'s `OpenedSqlPlane::endpoint()`): a connection to THAT port is
   accepted and serves the whole Redshift SQL surface — `SELECT version()` naming Amazon Redshift,
   `PG_TABLE_DEF`, `information_schema.columns`, `SELECT current_user`, a `CREATE TABLE … DISTSTYLE
   KEY DISTKEY(…) SORTKEY(…)` whose keys the catalogue reports, the `XX000` refusal with its
   `code: 8007` detail, and a per-session `BEGIN`/`ROLLBACK`.
4. Re-replay every check id in `Issue-Trace-Ids` once the published pair is one the emulator binds.
