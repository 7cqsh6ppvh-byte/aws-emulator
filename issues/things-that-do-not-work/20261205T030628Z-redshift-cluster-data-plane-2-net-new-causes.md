Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer redshift.redshift-spectrum-external-table-returns-rows-from-s3-without-loading-them
Issue-Key: redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer|run#34|UndefinedTable|cursor.execute(f"SELECT id, v FROM {_SCHEMA}.{_TABLE} ORDER BY id")
Issue-Key: redshift|GetTable|EntityNotFoundException
Issue-Commit: 6d33042255db760cddf5b7ff7cee676c2262a503

# redshift cluster data plane: 2 net-new causes — the Data API's catalog is not the Postgres-wire session's catalog, and CREATE EXTERNAL SCHEMA/TABLE writes nothing to the Glue Data Catalog

> _Note: this issue was identified against the code base at commit `6d33042255db760cddf5b7ff7cee676c2262a503`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteStatement

## Description
Replay of simparity-behavioral-aws-v1 against the emulated Redshift cluster data plane produced two failures that are NOT covered by any open issue's replay key (the suite marked neither check OWNED and neither ALREADY FILED). This bundle carries TWO causes, both in the provisioned cluster's SQL data plane. BOTH must be closed before submitting.

=== Cause 1 of 2: a relation created and committed through the Data API does not exist for a PostgreSQL-wire session on the same cluster and database ===
Failing check id: redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer.
AWS: Smithy (com.amazonaws.redshift#GetClusterCredentials) models DbUser (@required), DbName, ClusterIdentifier, AutoCreate and DbGroups (DbGroupList), and returns DbUser/DbPassword/Expiration; Endpoint$Address is "The DNS address of the Cluster" and Endpoint$Port is "The port that the database engine is listening on". The model fixes no SQL surface, so the rest is recorded behavior: the Data API (com.amazonaws.redshiftdata#ExecuteStatement with ClusterIdentifier + Database) and a PostgreSQL session opened to Endpoint.Address/Endpoint.Port address ONE database on ONE cluster. After the admin runs, over the Data API, CREATE GROUP g / CREATE SCHEMA s / CREATE TABLE s.t (id INT, v VARCHAR(16)) / INSERT INTO s.t VALUES (1,'seed') / GRANT USAGE ON SCHEMA s TO GROUP g / GRANT SELECT ON s.t TO GROUP g, a psycopg session authenticated with a GetClusterCredentials credential for that same DbName sees the schema and table immediately: the in-group credential's `SELECT id, v FROM s.t ORDER BY id` returns [(1,'seed')], and the out-of-group credential authenticates and is then refused by the database with SQLSTATE 42501 (insufficient_privilege) and the error line `ERROR:  permission denied for schema <schema>` — fixed text `ERROR:  permission denied for schema `, variable part = the schema name from the submitted SQL — after which `ALTER GROUP <group> ADD USER "<db role>"` makes the identical SELECT succeed.
Emulator: the wire connect now completes (the connect-refusal face is gone), but the FIRST statement sent on that session is refused for a relation the Data API created and committed seconds earlier on the same cluster+database: psycopg.errors.UndefinedTable — `relation "<schema>.<table>" does not exist` (SQLSTATE 42P01) — raised on the positive-control SELECT by the IN-group credential, before any authorization behaviour is reached. The Data API execution engine and the Postgres-wire engine therefore hold separate per-plane catalogs/stores for the same database rather than one shared one. The schema/table names in the recording are the check's generated ones; the requirement is that any relation committed through one plane is visible through the other, not those names.
Note: the open issue 20261129T095826Z-redshift-a-cluster-s-published-endpoint-address-port.md and the fixed 20261129T021444Z-redshift-reopens-an-available-redshift-cluster-still-accepts-no.md describe the EARLIER face of this same check (the published Endpoint.Address/Port accepted no connection at all). That face is no longer what fails: the session opens and the engine answers, and the divergence now reported is the split catalog. This is not a re-refusal of the call those issues claimed to fix — it is the next, previously unreachable cause — and the suite did not mark this check OWNED, so it is filed here so it is re-replayed.
Why: a client does exactly what this check does — set a database up over the Data API (the only control-plane-authenticated way to run SQL), then connect to the published endpoint with a GetClusterCredentials temporary credential. Against the emulator every object it provisioned is missing from the wire session, so no ETL/BI/migration client can combine the two access paths, and the entire GetClusterCredentials DbGroups authorization contract (42501 refusal with the schema-naming message, restore after ALTER GROUP) stays unobservable behind the missing relation.
Fix: the cluster SQL data plane's state ownership — the Postgres-wire listener and the redshift-data execution engine must resolve to ONE catalog/store keyed by cluster + database, so DDL/DML committed through either path is immediately visible to the other; then the DbGroups list from GetClusterCredentials must be applied to the cluster-local principal the wire session authorizes against, so an out-of-group user is refused SQLSTATE 42501 with `ERROR:  permission denied for schema <schema>` and an in-group user reads the row.
Traces: redshift.redshift-get-cluster-credentials-outside-the-requested-dbgroup-is-denied-at-the-sql-layer (error: psycopg.errors.UndefinedTable: relation "sim2real_behav_dbg_schema.guarded" does not exist, raised at the in-group positive-control SELECT).

=== Cause 2 of 2: CREATE EXTERNAL SCHEMA / CREATE EXTERNAL TABLE report FINISHED but register nothing in the Glue Data Catalog ===
Failing check id: redshift.redshift-spectrum-external-table-returns-rows-from-s3-without-loading-them.
AWS: recorded behavior for the SQL surface (no Smithy model covers Redshift SQL); corroborating model facts: com.amazonaws.glue#GetTable takes DatabaseName and Name (both @required) and models EntityNotFoundException as a 400 client error. Redshift Spectrum's documented contract (https://docs.aws.amazon.com/redshift/latest/dg/c-using-spectrum.html): `CREATE EXTERNAL SCHEMA <s> FROM DATA CATALOG DATABASE '<glue_db>' IAM_ROLE '<role arn>' CREATE EXTERNAL DATABASE IF NOT EXISTS` creates a real Glue database that outlives the cluster, and `CREATE EXTERNAL TABLE <s>.<t> (id INT, grp VARCHAR(16)) ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION 's3://<bucket>/<prefix>/'` registers a TABLE in that Glue database whose StorageDescriptor.Location is exactly the S3 prefix named in the statement (the data is read in place, never copied). Glue GetTable(DatabaseName=<glue_db>, Name=<t>) therefore returns that table, the cluster can SELECT through it, svv_external_tables lists (schemaname, tablename), and svv_table_info has NO row for it.
Emulator: both statements are accepted and reach terminal Status FINISHED over the Data API, but the catalog side effect never happens. The very next call, glue GetTable(DatabaseName=<the external database the statement named>, Name=<the external table>), is refused `EntityNotFoundException` (HTTP 400) with message `Entity Not Found`. The external table's definition exists nowhere a client can read it, so the Spectrum read, the svv_external_tables listing and the "no local storage" assertion are all unreachable. (The emulator's `Entity Not Found` message is also not AWS's wording for a missing Glue table, but the defect to fix is the absent registration — AWS does not refuse this call at all here.)
Related and NOT covering this: the fixed issue 20261024T024248Z-redshift-cluster-sql-engine-rejects-core-redshift-statements.md made CREATE EXTERNAL SCHEMA parse instead of being a syntax error; the statements now parse and succeed, but neither one writes through to the catalog. No open issue names Spectrum, external schemas or external tables.
Why: Spectrum exists precisely so the table definition lives in the shared Glue Data Catalog — clients and other engines (Athena, EMR, a second cluster) are expected to find it with GetTable, and lake pipelines create the definition from Redshift and consume it elsewhere. On the emulator a statement reports success while producing no catalog entry, which is the worst shape of divergence: the client believes the external table exists and every later read of it 400s.
Fix: the cluster SQL engine's CREATE EXTERNAL SCHEMA and CREATE EXTERNAL TABLE executors and the state they own — the external-schema statement must create/bind the named Glue database (honouring CREATE EXTERNAL DATABASE IF NOT EXISTS), and the external-table statement must create the Glue table with the columns, SerDe/row-format, input format and StorageDescriptor.Location taken from the statement, with svv_external_tables projected from that catalog state and no svv_table_info row created for it.
Traces: redshift.redshift-spectrum-external-table-returns-rows-from-s3-without-loading-them (error: botocore.errorfactory.EntityNotFoundException: An error occurred (EntityNotFoundException) when calling the GetTable operation: Entity Not Found).

## Evidence
Suite: simparity-behavioral-aws-v1 — 237/265 passed; service heading `### redshift` 192/197 (97%), 5 failed, of which 3 were OWNED/skipped and these 2 are net-new.

Cause 1 — check_redshift_redshift_get_cluster_credentials_outside_the_requested_dbgroup_is_denied_at_the_sql_layer.py:424
  Setup (all FINISHED over redshift-data ExecuteStatement on ClusterIdentifier=<cluster>, Database=<db>):
    CREATE GROUP <g>; CREATE SCHEMA <s>; CREATE TABLE <s>.<t> (id INT, v VARCHAR(16));
    INSERT INTO <s>.<t> VALUES (1,'seed'); GRANT USAGE ON SCHEMA <s> TO GROUP <g>; GRANT SELECT ON <s>.<t> TO GROUP <g>
  Then, psycopg session to DescribeClusters' Endpoint.Address/Port as the GetClusterCredentials DbUser (AutoCreate=true, DbGroups=[<g>]), dbname=<db>:
    expected: SELECT id, v FROM <s>.<t> ORDER BY id -> [(1, 'seed')]
    actual:   psycopg.errors.UndefinedTable: relation "sim2real_behav_dbg_schema.guarded" does not exist  (SQLSTATE 42P01)
  Consequently never observed: the out-of-group credential's refusal with SQLSTATE 42501 and error line `ERROR:  permission denied for schema <schema>`, and the restore after `ALTER GROUP <g> ADD USER "<db role>"` returning [(1, 'seed')]. (The schema/table/cluster names are this run's generated values.)

Cause 2 — check_redshift_redshift_spectrum_external_table_returns_rows_from_s3_without_loading_them.py:186
  Preceding statements, both terminal Status=FINISHED over redshift-data:
    CREATE EXTERNAL SCHEMA <s> FROM DATA CATALOG DATABASE '<glue_db>' IAM_ROLE '<role arn>' CREATE EXTERNAL DATABASE IF NOT EXISTS
    CREATE EXTERNAL TABLE <s>.<t> (id INT, grp VARCHAR(16)) ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION 's3://<bucket>/sim2real-behav/spectrum/'
    expected: glue GetTable(DatabaseName='<glue_db>', Name='<t>') -> 200 with Table.StorageDescriptor.Location == 's3://<bucket>/sim2real-behav/spectrum/'
    actual:   EntityNotFoundException (HTTP 400), message 'Entity Not Found'
  Consequently never observed: the Spectrum projection (exactly the 7 'keep' rows of the 20-row CSV), svv_external_tables listing [( <s>, <t> )], and svv_table_info holding no row for <t>.

Model corroboration: services/service-com-amazonaws-redshift-redshiftserviceversion20121201/smithy-model/... — GetClusterCredentials input {DbUser @required, DbName, ClusterIdentifier, DurationSeconds, AutoCreate, DbGroups}, output {DbUser, DbPassword (sensitive), Expiration}, errors ClusterNotFoundFault(404)/UnsupportedOperationFault(400). services/service-com-amazonaws-glue-awsglue/smithy-model/... — GetTable input {CatalogId, DatabaseName @required, Name @required, ...}, output {Table}, errors include EntityNotFoundException (client, 400).

## Steps to Reproduce
Cause 1:
1. Boot the emulator. CreateCluster a single-node Redshift cluster in a subnet group and wait for status 'available'.
2. Over redshift-data ExecuteStatement against that ClusterIdentifier/Database, run: CREATE GROUP g; CREATE SCHEMA s; CREATE TABLE s.t (id INT, v VARCHAR(16)); INSERT INTO s.t VALUES (1,'seed'); GRANT USAGE ON SCHEMA s TO GROUP g; GRANT SELECT ON s.t TO GROUP g. Confirm each reaches FINISHED.
3. DescribeClusters and read Endpoint.Address / Endpoint.Port.
4. GetClusterCredentials with AutoCreate=true, DbGroups=['g'], DbName=<the same database>.
5. From a separate process, open a PostgreSQL session to the Address/Port from step 3 with that DbUser/DbPassword and run `SELECT id, v FROM s.t ORDER BY id`.
   Expected [(1,'seed')]; observed SQLSTATE 42P01 `relation "s.t" does not exist`.
6. Repeat with a second GetClusterCredentials credential issued WITHOUT DbGroups: it must authenticate and then be refused SQLSTATE 42501 with `ERROR:  permission denied for schema s`; after `ALTER GROUP g ADD USER "<pg_user.usename of the autocreated role>"` the identical SELECT must return [(1,'seed')].

Cause 2:
1. Create an S3 bucket, PutObject a CSV at a known prefix, and create an IAM role Redshift can assume with s3 read + glue:* .
2. CreateCluster with IamRoles=[that role] and wait for 'available'.
3. Over redshift-data ExecuteStatement run: CREATE EXTERNAL SCHEMA s FROM DATA CATALOG DATABASE 'gdb' IAM_ROLE '<role arn>' CREATE EXTERNAL DATABASE IF NOT EXISTS — then CREATE EXTERNAL TABLE s.ext (id INT, grp VARCHAR(16)) ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION 's3://<bucket>/<prefix>/'. Both reach FINISHED.
4. Call glue GetTable(DatabaseName='gdb', Name='ext').
   Expected 200 with Table.StorageDescriptor.Location equal to the S3 prefix from step 3; observed EntityNotFoundException (400) 'Entity Not Found'.
5. Then SELECT id, grp FROM s.ext WHERE grp='keep' ORDER BY id (expect only the matching CSV lines), SELECT schemaname, tablename FROM svv_external_tables WHERE schemaname='s' (expect exactly ('s','ext')), and SELECT "schema", "table" FROM svv_table_info WHERE "table"='ext' (expect no rows — the data is read in place).

6. Re-replay both check ids in trace_ids to confirm the fix.
