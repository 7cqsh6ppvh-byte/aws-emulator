Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-transact-get-items-list-index-and-nested-projection
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-transact-get-items-list-index-and-nested-projection dynamodb-transact-get-items-top-level-vs-cancellation-error-class dynamodb-transact-get-items-no-matching-projection-item-presence dynamodb-transactional-operations
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|TransactGetItems|2xx->2xx|$
Issue-Key: dynamodb|TransactGetItems|2xx->2xx|$.Responses[*].Item
Issue-Key: dynamodb|TransactGetItems|2xx->2xx|$.Responses[*]
Issue-Commit: 4b97d190e3c5ca5afa526c61a3e9414717223f2d

# DynamoDB TransactGetItems serializes an empty Item map where AWS omits the Item member

> _Note: this issue was identified against the code base at commit `4b97d190e3c5ca5afa526c61a3e9414717223f2d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TransactGetItems

## Description
THIS ISSUE CARRIES 1 ROOT CAUSE SPANNING 4 DIVERGENCE CLUSTERS (Cluster 1 of 4 .. Cluster 4 of 4 below, each with its own fixture and step). All four clusters must be re-replayed and must pass before this issue is closed — they are separate recorded units of the same serializer defect, over different shapes of the TransactGetItems response (a single-entry Responses list, a single empty entry inside a larger list, two empty entries in one list, and an entry inside a mixed hit/miss list).

ROOT CAUSE — the TransactGetItems response serializer always emits the optional `Item` member of every ItemResponse, setting it to an empty attribute map when the get produced no projected attributes. AWS instead OMITS the member entirely in that case, so the emulator's 200 body is structurally different from AWS's for every non-productive get.

AWS: Smithy (com.amazonaws.dynamodb#DynamoDB_20120810): TransactGetItemsOutput.Responses -> ItemResponseList, @length min 1 max 100, "An ordered array of up to 100 ItemResponse objects, each of which corresponds to the TransactGetItem object in the same position in the TransactItems array"; ItemResponse has exactly ONE member, `Item` -> AttributeMap, and it is NOT @required. The Responses documentation states the rule directly: "If a requested item could not be retrieved, the corresponding ItemResponse object is Null, or if the requested item has no projected attributes, the corresponding ItemResponse object is an empty Map." So on the awsJson1_0 wire AWS serializes such an entry as the empty object `{}` — the `Item` member ABSENT — both when the key does not exist and when the key exists but the ProjectionExpression selects nothing on that item (a nested/document path or list index that resolves to nothing). AWS never answers `{"Item": {}}` for TransactGetItems. The recordings agree: the expected bodies are `{"Responses": [{}]}` and entries with `Item` = absent. Status is 200 in both AWS and the emulator; there is no error code or message involved in this divergence.

Emulator: answers 200 with the entry rendered as `{"Item": {}}` — the member present, holding an empty map — wherever AWS renders `{}`. Replay details, verbatim: `$: value_mismatch (expected {'Responses': [{}]}, got {'Responses': [{'Item': {}}]})`; `$.Responses[0].Item: unexpected_present (expected None, got {})`; `$.Responses[0].Item: unexpected_present (expected None, got {})` together with `$.Responses[1].Item: unexpected_present (expected None, got {})`; `$.Responses[0]: value_mismatch (expected {}, got {'Item': {}})`. Entries that DO yield projected attributes are correct, so only the empty-projection/miss entry is affected.

Why: presence of `Item` in an ItemResponse is the only signal a read transaction gives about whether that get produced anything. A client that reads a transaction result positionally and tests `if "Item" in response` (the standard existence/projection probe, and what the AWS SDK document-model mappings expose as an optional/absent member) concludes every get succeeded and then dereferences an empty attribute map as if it were a real item — reading absent attributes as missing-but-present data, overwriting live rows, or mapping the entry onto a non-null typed object. Strongly typed SDKs that model `Item` as nullable also change behavior: a present-but-empty map is not null. The divergence is silent (200, well-formed JSON), so nothing surfaces it to the caller.

Fix: the dynamodb TransactGetItems handler's response serializer (the code that builds one ItemResponse per TransactGetItem) — construct the ItemResponse with `Item` UNSET whenever the get retrieved no item, and also whenever the item was retrieved but the projection yielded an empty attribute map; set `Item` only when it holds at least one attribute. Keep the one-entry-per-request-item ordering. NOTE: this is the opposite convention from ExecuteTransaction, where AWS does distinguish `{"Item": {}}` from `{}` — see related open issue 20261129T202112Z-dynamodb-2-net-new-causes-executetransaction-drops-the.md, Cause 1, which requires the PartiQL read-transaction path to EMIT an empty `Item` for an existing item with no projected attributes. Do not unify the two serializers: TransactGetItems must omit the member, ExecuteTransaction must keep it. That issue covers ExecuteTransaction only and the replay report leaves all four clusters here unowned, so they are filed with their own replay keys.

Cluster 1 of 4 — whole-body mismatch on a one-entry Responses list after a nested/list-index projection matches nothing: fixture dynamodb-transact-get-items-list-index-and-nested-projection, step task#7 (expected `{'Responses': [{}]}`, got `{'Responses': [{'Item': {}}]}`); also affects dynamodb-transact-get-items-list-index-and-nested-projection#task#8 and dynamodb-transact-get-items-top-level-vs-cancellation-error-class#task#8.

Cluster 2 of 4 — one empty entry inside the list: fixture dynamodb-transact-get-items-no-matching-projection-item-presence, step task#5 (`$.Responses[0].Item: unexpected_present (expected None, got {})`); also affects the same fixture at task#6.

Cluster 3 of 4 — TWO empty entries in one response, so the defect is per-entry and not a one-off: fixture dynamodb-transact-get-items-no-matching-projection-item-presence, step task#7 (`$.Responses[0].Item` and `$.Responses[1].Item` both unexpected_present).

Cluster 4 of 4 — the empty entry beside productive entries in a general transactional-operations flow: fixture dynamodb-transactional-operations, step task#8 (`$.Responses[0]: value_mismatch (expected {}, got {'Item': {}})`); also affects the same fixture at task#10.

Traces: dynamodb-transact-get-items-list-index-and-nested-projection#task#7 (representative), dynamodb-transact-get-items-no-matching-projection-item-presence#task#5, dynamodb-transact-get-items-no-matching-projection-item-presence#task#7, dynamodb-transactional-operations#task#8.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 816 fixtures replayed, 8324/8595 steps passed, 43 divergence clusters. These 4 clusters are TransactGetItems on service dynamodb, verdict=mismatch, and carry neither stub_path nor owned_by (not already filed, not owned by an open issue).

Expected (AWS, recorded) vs actual (emulator), status 200 -> 200 in every case:

1) fixture dynamodb-transact-get-items-list-index-and-nested-projection, step task#7
   divergence_key: service=dynamodb|TransactGetItems|status=200->200|keys=$
   detail: $: value_mismatch (expected {'Responses': [{}]}, got {'Responses': [{'Item': {}}]})
   affected_count 3: dynamodb-transact-get-items-list-index-and-nested-projection#task#7, dynamodb-transact-get-items-list-index-and-nested-projection#task#8, dynamodb-transact-get-items-top-level-vs-cancellation-error-class#task#8

2) fixture dynamodb-transact-get-items-no-matching-projection-item-presence, step task#5
   divergence_key: service=dynamodb|TransactGetItems|status=200->200|keys=$.Responses[0].Item
   detail: $.Responses[0].Item: unexpected_present (expected None, got {})
   affected_count 2: #task#5, #task#6

3) fixture dynamodb-transact-get-items-no-matching-projection-item-presence, step task#7
   divergence_key: service=dynamodb|TransactGetItems|status=200->200|keys=$.Responses[0].Item,$.Responses[1].Item
   detail: $.Responses[0].Item: unexpected_present (expected None, got {}) / $.Responses[1].Item: unexpected_present (expected None, got {})
   affected_count 1

4) fixture dynamodb-transactional-operations, step task#8
   divergence_key: service=dynamodb|TransactGetItems|status=200->200|keys=$.Responses[0]
   detail: $.Responses[0]: value_mismatch (expected {}, got {'Item': {}})
   affected_count 2: #task#8, #task#10

Model citations used (services/service-com-amazonaws-dynamodb-dynamodb-20120810/smithy-model/com-amazonaws-dynamodb-dynamodb-20120810.json): ItemResponse { Item: AttributeMap } with Item optional; TransactGetItemsOutput.Responses -> ItemResponseList @length 1..100, whose doc states "If a requested item could not be retrieved, the corresponding ItemResponse object is Null, or if the requested item has no projected attributes, the corresponding ItemResponse object is an empty Map."

No status, error code or error message differs here — the divergence is purely the presence of the optional `Item` member in a 200 body, so it cannot be dismissed as a per-run value (no ids, hosts, timestamps or generated names are involved).

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay trace set simparity-wire-aws-v1; all four fixture/step pairs in Issue-Trace/Issue-Step and Issue-Trace-Ids must pass.
2. Minimal reproduction of the root cause: create a table keyed (pk HASH) (on-demand is fine) and PutItem {pk: "k0", other: "v"} — an item that does NOT carry the attribute you will project.
3. Call TransactGetItems with one TransactItems entry: Get { TableName: <table>, Key: {pk: {S: "k0"}}, ProjectionExpression: "missingAttr" }. AWS answers 200 with body {"Responses": [{}]} — the single ItemResponse is an EMPTY object with no Item member. The emulator answers {"Responses": [{"Item": {}}]}.
4. Repeat with a projection that is a nested document path or a list index resolving to nothing on the stored item (e.g. ProjectionExpression "doc.nope" or "list[9]"): the entry must again be {} with no Item member.
5. Repeat with a key that does not exist at all: the entry must again be {} with no Item member.
6. Call TransactGetItems with TWO such entries and confirm BOTH entries serialize as {} (cluster 3 proves the defect is per-entry).
7. Mix a productive get with a non-productive one in one call and confirm positional ordering is preserved: the productive entry stays {"Item": {<projected attributes>}} and only the non-productive entry becomes {}.
8. Regression guard: ExecuteTransaction must NOT be changed to omit the member — for a read-only ExecuteTransaction, an existing item with no projected attributes still answers {"Item": {}} (see open issue 20261129T202112Z-dynamodb-2-net-new-causes-executetransaction-drops-the.md, Cause 1).
9. All four clusters must pass before closing.
