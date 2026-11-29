Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.execute-transaction-read-response-shapes-and-write-consumed-capacity dynamodb.execute-transaction-read-responses-three-way-shape-and-write-consumed-capacity dynamodb.partiql-update-set-literal-and-set-add-reject-mixed-type-set-members
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.execute-transaction-read-response-shapes-and-write-consumed-capacity|run#10|AssertionError|assert responses == [{"Item": {"attr": {"S": "v1"}}}, {"Item": {}}, {}], (
Issue-Key: dynamodb.execute-transaction-read-responses-three-way-shape-and-write-consumed-capacity|run#13|AssertionError|assert responses[1] == {"Item": {}}, (
Issue-Key: dynamodb|ExecuteStatement|ValidationException
Issue-Commit: 8565bd0ec89e2366fe173af47a88d7e42266b5ba

# dynamodb: 2 net-new causes — ExecuteTransaction drops the empty Item map for a sparse projection, and the PartiQL parser refuses a well-formed ExecuteStatement

> _Note: this issue was identified against the code base at commit `8565bd0ec89e2366fe173af47a88d7e42266b5ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteTransaction

## Description
THIS BUNDLE CONTAINS 2 CAUSES. Both are on the dynamodb PartiQL surface and both survive the replay report's ownership marking (neither is marked ALREADY FILED nor OWNED by an open issue).

Cause 1 of 2 — a read-only ExecuteTransaction answers no `Item` key at all for a key that EXISTS but does not carry the projected attribute, so a sparse hit is indistinguishable from a miss.
AWS: Smithy: ExecuteTransaction.Responses -> ItemResponseList (@length 1..100) of ItemResponse, whose single member `Item` -> AttributeMap is OPTIONAL. Because the member is optional and the map can be empty, AWS renders exactly three distinct per-statement shapes for a SELECT of one projected attribute, one entry per TransactStatement, in request order: `{"Item": {<projected attributes>}}` when the key exists and the projection yields attributes; `{"Item": {}}` — the member PRESENT with an EMPTY map — when the key exists but the projection selects nothing on that item; and `{}` — the member ABSENT — when the key does not exist. The distinction between an empty `Item` map and an absent `Item` member is the only signal of item existence a read transaction gives. Recorded behavior: the replayed checks assert this three-way shape over a table with items `(p1, s1/"present")` carrying the projected attribute, `(p1, s2/"sparse")` without it, and a never-written sort key.
Emulator: the middle entry comes back as `{}` (no `Item` member), i.e. identical to the absent-key entry — `got [{'Item': {'attr': {'S': 'v1'}}}, {}, {}]` where AWS answers `[{'Item': {...}}, {'Item': {}}, {}]`. The hit and the miss entries are correct, so only the exists-without-projected-attribute case is collapsed. Hypothesis: the ExecuteTransaction serializer omits `Item` whenever the projected attribute map is empty instead of distinguishing "no item" from "item with no projected attributes".
Why: a client using a read transaction as an existence probe (the common idiom of projecting one attribute and checking whether `Item` is present) concludes the row does not exist whenever the projected attribute happens to be unset, and will then INSERT over a live item or report a missing record. The divergence is silent — 200 with a well-formed body — so nothing surfaces it to the caller.
Fix: the ExecuteTransaction handler's read path / response serializer for dynamodb: build one ItemResponse per statement and set `Item` to an empty AttributeMap when the key matched, leaving the member unset only when the key did not match.
Traces: dynamodb.execute-transaction-read-response-shapes-and-write-consumed-capacity, dynamodb.execute-transaction-read-responses-three-way-shape-and-write-consumed-capacity.

Cause 2 of 2 — ExecuteStatement refuses a WELL-FORMED PartiQL statement with a 400 ValidationException whose reason is "Unexpected token after expression".
AWS: Smithy: ExecuteStatement.Statement -> PartiQLStatement, required, @length 1..8192; parse failures are the service-common ValidationException at HTTP 400, worded as the fixed prefix "Statement wasn't well formed, can't be processed: " plus the parser's reason for that statement. Per the PartiQL update reference (https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/ql-reference.update.html) and the PartiQL insert reference, AWS ACCEPTS the statement forms this check uses and must answer 200: `INSERT INTO "<table>" VALUE {'pk': ?, 'goodset': <<'x', 'y'>>}` (a homogeneous string bag literal in an inserted item) and `UPDATE "<table>" SET mixedlist = [1, 'a', true], mixedmap = {'a':1,'b':'x'} WHERE pk = ?` (two comma-separated SET assignments, with a mixed-type list literal and a map literal). Recorded behavior: the check's two refusal cases (a mixed-type bag literal `<<1, 'z'>>`, and `set_add(goodset, <<5>>)` mixing a number into a string set) ARE expected to be refused, with "Unsupported data type in Bag. DynamoDB only supports either numbers or strings in bags" and "An operand in the update expression has an incorrect data type" respectively; the failure reported here is on one of the statements AWS accepts, because the ClientError escaped the check's refusal-expecting wrapper and aborted the run.
Emulator: 400 ValidationException "Statement wasn't well formed, can't be processed: Unexpected token after expression" on one of the two accepted statements above (the seeding INSERT with the `<<'x','y'>>` bag literal, or the multi-assignment UPDATE carrying the list and map literals — these are the only two unwrapped ExecuteStatement calls in the check, so the parser rejects at least one of them). Fixed text of the message: "Statement wasn't well formed, can't be processed: "; the trailing reason is parser-generated and carries no request or state value.
Why: a client issuing valid PartiQL DML gets its write refused outright rather than reworded — the item is never inserted or updated, so any application built on bag literals or multi-assignment SET clauses cannot write at all, and the refused statements then make the surrounding negative assertions unreachable.
Fix: the PartiQL statement parser used by the ExecuteStatement handler (and shared with ExecuteTransaction/BatchExecuteStatement): accept bag literals in `INSERT ... VALUE` and a comma-separated list of assignments in `UPDATE ... SET`, including list and map literals as assignment right-hand sides, and keep the refusals only for the genuinely invalid mixed-type bag and mixed-type set_add operand.
Related open issue: 20261126T032831Z-dynamodb-expression-handling-diverges-a-well-formed-scan.md (Cause 2 there) and 20261113T061255Z-dynamodb-the-partiql-parser-s-refusal-detail-for.md both concern the WORDING of PartiQL parse refusals; neither covers a well-formed statement being refused at all, and the replay report leaves this check unowned, so it is filed with its own replay key.
Traces: dynamodb.partiql-update-set-literal-and-set-add-reject-mixed-type-set-members.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout (2259/2506 passed). All three checks are listed under the report heading `### dynamodb` and none is marked ALREADY FILED or OWNED.

Cause 1 — verdict=mismatch, operation ExecuteTransaction:
  check dynamodb.execute-transaction-read-response-shapes-and-write-consumed-capacity:
    AssertionError: expected [hit, exists-without-attr, absent] shapes, got [{'Item': {'attr': {'S': 'v1'}}}, {}, {}]
    expected: [{"Item": {"attr": {"S": "v1"}}}, {"Item": {}}, {}]
  check dynamodb.execute-transaction-read-responses-three-way-shape-and-write-consumed-capacity:
    AssertionError: expected an existing item lacking the projected attribute to answer an empty Item, got {}
    expected responses[1] == {"Item": {}}
  Entry 0 (hit) and entry 2 (absent key) match AWS; only the sparse-projection entry diverges. Model citation: ItemResponse.Item -> AttributeMap, optional (no @required); ExecuteTransaction.Responses -> ItemResponseList @length 1..100.

Cause 2 — verdict=error, operation ExecuteStatement:
  botocore.exceptions.ClientError: An error occurred (ValidationException) when calling the ExecuteStatement operation: Statement wasn't well formed, can't be processed: Unexpected token after expression
  The exception is raised from botocore's _make_api_call outside the check's _expect_error helper, so it is one of the statements the check expects to SUCCEED, i.e. either
    INSERT INTO "<table>" VALUE {'pk': ?, 'goodset': <<'x', 'y'>>}
  or
    UPDATE "<table>" SET mixedlist = [1, 'a', true], mixedmap = {'a':1,'b':'x'} WHERE pk = ?
  Expected: HTTP 200 for both, with `goodset` stored as {"SS": ["x", "y"]}, `mixedlist` as {"L": [{"N": "1"}, {"S": "a"}, {"BOOL": true}]} and `mixedmap` as {"M": {"a": {"N": "1"}, "b": {"S": "x"}}}.
  Model citation: ExecuteStatement.Statement -> PartiQLStatement required @length 1..8192; ValidationException at HTTP 400 (dynamodb-20120810 Smithy model).

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay suite simparity-behavioral-aws-v1 (the three check ids in trace_ids).
2. Cause 1: create a PAY_PER_REQUEST table keyed (pk HASH, sk RANGE); PutItem {pk:p1, sk:s1, attr:v1} and {pk:p1, sk:s2} (no attr). Call ExecuteTransaction with three statements: SELECT attr FROM "<table>" WHERE pk='p1' AND sk='s1' / sk='s2' / sk='s3'. Assert Responses == [{"Item": {"attr": {"S": "v1"}}}, {"Item": {}}, {}] — the second entry must carry a PRESENT but EMPTY Item map, the third must have no Item member. Then run a write-only ExecuteTransaction (two UPDATEs, or an INSERT plus a DELETE) with ReturnConsumedCapacity=TOTAL and confirm Responses == [] and exactly one ConsumedCapacity entry naming the table.
3. Cause 2: create a PAY_PER_REQUEST table keyed (pk HASH) and run ExecuteStatement with INSERT INTO "<table>" VALUE {'pk': ?, 'goodset': <<'x', 'y'>>}; it must answer 200 and store goodset as a string set. Then run ExecuteStatement with UPDATE "<table>" SET mixedlist = [1, 'a', true], mixedmap = {'a':1,'b':'x'} WHERE pk = ?; it must answer 200 and store the list and map with per-element types. Neither may be refused with "Statement wasn't well formed, can't be processed: Unexpected token after expression". Confirm the sibling refusals still hold: SET goodset = <<1, 'z'>> -> ValidationException "Unsupported data type in Bag. DynamoDB only supports either numbers or strings in bags", and SET goodset = set_add(goodset, <<5>>) -> ValidationException "An operand in the update expression has an incorrect data type", each leaving goodset unchanged.
4. Both causes must pass before closing.
