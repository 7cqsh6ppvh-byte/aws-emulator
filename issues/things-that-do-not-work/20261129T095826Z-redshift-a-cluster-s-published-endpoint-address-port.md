Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer
Issue-Key: redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer|_pg_connect#33|TimeoutError|raise TimeoutError(f"Postgres-wire session to {host}:{port}: the run budget ended first; not graded") from last
Issue-Commit: f5c1e73006ec5e598e8ad2065ef08f64fd4623c8

# redshift: a cluster's published Endpoint.Address/Port accepts no PostgreSQL session from another process, so GetClusterCredentials' DbGroups scoping can never be observed at the SQL layer

> _Note: this issue was identified against the code base at commit `f5c1e73006ec5e598e8ad2065ef08f64fd4623c8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetClusterCredentials

## Description
Cause 1 of 1: the pair a cluster publishes in `Cluster$Endpoint` is not an address the emulator accepts a PostgreSQL-wire connection on, so a check that authenticates two GetClusterCredentials temporary credentials against the cluster and compares what each is allowed to read never gets past the TCP connect. Failing check id: redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer.

AWS: Smithy: `Endpoint$Address` is "The DNS address of the Cluster" and `Endpoint$Port` is "The port that the database engine is listening on" (com.amazonaws.redshift#Endpoint); `GetClusterCredentialsMessage$DbUser`/`$AutoCreate`/`$DbGroups` state that AutoCreate creates the named database user with PUBLIC permissions and that DbGroups lists "the names of existing database groups that the user named in DbUser will join for the current session" — so a credential issued WITHOUT the group that was GRANTed USAGE on a schema must authenticate and then be refused by the database with SQLSTATE 42501 (insufficient_privilege) and the PostgreSQL error line `ERROR:  permission denied for schema <schema>` (fixed text `ERROR:  permission denied for schema `, variable part = the schema name from the request's SQL), while the in-group credential reads the row; adding the membership with ALTER GROUP makes the identical SELECT succeed. Reaching any of that requires that the published Address/Port pair is one the engine answers on.

Emulator: DescribeClusters publishes `Endpoint.Address`/`Endpoint.Port` (recorded here as 127.0.0.1 and the configured/default 5439), but nothing in this process binds that port for out-of-process clients, so psycopg's connect to that exact pair is refused on every retry for the whole connect budget and the check dies in `_pg_connect` with `TimeoutError: Postgres-wire session to 127.0.0.1:5439` before the first statement. The DbGroups authorization behaviour is therefore unverifiable, and none of the 42501 refusal, its message, or the restore-after-ALTER-GROUP step is ever exercised.

Note: the open issue 20261128T090000Z-redshift-the-cluster-endpoint-publishes-a-port-the-core-does-not-bind.md describes this same published-vs-bound port cause, but it does NOT carry this check's replay key (its Issue-Trace-Ids list the seven native-SQL/credential checks only), so this check is filed here so it is re-replayed; it is not a new cause beyond the one that report names. The port value in the recording (5439) is the documented default — the requirement is that whatever Address/Port the control plane publishes is a pair the emulator accepts a session on, not that value specifically.

Why: a client does exactly what this check does — read Endpoint.Address/Port from DescribeClusters, mint a temporary credential with GetClusterCredentials, and connect. Against the emulator every such client gets a connection refusal from an address the emulator itself advertised as available, so no credential/group authorization logic can be exercised or trusted.

Fix: the cluster endpoint publication and its SQL data plane — the Endpoint derivation for DescribeClusters/CreateCluster and the listener the cluster's SQL plane is opened on must agree, so the advertised pair is bound; then GetClusterCredentials' DbGroups membership must be applied to the cluster-local principal the SQL layer authorizes against, so an out-of-group user is refused SQLSTATE 42501 with the schema-naming message and an in-group user reads the table.

Traces: redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer (error: TimeoutError: Postgres-wire session to 127.0.0.1:5439, raised from the repeated connect failure in the check's `_pg_connect` retry loop).

## Evidence
Expected (AWS): DescribeClusters on an available cluster returns Endpoint{Address, Port}; a PostgreSQL connection to that pair succeeds for a GetClusterCredentials DbUser/DbPassword; the in-group credential SELECTs the seeded row [(1, 'seed')]; the out-of-group credential authenticates and the SELECT is refused with SQLSTATE 42501 and the line `ERROR:  permission denied for schema <schema>`; after `ALTER GROUP <group> ADD USER "<db user>"` the identical SELECT returns [(1, 'seed')].

Actual (emulator): the connect to the published pair never completes. The check fails in _pg_connect with `TimeoutError: Postgres-wire session to 127.0.0.1:5439` (psycopg connection refused on every attempt for the full connect budget), before any statement is sent. 127.0.0.1 and 5439 are this run's host and the documented default port; the defect is that the advertised pair is not bound, not those values.

## Steps to Reproduce
1. Boot the emulator. CreateCluster a single-node Redshift cluster and wait for `available`.
2. DescribeClusters and read Endpoint.Address and Endpoint.Port.
3. Over the Data API, CREATE GROUP g, CREATE SCHEMA s, CREATE TABLE s.t(id INT, v VARCHAR(16)), INSERT (1,'seed'), GRANT USAGE ON SCHEMA s TO GROUP g, GRANT SELECT ON s.t TO GROUP g.
4. GetClusterCredentials twice with AutoCreate=true: once with DbGroups=[g], once with no DbGroups.
5. From a separate process, open a PostgreSQL connection to the Address/Port from step 2 with each credential: the connect is refused (no listener on the published port), so neither the in-group read nor the expected SQLSTATE 42501 `permission denied for schema s` refusal can be observed.
6. Re-replay redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer once the published pair is bound and DbGroups is enforced by the SQL layer.
