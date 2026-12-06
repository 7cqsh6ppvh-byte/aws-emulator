Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-putitem-attributevalue-member-type-mismatches-rejected
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-putitem-attributevalue-member-type-mismatches-rejected dynamodb-updateitem-key-expected-attributeupdates-json-type-mismatches-rejected dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|PutItem|4xx->4xx|$.Message
Issue-Key: dynamodb|UpdateItem|4xx->4xx|$.Message
Issue-Key: dynamodb|GetItem|2xx->2xx|$.Item
Issue-Commit: 6c3bb4e62f2c11eb4e91306d7ed0754684e3f598

# dynamodb: 3 net-new causes — base64 blob length in SerializationException, and item state after a refused PartiQL statement

> _Note: this issue was identified against the code base at commit `6c3bb4e62f2c11eb4e91306d7ed0754684e3f598`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutItem

## Description
Three net-new wire divergences on dynamodb, none of them carried by an open issue and none blocked by an unimplemented operation. Causes 1 and 2 are the same base64 blob-length reporting defect reached through two different operations; cause 3 is an item-state divergence left behind by a PartiQL statement the emulator applies instead of refusing. All three must be closed before this issue is submitted.

=== Cause 1 of 3: PutItem — the base64 SerializationException reports a length that is not the length of the supplied base64 text (fixture dynamodb-putitem-attributevalue-member-type-mismatches-rejected, step task#4) ===
AWS: Smithy (com.amazonaws.dynamodb): AttributeValue is a union whose member B targets BinaryAttributeValue, type blob; no @length, @pattern or other constraint trait is attached to it, so base64 well-formedness is enforced by the awsJson1_0 request deserializer rather than by modeled request validation — recorded behavior only for the message text. The recording shows HTTP 400 whose error body carries the capitalized `Message` member (the SerializationException shape, not the lowercase `message` of ValidationException) reading:
  Base64 encoded length is expected a multiple of 4 bytes but found: <n>
The fixed text of that message is `Base64 encoded length is expected a multiple of 4 bytes but found: ` and the one variable part is `<n>`, which is the character length of the base64 string exactly as it arrived in the request body for that B member. In the recorded step the request's text is 18 characters long and AWS reports 18; 18 is a value from that request, not part of the template.
Emulator: same status (400) and the same fixed text, but `<n>` is reported as a different, smaller number than the length of the string the request actually carried. Hypothesis: the emulator normalizes the value before measuring it (dropping characters outside the base64 alphabet, or stripping padding) or measures decoded bytes instead of the encoded string.
Why: a client that parses the reported length to locate or repair the offending field — or that logs it for a human to correlate against the bytes it sent — is given a number that does not correspond to anything in its request, so the refusal becomes undiagnosable even though it is otherwise correct.
Fix: the awsJson1_0 request deserializer's blob/base64 decoding path for AttributeValue.B — the shared AttributeValue deserializer, not PutItem's own validation — must report the length of the raw base64 string as received, before any normalization, stripping or decoding.
Traces: dynamodb-putitem-attributevalue-member-type-mismatches-rejected#task#4.

=== Cause 2 of 3: UpdateItem — the same base64 length defect on UpdateItem's Key / Expected / AttributeUpdates members (fixture dynamodb-updateitem-key-expected-attributeupdates-json-type-mismatches-rejected, step task#10) ===
AWS: same model basis as cause 1 (AttributeValue.B -> BinaryAttributeValue blob, no constraint traits); recorded behavior only. UpdateItem refuses a malformed base64 B value with HTTP 400 and the capitalized `Message` member `Base64 encoded length is expected a multiple of 4 bytes but found: <n>`, with the same fixed text and the same single variable part — the character length of the base64 string as supplied in the request.
Emulator: status and fixed text match, `<n>` again diverges from the supplied string's length in the same direction as cause 1.
Why: as cause 1, for every UpdateItem member that can carry a B value (Key, Expected, AttributeUpdates, ExpressionAttributeValues); the reported length points at no part of the client's request.
Fix: same component as cause 1 — the shared AttributeValue base64 deserialization path. It is listed as a separate cause because it is a separate operation's recorded step and must be re-replayed on its own; if one edit to the shared deserializer closes both, both steps must still pass.
Traces: dynamodb-updateitem-key-expected-attributeupdates-json-type-mismatches-rejected#task#10.

=== Cause 3 of 3: GetItem serves an item whose attributes were stripped by a PartiQL statement AWS refuses outright (fixture dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes, step task#10) ===
AWS: Smithy: ExecuteStatement models ValidationException among its errors. A statement that does not parse is refused as a whole, before any part of it is executed: HTTP 400 with __type `com.amazon.coral.validate#ValidationException` and message `Statement wasn't well formed, can't be processed: Unexpected token after expression` (fixed text; the trailing clause names the parse failure class, not a request value). Because the statement is refused before execution, the targeted item is not mutated at all, so a later GetItem on the same key returns the item with every attribute it had before the refused statement.
Emulator: the malformed statement is accepted with HTTP 200 (that refusal-side divergence is at step task#6 of the same fixture and is owned by the open issue 20261203T221437Z-dynamodb-4-net-new-causes-request-validation-refusal.md), and the emulator additionally applies part of it to stored state. The later GetItem at task#10 answers 200 with an item from which attributes present in the recording are absent — the item served by the emulator is missing members the recorded item has.
Why: this is silent data loss, not merely a wrong error. A client whose malformed bulk-update statement AWS would have rejected intact loses attributes from the targeted item; worse, a client that correctly handles ValidationException and retries after fixing the statement operates on an item that has already been damaged, and nothing in any response tells it so.
Fix: ExecuteStatement's handler must fully parse and validate the statement before it touches item state — parse-then-apply ordering in the ExecuteStatement handler, with no write path reachable from a partially parsed statement. The fix is not complete when only the 400 is restored: the item state after the refused statement must be unchanged, which is what this step asserts.
Traces: dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes#task#10 (the refusal at #task#6 of the same fixture belongs to the open issue named above).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator (emulator_up=true, 8595 steps, 8370 passed, score 97.4%). The three clusters below are the only divergences with an empty `owned_by` and an empty `stub_path`.

Cause 1 — divergence_key service=dynamodb|PutItem|status=400->400|keys=$.Message, fixture dynamodb-putitem-attributevalue-member-type-mismatches-rejected step task#4, expected_status 400 / actual_status 400:
  $.Message: value_mismatch
    expected: 'Base64 encoded length is expected a multiple of 4 bytes but found: 18'
    actual:   'Base64 encoded length is expected a multiple of 4 bytes but found: 14'
  (fixed text matches; only the length token diverges — 18 is the length of the base64 string this request carried, 14 is not a length of anything in the request)

Cause 2 — divergence_key service=dynamodb|UpdateItem|status=400->400|keys=$.Message, fixture dynamodb-updateitem-key-expected-attributeupdates-json-type-mismatches-rejected step task#10, expected_status 400 / actual_status 400:
  $.Message: value_mismatch
    expected: 'Base64 encoded length is expected a multiple of 4 bytes but found: 18'
    actual:   'Base64 encoded length is expected a multiple of 4 bytes but found: 14'

Cause 3 — divergence_key service=dynamodb|GetItem|status=200->200|keys=$.Item, fixture dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes step task#10, expected_status 200 / actual_status 200:
  $.Item: value_mismatch
    expected: {'environment': {'S': 'production'}, 'ec2_instance_id': {'S': 'i-0a1b2c3d4e5f60718'}, 'ec2_instance_type': {'S': 't3.micro'}, 'id': {'S': 'PROD-EC2-015'}, 'name': {'S': 'production-server-15'}, 'created_by': {'S': 'terraform'}}
    actual:   {'created_by': {'S': 'terraform'}, 'environment': {'S': 'production'}, 'name': {'S': 'production-server-15'}, 'id': {'S': 'PROD-EC2-015'}}
  i.e. two attributes present in AWS's item are absent from the emulator's. The generated table name, instance id and instance type are values of this recording; the requirement is that the attribute set of the item is unchanged by a statement AWS refuses.
  Earlier in the same fixture, step task#6 (ExecuteStatement) diverges as: status expected 400, got 200; $.__type missing (expected 'com.amazon.coral.validate#ValidationException'); $.message missing (expected "Statement wasn't well formed, can't be processed: Unexpected token after expression") — that step is owned by 20261203T221437Z-dynamodb-4-net-new-causes-request-validation-refusal.md, the task#10 state divergence is not owned by any open issue.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from the checkout.
2. Replay the simparity-wire-aws-v1 wire corpus against it.
3. Cause 1: replay fixture dynamodb-putitem-attributevalue-member-type-mismatches-rejected and inspect step task#4 — a PutItem whose AttributeValue B member carries a base64 string whose length is not a multiple of 4. Compare the `Message` member of the 400 body: the trailing length must be the character length of the base64 string as sent in the request body.
4. Cause 2: replay fixture dynamodb-updateitem-key-expected-attributeupdates-json-type-mismatches-rejected and inspect step task#10 — the same malformed-base64 B value reached through UpdateItem's Key/Expected/AttributeUpdates. Compare the same `Message` member.
5. Cause 3: replay fixture dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes in order. Step task#6 issues a PartiQL statement with a trailing token that AWS refuses with 400 ValidationException "Statement wasn't well formed, can't be processed: Unexpected token after expression". Then run step task#10, a GetItem on the item that statement targeted, and compare $.Item: every attribute the item had before the refused statement must still be present, because the refused statement must not have been applied even in part.
