Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3tables.s3t-rename-table-moves-the-name-and-keeps-the-table-arn
Issue-Shape-Id: com.amazonaws.s3tables#S3TableBuckets
Issue-Key: s3tables.s3t-rename-table-moves-the-name-and-keeps-the-table-arn|run#12|AssertionError|assert "modifiedBy" not in before, (
Issue-Commit: bccc5119638009009dcf973ec91685bbfe5ccc95

# s3tables GetTable reports modifiedBy/modifiedAt on a table that has never been modified

> _Note: this issue was identified against the code base at commit `bccc5119638009009dcf973ec91685bbfe5ccc95`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetTable

## Description
Cause 1 of 1: GetTable populates the `modifiedBy` (and `modifiedAt`) response members for a table that has never been modified since its CreateTable, where real S3 Tables omits them until the first modification. Failing check: s3tables.s3t-rename-table-moves-the-name-and-keeps-the-table-arn.

AWS: recorded behavior only for the member's PRESENCE. The recording this check is graded on shows that GetTable on a freshly created, never-modified table returns a body with NO `modifiedBy` key (and correspondingly no `modifiedAt`); the pair only appears once something has changed the table — e.g. after RenameTable, which is what the rest of this check grades (it asserts the rename stamps `modifiedBy`/`modifiedAt`, which is only observable if they were absent before). The Smithy model disagrees with the recording and must not be followed here: services/service-com-amazonaws-s3tables-s3tablebuckets/smithy-model/com-amazonaws-s3tables-s3tablebuckets.json marks GetTableResponse.modifiedAt (Timestamp, date-time) and GetTableResponse.modifiedBy (AccountId, len 12..12, pattern ^[0-9].*$) `@required`; the wire recording is authoritative over the @required annotation for this operation. When `modifiedBy` IS emitted (after a modification) its value is the 12-digit id of the account that made that change, taken from the caller/state, never a fixed literal.

Emulator: GetTable always emits both members. For a table created and then read without any intervening write, the emulator answered a body containing `modifiedBy` with the account id `'000000000000'` (the zero-filled account the emulator attributes the create to) and a `modifiedAt` equal to the create time. The handler does this deliberately: services/service-com-amazonaws-s3tables-s3tablebuckets/src/ops/get_table.rs lines 253-257 set `modified_at`/`modified_by` unconditionally from the stored record, whose comment states the fields carry "the creating account on a table nothing has changed since its create". The check failed at its first assertion with: `AssertionError: a table that has never been modified already reports modifiedBy '000000000000'; the key appearing is part of what the rename is graded on`. (The '000000000000' is this environment's account value and is not itself the requirement — the requirement is that the key be absent.)

Why: a client cannot distinguish a never-modified table from a modified one. Code that uses the presence of `modifiedBy`/`modifiedAt` as the "has this table ever changed" signal — cache invalidation, drift detection, audit/ETL pipelines that only re-read tables whose modification stamp exists or has advanced — sees every table as already modified, and sees a modification timestamp that no modification produced. Because the emulator short-circuits this first assertion, everything the check grades after it (RenameTable keeping the tableARN/warehouseLocation/metadataLocation, the ConflictException wording on a rename onto an in-use name, and the old name answering NotFoundException) is left unverified.

Fix: the table record in the s3tables state and the GetTable response assembly — the stored table should carry no modification stamp until an operation that modifies it (RenameTable, UpdateTableMetadataLocation, policy/maintenance writes) sets one, and GetTable should emit `modifiedBy`/`modifiedAt` only when the record carries them. The same omission must apply wherever else the pair is serialized (e.g. ListTables/table summaries) so the two views agree. The generated serializer's @required handling for these two members has to be relaxed to match the recording.

Traces: s3tables.s3t-rename-table-moves-the-name-and-keeps-the-table-arn (assertion at check line 120).

## Evidence
Expected (real AWS, from the recording): GetTable 200 on a just-created table returns a body with no `modifiedBy` and no `modifiedAt` member; after RenameTable, GetTable returns both, with `modifiedBy` = the 12-digit id of the modifying account and `modifiedAt` = the time of that change.

Actual (emulator): GetTable 200 on a just-created, never-modified table returns `modifiedBy` present (observed value '000000000000', the account the create was attributed to) and `modifiedAt` present (= createdAt). Replay failure: `AssertionError: a table that has never been modified already reports modifiedBy '000000000000'; the key appearing is part of what the rename is graded on` (check_s3tables_s3t_rename_table_moves_the_name_and_keeps_the_table_arn.py line 120).

Code: services/service-com-amazonaws-s3tables-s3tablebuckets/src/ops/get_table.rs:236-262 builds GetTableOutput with `modified_at` and `modified_by` always set from the stored record. Model: GetTableResponse.modifiedAt/.modifiedBy are annotated @required in com-amazonaws-s3tables-s3tablebuckets.json, which contradicts the recording.

## Steps to Reproduce
1. s3t = client("s3tables")
2. arn = s3t.create_table_bucket(name=<unique bucket name>)["arn"]
3. s3t.create_namespace(tableBucketARN=arn, namespace=[<unique ns>])
4. s3t.create_table(tableBucketARN=arn, namespace=<ns>, name="user_events_with_sort_compaction", format="ICEBERG", metadata={"iceberg": {"schema": {"fields": [...]}}})
5. before = s3t.get_table(tableBucketARN=arn, namespace=<ns>, name="user_events_with_sort_compaction")
6. Observe `"modifiedBy" in before` is True (and `"modifiedAt" in before` is True) — against real AWS both keys are absent at this point.
7. s3t.rename_table(tableBucketARN=arn, namespace=<ns>, name="user_events_with_sort_compaction", newName="user_events_sorted"); get_table on the new name should NOW be the first response carrying modifiedBy/modifiedAt.
