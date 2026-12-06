Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__glue__s3.athena-list-databases-reflects-glue-database-positive athena__glue__s3.athena-table-metadata-flattens-the-glue-storage-descriptor-into-parameters
Issue-Key: athena__glue__s3|ListDatabases|NotImplemented
Issue-Key: athena|GetTableMetadata|NotImplemented
Issue-Commit: 3f3f3fc9fc3f62d283b3f5fa0915cc904fcdfcc0

# athena__glue__s3: ListDatabases and GetTableMetadata/ListTableMetadata answer HTTP 501 NotImplemented "operation POST / is not implemented in this emulator" — the Athena metadata-read surface is unreachable

> _Note: this issue was identified against the code base at commit `3f3f3fc9fc3f62d283b3f5fa0915cc904fcdfcc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDatabases

## Description
REOPENS 20261117T160651Z-athena-listdatabases-stub.md: its fix left the call refused. ListDatabases is answered HTTP 501 NotImplemented again, so the behavior that issue claimed to implement is not observable. This issue carries ONE root cause, reached through two distinct operations.

Cause 1 of 1: an Athena request sent by an ordinary AWS SDK/CLI client is never resolved to a modelled operation, so the Athena catalog-metadata reads ListDatabases, GetTableMetadata and ListTableMetadata are answered by the framework's unroutable-request renderer instead of by their handlers. Failing checks: athena__glue__s3.athena-list-databases-reflects-glue-database-positive, athena__glue__s3.athena-table-metadata-flattens-the-glue-storage-descriptor-into-parameters.

AWS: Smithy (services/service-com-amazonaws-athena-amazonathena/smithy-model/com-amazonaws-athena-amazonathena.json): ListDatabases is `GET /data-catalogs/{CatalogName}/databases`, readonly, success code 200, output ListDatabasesOutput{DatabaseList, NextToken}; GetTableMetadata is `GET /data-catalogs/{CatalogName}/databases/{DatabaseName}/tables/{TableName}`, readonly, 200, output GetTableMetadataOutput{TableMetadata}; ListTableMetadata is `GET /data-catalogs/{CatalogName}/databases/{DatabaseName}/tables`, readonly, 200, paginated on NextToken/TableMetadataList. The only errors modelled on all three are InternalServerException (HTTP 500), InvalidRequestException (HTTP 400) and MetadataException (HTTP 400). No NotImplemented error shape exists anywhere in the Athena model and no operation is bound to `POST /`, so HTTP 501 with code NotImplemented is outside Athena's response surface entirely. Recorded behavior: a database created through glue:CreateDatabase is listed by athena:ListDatabases under CatalogName=AwsDataCatalog within seconds, and GetTableMetadata on a Glue-created table returns TableMetadata with Name/TableType=EXTERNAL_TABLE, the table's Columns, empty PartitionKeys and the Glue StorageDescriptor flattened into Parameters keys `location`, `inputformat`, `outputformat`, `serde.serialization.lib`, `serde.param.field.delim` (plus `skip.header.line.count` and `EXTERNAL` carried from the table parameters).

Emulator: both calls are refused with HTTP 501, error code NotImplemented, message "operation POST / is not implemented in this emulator". botocore reports `An error occurred (NotImplemented) when calling the ListDatabases operation: operation POST / is not implemented in this emulator` and `... when calling the GetTableMetadata operation: operation POST / is not implemented in this emulator`. The fixed text of that message is "operation " + <HTTP method and path of the request> + " is not implemented in this emulator"; the only variable part is the method+path, which is always `POST /` for an SDK client — so the message names no Athena operation at all. It is the framework's routing failure, not a scaffold stub: a scaffold stub words its 501 as "operation <Op> is scaffolded but not implemented in this emulator" and names the operation.

Why: a client cannot read Athena's catalog projection at all. Nothing that a Glue database/table write produces is visible through Athena, every metadata-driven flow (list databases, describe a table's columns, enumerate a database's tables) dies on its first call, and the status/code are outside the modelled surface, so client error handling written against AWS — branching on InvalidRequestException or MetadataException — never matches, and SDK retry policy treats the 501 as a non-retryable server fault rather than the modelled client error.

Fix: the Athena service's request ROUTING, not these handlers — services/service-com-amazonaws-athena-amazonathena/src/service.rs (Service::can_handle / Service::override_operation over the generated routing table, with override_routing_error as the last resort). The request form AWS SDK and CLI clients actually send Athena must be resolved onto the modelled operation before the framework's default 501 renderer is reached; once the operation is named again, the existing ops/list_databases.rs, ops/get_table_metadata.rs and ops/list_table_metadata.rs handlers answer with the modelled 200/400 surface. Note the open issue 20261204T042022Z-athena-every-operation-answers-http-501-notimplemented-operation.md describes this same routing cause for the rest of the Athena surface but does not carry these two checks' replay keys; this filing re-attaches them so the fix is gated on them.

Traces: athena__glue__s3.athena-list-databases-reflects-glue-database-positive (ListDatabases), athena__glue__s3.athena-table-metadata-flattens-the-glue-storage-descriptor-into-parameters (GetTableMetadata, and ListTableMetadata behind it).

## Evidence
Expected (AWS, per the on-disk Smithy model and the recordings):
- athena.list_databases(CatalogName='AwsDataCatalog') -> HTTP 200, ListDatabasesOutput whose DatabaseList contains the database just created through glue.create_database (name taken from the request; the requirement is presence, not a particular generated name).
- athena.get_table_metadata(CatalogName='AwsDataCatalog', DatabaseName=<db>, TableName=<table>) -> HTTP 200, TableMetadata with Name=<table>, TableType='EXTERNAL_TABLE', Columns equal to the Glue table's columns in order, PartitionKeys=[], and Parameters carrying the flattened StorageDescriptor: location=<the table's LOCATION>, inputformat/outputformat=<the Glue input/output format>, serde.serialization.lib=<the Glue SerDe library>, serde.param.field.delim=<the SerDe's delimiter>, plus skip.header.line.count and EXTERNAL='TRUE' from the table parameters.
- athena.list_table_metadata(CatalogName='AwsDataCatalog', DatabaseName=<db>) -> HTTP 200, TableMetadataList naming exactly the tables of that database.
- Refusals, where they apply, are HTTP 400 InvalidRequestException or HTTP 400 MetadataException — the only client errors the model binds to these three operations.

Actual (emulator), for all of the above: HTTP 501, Error.Code 'NotImplemented', Error.Message 'operation POST / is not implemented in this emulator'.

Exact replay details:
- athena__glue__s3.athena-list-databases-reflects-glue-database-positive [error]: botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListDatabases operation: operation POST / is not implemented in this emulator. (The preceding glue.create_database succeeded, so the database exists; only the Athena read is refused.)
- athena__glue__s3.athena-table-metadata-flattens-the-glue-storage-descriptor-into-parameters [error]: botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the GetTableMetadata operation: operation POST / is not implemented in this emulator. (The Glue database and table were created first and succeeded; the check never reaches its ListTableMetadata pagination assertion.)

Message anatomy: fixed text = "operation " … " is not implemented in this emulator"; variable part = the request's HTTP method and path ('POST /'). AWS's own wording for these operations' refusals names the Athena resource, e.g. MetadataException/InvalidRequestException text naming the catalog, database or table from the request; the emulator's sentence names none of them and is not AWS wording for any Athena error.

## Steps to Reproduce
1. Boot the emulator and point an ordinary AWS SDK/CLI client at it (region us-west-2, any credentials).
2. glue.create_database(DatabaseInput={'Name': 'db_1'}) -> succeeds.
3. athena.list_databases(CatalogName='AwsDataCatalog'). Observed: HTTP 501, Error.Code 'NotImplemented', Error.Message 'operation POST / is not implemented in this emulator'. Expected: HTTP 200 with DatabaseList containing 'db_1'.
4. glue.create_table(DatabaseName='db_1', TableInput={...}) with a StorageDescriptor carrying Location, InputFormat, OutputFormat and a SerDe with field.delim -> succeeds.
5. athena.get_table_metadata(CatalogName='AwsDataCatalog', DatabaseName='db_1', TableName=<table>). Observed: the same HTTP 501 NotImplemented. Expected: HTTP 200 with TableMetadata whose Parameters flatten the StorageDescriptor into location/inputformat/outputformat/serde.serialization.lib/serde.param.field.delim.
6. athena.get_paginator('list_table_metadata').paginate(CatalogName='AwsDataCatalog', DatabaseName='db_1') — same HTTP 501 NotImplemented; expected HTTP 200 listing exactly the database's tables.
7. Confirm the cause is routing and not a stub: the message names a method+path ('POST /') rather than an operation, while a scaffolded operation's 501 names the operation ('… is scaffolded but not implemented …'). The modelled bindings for these three operations are GET URIs under /data-catalogs/{CatalogName}/…, so no routing-table entry matches the request the SDK sends.
8. Re-replay the two checks in trace_ids to confirm the fix.
