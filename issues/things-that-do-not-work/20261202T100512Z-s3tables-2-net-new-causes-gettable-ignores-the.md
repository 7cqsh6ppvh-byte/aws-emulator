Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3tables.deploy-table-via-cloudformation-then-policy-enforced
Issue-Shape-Id: com.amazonaws.s3tables#S3TableBuckets
Issue-Key: s3tables.deploy-table-via-cloudformation-then-policy-enforced|_client_error#27|AssertionError|raise AssertionError(f"expected this call to be denied, but it SUCCEEDED and returned {result!r}")
Issue-Commit: 05f239ffc4b0673b9832aee5b32f51d037297bf5

# s3tables: 2 net-new causes — GetTable ignores the table resource policy (an explicit Deny is not enforced), and its 200 omits the @required modifiedBy member

> _Note: this issue was identified against the code base at commit `05f239ffc4b0673b9832aee5b32f51d037297bf5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetTable

## Description
Two net-new root causes in the s3tables GetTable read path, both observed on the same behavioral check. NOTE: the open issue `20261130T220915Z-s3tables-puttablepolicy-stub.md` ("Implement s3tables PutTablePolicy") carries the same check id, but it no longer covers this failure: PutTablePolicy is implemented in this checkout (it validates, canonicalizes and stores the document, and GetTablePolicy returns it), and the check now gets past both policy calls and fails on the GetTable that follows. Neither cause below is that stub.

Cause 1 of 2: GetTable does not evaluate the table's resource-based policy, so an explicit Deny on s3tables:GetTable is silently ignored.
AWS: Smithy (com.amazonaws.s3tables#GetTable) documents "You must have the s3tables:GetTable permission to use this operation" and models `AccessDeniedException` (HTTP 403, "The action cannot be performed because you do not have the required permission") for exactly this outcome. A table resource policy stored by PutTablePolicy is part of the authorization decision for the table's APIs, and an explicit Deny statement matching the action and the table ARN is final: AWS refuses the read with HTTP 403, error code `AccessDeniedException`, and the standard explicit-deny message. Message template — fixed text: "User: ", " is not authorized to perform: ", " on resource: ", " with an explicit deny in a resource-based policy"; variable parts taken from the request/state: the caller's identity ARN (the ARN GetCallerIdentity reports for the signing principal), the action name (`s3tables:GetTable`), and the table ARN the request resolves to. No value in that message may be hard-coded; the ARNs and action come from the request and the emulator's state. The deny is scoped to the action: the table itself is untouched, so an independent ListTables on the same namespace still lists it.
Emulator: after PutTablePolicy stores a policy whose single statement is {"Effect":"Deny","Principal":"*","Action":"s3tables:GetTable","Resource":<tableARN>} (accepted with 200, and read back verbatim by GetTablePolicy), the identical GetTable call still returns HTTP 200 with the full table record. `services/service-com-amazonaws-s3tables-s3tablebuckets/src/ops/get_table.rs` resolves the table from the store and serializes it with no authorization step at all — the stored resource policy is never consulted, so neither a Deny nor an absent Allow can ever refuse the read.
Why: a client that relies on S3 Tables resource policies to fence off a table reads data the policy forbids. Guard rails, least-privilege tests and "is this table locked down?" assertions all pass against the emulator and fail (or leak) against real AWS, and code paths that handle AccessDeniedException are never exercised. The emulator ACCEPTS a call real AWS refuses, which is the strongest possible fidelity defect.
Fix: the GetTable handler's authorization step — `services/service-com-amazonaws-s3tables-s3tablebuckets/src/ops/get_table.rs::handle` must, after resolving the table and before serializing it, evaluate the table's stored resource policy (written by `ops/put_table_policy.rs` via `service_common::iam_policy`) for action `s3tables:GetTable` on the resolved table ARN and the calling principal, and return the modeled `AccessDeniedException` with the explicit-deny message when a Deny matches. The evaluation belongs in the shared `service_common::iam_policy` layer so the other policy-gated table operations can reuse one decision; restoring an Allow policy must make the identical read succeed again.
Traces: s3tables.deploy-table-via-cloudformation-then-policy-enforced (the assertion fires at the post-Deny GetTable: "expected this call to be denied, but it SUCCEEDED and returned {...'name': <table>, 'tableARN': ...}").

Cause 2 of 2: the GetTable 200 response omits `modifiedBy`, which the model marks @required.
AWS: Smithy GetTableResponse member `modifiedBy` (AccountId, len 12..12, pattern ^[0-9].*$) is `@required` — "The ID of the account that last modified the table" — exactly as `createdBy`, `modifiedAt` and `ownerAccountId` are. A required output member is always present on a 200; for a table nothing has modified since creation AWS reports the creating account (and `modifiedAt` equals `createdAt`).
Emulator: the successful GetTable 200 recorded in this check contains `createdAt`, `createdBy`, `modifiedAt`, `ownerAccountId` and `tableBucketId` but NO `modifiedBy` key at all. The handler sets `modified_by: table.modified_by.clone()` from an Option that stays empty until something modifies the table (see the comment at the end of `get_table.rs::handle`), so a freshly created table — including one created by a CloudFormation stack — answers without the required member.
Why: a client that reads `response["modifiedBy"]` (legitimate for a @required member, and what strongly typed SDKs assume) gets a KeyError/missing-field failure against the emulator where real AWS always supplies an account id; audit and ownership logic that compares createdBy with modifiedBy cannot run.
Fix: the GetTable serializer/state projection — `services/service-com-amazonaws-s3tables-s3tablebuckets/src/ops/get_table.rs` (and the table record in `src/state.rs` that leaves `modified_by` empty on create) must always answer a `modifiedBy`, defaulting to the account that created the table when no later modification is recorded.
Traces: s3tables.deploy-table-via-cloudformation-then-policy-enforced (the GetTable 200 body quoted in that check's failure detail).

## Evidence
Check: s3tables.deploy-table-via-cloudformation-then-policy-enforced (mismatch).

Cause 1 — expected: HTTP 403, Code `AccessDeniedException`, Message "User: <caller identity ARN> is not authorized to perform: s3tables:GetTable on resource: <table ARN> with an explicit deny in a resource-based policy" (fixed text as quoted; caller ARN, action and table ARN come from the request/state). Actual: HTTP 200 with the table record. Replay detail:
  File "check_s3tables_deploy_table_via_cloudformation_then_policy_enforced.py", line 57, in _client_error
    raise AssertionError(f"expected this call to be denied, but it SUCCEEDED and returned {result!r}")
  AssertionError: expected this call to be denied, but it SUCCEEDED and returned {'ResponseMetadata': {'HTTPStatusCode': 200, ...}, 'name': '<table>', 'type': 'customer', 'tableARN': 'arn:aws:s3tables:<region>:<account>:bucket/<bucket>/table/<id>', ...}
The preceding steps all succeeded: PutTablePolicy(Allow) 200, GetTablePolicy returned the Allow document, PutTablePolicy(Deny) 200 — so the Deny was accepted and stored, and only its enforcement is missing.

Cause 2 — expected a `modifiedBy` member on every GetTable 200 (Smithy: GetTableResponse.modifiedBy, AccountId, @required). Actual: the 200 body quoted above carries createdAt/createdBy/modifiedAt/ownerAccountId but no `modifiedBy` key; `modifiedAt` equals `createdAt` for this never-modified, CloudFormation-created table.

## Steps to Reproduce
1. Boot the emulator and create a table bucket, a namespace and an ICEBERG table (the check does it through a CloudFormation stack with AWS::S3Tables::TableBucket / Namespace / Table, but a direct CreateTableBucket + CreateNamespace + CreateTable reproduces both causes).
2. Call GetTable(tableBucketARN, namespace, name) — observe HTTP 200 and that the response body has no `modifiedBy` member (Cause 2).
3. Call PutTablePolicy(tableBucketARN, namespace, name, resourcePolicy={"Version":"2012-10-17","Statement":[{"Sid":"DenyGetTable","Effect":"Deny","Principal":"*","Action":"s3tables:GetTable","Resource":<table ARN>}]}) — it returns 200 and GetTablePolicy returns the document.
4. Call the identical GetTable again: the emulator answers HTTP 200 with the table record; real AWS answers HTTP 403 AccessDeniedException with the explicit-deny message (Cause 1).
5. Confirm ListTables on the namespace still lists the table (that part is correct), then PutTablePolicy with the Allow statement again and confirm GetTable succeeds.
6. Replay: s3tables.deploy-table-via-cloudformation-then-policy-enforced.
