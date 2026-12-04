Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift.get-cluster-credentials-temporary-scoped-access redshift.get-cluster-credentials-expiration-is-issuance-plus-duration-seconds redshift.get-cluster-credentials-with-iam-federation redshift.deploy-redshift-cluster-cfn-behavioral-connectivity redshift.redshift-sql-connectivity redshift.redshift-native-sql-null-into-a-not-null-column-rejected-and-the-row-absent redshift.redshift-native-sql-rollback-leaves-only-the-committed-rows redshift.rsql-ddl-dml-readback-visible-to-a-second-session redshift.rsql-distkey-changes-the-join-plan redshift.rsql-not-null-violation-rejected redshift.rsql-transaction-rollback-leaves-no-row
Issue-Shape-Id: com.amazonaws.redshift#RedshiftServiceVersion20121201
Issue-Key: redshift.get-cluster-credentials-temporary-scoped-access|_pg_connect#20|OperationalError|conn = psycopg.connect(host=host, port=int(port), user=user, password=password,
Issue-Key: redshift.get-cluster-credentials-expiration-is-issuance-plus-duration-seconds|run#11|Timeout|time.sleep(2)
Issue-Key: redshift.get-cluster-credentials-with-iam-federation|_sql_roundtrip#11|Timeout|time.sleep(2)
Issue-Key: redshift.deploy-redshift-cluster-cfn-behavioral-connectivity|_sql_roundtrip_with_retry#23|Timeout|time.sleep(2)
Issue-Key: redshift.redshift-sql-connectivity|_redshift_sql_roundtrip#15|Timeout|time.sleep(2)
Issue-Key: redshift.redshift-native-sql-null-into-a-not-null-column-rejected-and-the-row-absent|_connect#6|Timeout|time.sleep(interval_s)
Issue-Key: redshift.redshift-native-sql-rollback-leaves-only-the-committed-rows|_connect#6|Timeout|time.sleep(interval_s)
Issue-Key: redshift.rsql-ddl-dml-readback-visible-to-a-second-session|_connect#6|Timeout|time.sleep(2)
Issue-Key: redshift.rsql-distkey-changes-the-join-plan|_connect#8|Timeout|time.sleep(2)
Issue-Key: redshift.rsql-not-null-violation-rejected|_connect#6|Timeout|time.sleep(2)
Issue-Key: redshift.rsql-transaction-rollback-leaves-no-row|_connect#8|Timeout|time.sleep(2)
Issue-Commit: 88c4bacf47b67d18a963cd737a089cffb54f9d8c

# REOPENS: an available Redshift cluster still accepts no PostgreSQL-wire session at the Endpoint.Address/Port it publishes — every native-SQL check is refused at the socket or spends its connect budget

> _Note: this issue was identified against the code base at commit `88c4bacf47b67d18a963cd737a089cffb54f9d8c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeClusters

## Description
REOPENS 20261104T045922Z-redshift-publishes-a-cluster-endpoint-but-serves-no.md: its fix left the call refused.

Cause 1 of 1 — the endpoint an 'available' cluster publishes accepts no PostgreSQL-protocol connection.

AWS: Amazon Redshift's data plane speaks the PostgreSQL wire protocol. Once DescribeClusters reports ClusterStatus 'available' and a Cluster.Endpoint, a client opens a TCP session to Endpoint.Address on Endpoint.Port and authenticates (cluster admin MasterUsername/MasterUserPassword, or a GetClusterCredentials / GetClusterCredentialsWithIAM mint) against the cluster's DBName, then runs SQL. Smithy: Cluster.Endpoint -> com.amazonaws.redshift#Endpoint with Address ("The DNS address of the Cluster") and Port ("The port that the database engine is listening on"); the wire protocol itself is not modeled — recorded behavior only: a single-node cluster accepts TCP on the published port shortly after it reports 'available', and a login with a valid minted credential succeeds inside the credential's validity window, while a credential minted for another DbUser is refused with a Redshift 'IAM authentication failed' OperationalError rather than PostgreSQL's generic 'password authentication failed'.

Emulator: the control plane reports 'available' and publishes Endpoint.Address/Port (this run: the published port is 5439, Redshift's default), but nothing is listening there. A connect is answered with a TCP refusal — 'psycopg.OperationalError: connection failed: connection to server at "127.0.0.1", port 5439 failed: Connection refused / Is the server running on that host and accepting TCP/IP connections?' — and every check that retries the connect inside its own warm-up budget (180–600 s) never obtains a session and is killed by the harness ceiling ('Check timed out after 60.0s'). The host 127.0.0.1 is this environment's mapping of the published Address; the requirement is the published Address/Port pair, whatever it is, not that literal.

Why: the whole native data plane is unreachable, so nothing that depends on a SQL session can be exercised or relied on — DDL/DML round-trips and cross-session visibility, transaction commit/rollback semantics, NOT NULL enforcement and its SQLSTATE/message, DISTKEY-dependent join plans, and the SQL-layer identity a GetClusterCredentials / GetClusterCredentialsWithIAM mint authenticates as (including the negative case where one DbUser's password must not authenticate another DbUser). A client that creates a cluster, waits for 'available' and connects to exactly the endpoint the service handed it fails at the socket; a CloudFormation-deployed cluster that reaches CREATE_COMPLETE is equally unusable.

Fix: the cluster data plane — the service must bind a PostgreSQL-wire listener for the endpoint it advertises (address and port taken from that cluster's own Endpoint), authenticate the cluster's admin credential and GetClusterCredentials/GetClusterCredentialsWithIAM mints against the cluster's DBName, and must not advertise the endpoint (or report 'available') before that listener answers.

Traces: redshift.get-cluster-credentials-temporary-scoped-access carries the direct socket evidence (explicit 'Connection refused' on the published port); redshift.get-cluster-credentials-expiration-is-issuance-plus-duration-seconds, redshift.get-cluster-credentials-with-iam-federation, redshift.deploy-redshift-cluster-cfn-behavioral-connectivity, redshift.redshift-sql-connectivity, redshift.redshift-native-sql-null-into-a-not-null-column-rejected-and-the-row-absent, redshift.redshift-native-sql-rollback-leaves-only-the-committed-rows, redshift.rsql-ddl-dml-readback-visible-to-a-second-session, redshift.rsql-distkey-changes-the-join-plan, redshift.rsql-not-null-violation-rejected and redshift.rsql-transaction-rollback-leaves-no-row all spend their connect budget against the published endpoint and never get a session. Related open issues describe SQL-engine semantics once a session exists (20261121T211635Z-redshift-cluster-native-sql-endpoint-7-net-new.md, 20261122T064140Z-redshift-cluster-native-sql-endpoint-5-net-new.md, 20261122T160345Z-redshift-cluster-sql-engine-group-ddl-is-unparsed.md) and the port that is published (20261121T203056Z-cloudformation-iam-redshift-an-available-cluster-publishes-the.md); none of them covers the listener being absent at the endpoint that is advertised.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator (redshift: 178/197 passed).

Direct socket evidence — [error] redshift.get-cluster-credentials-temporary-scoped-access:
  File "check_redshift_get_cluster_credentials_temporary_scoped_access.py", line 245, in _pg_connect
    conn = psycopg.connect(host=host, port=int(port), user=user, password=password, ...)
  psycopg.OperationalError: connection failed: connection to server at "127.0.0.1", port 5439 failed: Connection refused
  Is the server running on that host and accepting TCP/IP connections?
The host/port are the emulator's own Cluster.Endpoint values (mapped through ctx.endpoint_host) for a cluster it had just reported 'available'; the check had already accepted the control-plane answers (DbUser 'IAMA:<user>', distinct DbPassword per mint, Expiration ≈ issuance + DurationSeconds) and failed only on the login.

Same cause, connect budget exhausted — these ten checks each (a) create or CFN-deploy a single-node cluster, (b) wait for ClusterStatus 'available' with a non-empty Endpoint.Address/Port, then (c) retry psycopg.connect (or psql) against that address/port inside a 180–600 s warm-up loop. None obtains a session; each ends "Error: Check timed out after 60.0s":
  redshift.get-cluster-credentials-expiration-is-issuance-plus-duration-seconds (asserts the 900 s expiry, then 'the temporary credentials were rejected for 180 s after issuance, within their validity')
  redshift.get-cluster-credentials-with-iam-federation
  redshift.deploy-redshift-cluster-cfn-behavioral-connectivity
  redshift.redshift-sql-connectivity
  redshift.redshift-native-sql-null-into-a-not-null-column-rejected-and-the-row-absent
  redshift.redshift-native-sql-rollback-leaves-only-the-committed-rows
  redshift.rsql-ddl-dml-readback-visible-to-a-second-session
  redshift.rsql-distkey-changes-the-join-plan
  redshift.rsql-not-null-violation-rejected
  redshift.rsql-transaction-rollback-leaves-no-row
Each of these checks imports its PostgreSQL driver before the first create precisely so a missing client fails as a runner error rather than a target mismatch, so the driver is present and the failure is the absent listener.

Expected: a TCP connect to the published Endpoint.Address:Endpoint.Port completes and a PostgreSQL startup/authentication exchange succeeds for the cluster admin credential and for a GetClusterCredentials mint (the 'IAMA:<user>' DbUser authenticating as SQL identity 'IAM:<user>'), while a cross-wired mint (DbUser A with DbUser B's password) is refused with an OperationalError whose text contains 'IAM authentication failed'.
Actual: TCP 'Connection refused' at the published port, for the full warm-up budget.

Host 127.0.0.1, port 5439, cluster ids, user names and timings above are this run's environment; the requirement is that whatever Address/Port the emulator publishes in Cluster.Endpoint accepts a PostgreSQL-wire session.

## Steps to Reproduce
1. CreateCluster (single-node, private, DBName 'dev'/'devdb') and poll DescribeClusters until ClusterStatus is 'available'; read Endpoint.Address and Endpoint.Port.
2. Open a PostgreSQL connection to exactly that address/port with the cluster's MasterUsername/MasterUserPassword and that DBName (psycopg or psql): the connect is refused with 'Connection refused', and retrying for the whole warm-up window never succeeds.
3. Call GetClusterCredentials (DbUser=<u>, DbName=dev, AutoCreate=True, DurationSeconds=900) and attempt the same connect with the returned 'IAMA:<u>' DbUser and DbPassword: also refused at the socket, so neither the successful login nor the cross-wired 'IAM authentication failed' refusal can be observed.
4. Deploy an AWS::Redshift::Cluster through CloudFormation, wait for CREATE_COMPLETE, and connect to the GetAtt Endpoint.Address/Endpoint.Port: same refusal.
5. Re-replay the behavioral checks listed in trace_ids.
