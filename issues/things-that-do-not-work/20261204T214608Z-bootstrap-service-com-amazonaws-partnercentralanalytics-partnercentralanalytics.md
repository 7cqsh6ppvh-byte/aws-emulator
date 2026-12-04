Issue-Severity: CRITICAL
Issue-Gap-Class: missing
Issue-Commit: 8a07424897204632e0325a5e3b4e62e4e7adfd00

# Bootstrap the PartnerCentralAnalytics emulator

_Filed: 2026-12-04T21:46:08Z_
_Operation: service-com-amazonaws-partnercentralanalytics-partnercentralanalytics | Class: missing_

> _Note: this issue was identified against the code base at commit `8a07424897204632e0325a5e3b4e62e4e7adfd00`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every one of the 7 operations in this crate is an unmodified scaffold that answers HTTP 501 `NotImplemented` and holds no state, so no client workflow works at all. Implement a first, small, stateful slice covering the data-subscription lifecycle — the service's only resource — so a realistic client script runs end to end.

### Happy path to implement (in order)

1. **CreateDataSubscription** (`POST /CreateDataSubscription`) — input `catalog` (`AWS`|`Sandbox`), `datasetName`, `deliveryMethod` (`S3`), `s3Arn`, `kmsKeyArn`, optional `clientToken`, optional `tags`. Must mint and PERSIST a new subscription and return the required output `dataSubscriptionIdentifier`, an ARN matching the modeled pattern `^arn:aws:partnercentral::[0-9]{12}:catalog\/(AWS|Sandbox)\/ReportingData\/[\w]+\/DataSubscription\/ds-[0-9a-z]{15}$` — i.e. built from the caller account, the request `catalog`, the request `datasetName`, and a freshly generated 15-char lowercase-alnum `ds-` suffix. Record `createTimestamp`, an initial `deliveryStatus` from the modeled `DeliveryStatus` enum, and the supplied `tags`. Repeating the same `clientToken` with identical parameters must return the SAME identifier (idempotency), not a second subscription.
2. **GetDataSubscription** (`POST /GetDataSubscription`, `@readonly`) — input `catalog` + `dataSubscriptionIdentifier`. Must look the record up in the store and return every required output member from what was persisted: `dataSubscriptionIdentifier`, `catalog`, `datasetName`, `deliveryMethod`, `s3Arn`, `kmsKeyArn`, `createTimestamp`, `deliveryStatus`; plus `deleteTimestamp` / `deliveryState` once deleted. Unknown identifier => `ResourceNotFoundException` (404). This operation must not mutate state.
3. **ListDataSubscriptions** (`POST /ListDataSubscriptions`, `@paginated(inputToken=nextToken, outputToken=nextToken, items=dataSubscriptions)`) — input `catalog`, `maxResults`, `nextToken`. Must return one `DataSubscriptionSummary` (`dataSubscriptionIdentifier`, `datasetName`, optional `deliveryState`, `deliveredThrough`, `lastDeliveryTime`) per stored, non-deleted subscription in the requested catalog, honouring `maxResults` and round-tripping `nextToken` (token must match `^[A-Za-z0-9+/=_-]+$`).
4. **TagResource** (`POST /TagResource`) — input `resourceArn`, `catalog`, `tags`. Must add-or-overwrite tags on the stored subscription; unknown ARN => `ResourceNotFoundException`.
5. **ListTagsForResource** (`POST /ListTagsForResource`, `@readonly`) — input `resourceArn`, `catalog`. Must return the required `tags` map exactly as last stored (from create + TagResource), never an empty canned map.
6. **DeleteDataSubscription** (`POST /DeleteDataSubscription`, `@idempotent`) — input `catalog` + `dataSubscriptionIdentifier`. Must mark the stored subscription deleted (set `deleteTimestamp`, move `deliveryStatus` to `Deleted` and `deliveryState` to `CANCELLED`) so that a later `ListDataSubscriptions` omits it while `GetDataSubscription` still returns it. Calling it twice must succeed both times; unknown identifier => `ResourceNotFoundException`.

Every one of these must compute its response from the shared engine store reached via `crate::state::service_state(&*self.engine)` — no canned responses, no echoing the input back without storing it, no random identifier that is never persisted. A create followed by a get/list/tag-list must observe exactly what was created.

## State Model

In `src/state.rs`, on `ComAmazonawsPartnercentralanalyticsPartnercentralanalyticsState`:

- `subscriptions: BTreeMap<String /* subscription ARN */, DataSubscription>`
- `client_tokens: HashMap<(String /* catalog */, String /* clientToken */), String /* subscription ARN */>` — for `CreateDataSubscription` idempotency and for raising `IdempotentParameterMismatchException` when the same token arrives with different parameters.

```rust
struct DataSubscription {
    arn: String,                       // dataSubscriptionIdentifier
    catalog: String,                   // "AWS" | "Sandbox"
    dataset_name: String,
    delivery_method: DeliveryMethod,   // S3
    s3_arn: String,
    kms_key_arn: String,
    create_timestamp: DateTime,
    delete_timestamp: Option<DateTime>,
    delivery_status: DeliveryStatus,   // Initiated|Pending|Created|Create_Failed|Deleted|Delete_Failed
    delivery_status_message: Option<String>,
    delivery_state: Option<DeliveryState>, // ACTIVE|INITIAL_DELIVERY|DELAYED|ACTION_NEEDED|CANCELLED
    delivery_state_message: Option<String>,
    delivered_through: Option<DateTime>,   // == deliveryCompleteness
    last_delivery_time: Option<DateTime>,
    initial_delivery_progress: Option<InitialDeliveryProgress>, // { days_delivered, days_total }
    client_token: Option<String>,
    tags: BTreeMap<String, String>,
}
```

A deleted subscription stays in `subscriptions` (so `GetDataSubscription` can still return it) and is filtered out of `ListDataSubscriptions`.

### Out of scope for this slice

`UntagResource` stays scaffolded and is filed separately, as are the destination-validation error paths (`S3AccessException`, `KmsKeyAccessException`, `ServiceQuotaExceededException`, `ConflictException` on a duplicate active destination) and real delivery simulation (`deliveredThrough`, `lastDeliveryTime`, `initialDeliveryProgress` advancement).

### Done when

An integration test under `tests/all/` drives create → get → list → tag → list-tags → delete → get (deleted) → list (absent) against one engine and asserts the response BODIES, not just 2xx.

## Evidence

All 7 handlers are unmodified scaffolds: `grep -n 'SCAFFOLDED, NOT IMPLEMENTED' services/service-com-amazonaws-partnercentralanalytics-partnercentralanalytics/src/ops/` matches `create_data_subscription.rs:4`, `get_data_subscription.rs:4`, `list_data_subscriptions.rs:4`, `delete_data_subscription.rs:4`, `tag_resource.rs:4`, `list_tags_for_resource.rs:4`, `untag_resource.rs:4`, each reading `//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and`.

Contract quoted from OPERATIONS.md (crate root):
- `OPERATIONS.md:50-52`: "## CreateDataSubscription — **Route:** `POST /CreateDataSubscription -> 200`"; "**Input:** `catalog` (... required), `datasetName` (... required), `deliveryMethod` (DeliveryMethod, one of: S3, required), `s3Arn` (... required), `kmsKeyArn` (... required), `clientToken` (...), `tags` (map<string,string>, len 0..50)"; "**Output:** `dataSubscriptionIdentifier` (string, len 1..1023, pattern ^arn:aws:partnercentral::[0-9]{12}:catalog\\/(AWS|Sandbox)\\/ReportingData\\/[\\w]+\\/DataSubscription\\/ds-[0-9a-z]{15}$, required)".
- `OPERATIONS.md:57-60`: "## GetDataSubscription — **Route:** `POST /GetDataSubscription -> 200`", "**Traits:** @readonly", output includes "`createTimestamp` (timestamp, required), ... `deliveryStatus` (DeliveryStatus, one of: Create_Failed | Created | Delete_Failed | Deleted | Initiated | Pending, required) ... `deleteTimestamp` (timestamp), `deliveryState` (DeliveryState, one of: ACTION_NEEDED | ACTIVE | CANCELLED | DELAYED | INITIAL_DELIVERY)".
- `OPERATIONS.md:74-76`: "**Traits:** @paginated(inputToken=nextToken, outputToken=nextToken, items=dataSubscriptions), @readonly"; "**Input:** `catalog` (... required), `maxResults` (integer), `nextToken` (...)"; "**Output:** `dataSubscriptions` (list<DataSubscriptionSummary>, len ..100, required), `nextToken` (...)".
- `OPERATIONS.md:66-69`: "## DeleteDataSubscription ... **Traits:** @idempotent ... **Errors:** ... `ResourceNotFoundException (HTTP 404)`".
- `OPERATIONS.md:31` (ListTagsForResource): "**Output:** `tags` (map<string,string>, len 0..50, required)"; `OPERATIONS.md:37` (TagResource): input `resourceArn`, `catalog`, `tags` all required.

Smithy documentation (via smithy_query):
- CreateDataSubscription: "Creates a data subscription that delivers a partner analytics dataset to an S3 bucket in the caller's AWS account on a schedule. ... Subscriptions are immutable; delete and recreate to change one."
- ListDataSubscriptions: "Lists the data subscriptions owned by the calling account in the given catalog. Deleted subscriptions are not listed; use GetDataSubscription to retrieve a deleted subscription by its ARN."
- DeleteDataSubscription: "Deletes a data subscription owned by the calling account. Delivery stops immediately; data already delivered stays in the caller's bucket. Deleting an already-deleted subscription succeeds."
- GetDataSubscription: "Returns the full details of a data subscription owned by the calling account, including its delivery status and how far delivery has progressed."
- `DeliveryState` member doc for `CANCELLED`: "The subscription was deleted and no further data is delivered."
- `IdempotentParameterMismatchException`: "The supplied clientToken was used on a prior successful request with different parameters."

Crate README states the store contract: "A handler reaches this service's store through the engine held on `self`" and "Never write `engine::InMemoryEngine::new()` inside a handler" (README.md:79-102). No tests exist beyond the generated `tests/all/state_roundtrip.rs` (README.md:22).

## Steps to Reproduce

1. Start the emulator and point an AWS SDK client for `PartnerCentral Analytics` (restJson1, sigv4 signing name `partnercentral`) at it.
2. Call CreateDataSubscription{catalog:"AWS", datasetName:"PartnerOpportunities", deliveryMethod:"S3", s3Arn:"arn:aws:s3:::my-analytics-bucket", kmsKeyArn:"arn:aws:kms:us-east-1:123456789012:key/abcd-1234", clientToken:"tok-1", tags:{"team":"analytics"}} — today this returns HTTP 501 NotImplemented; it must return a `dataSubscriptionIdentifier` ARN matching the modeled pattern.
3. Repeat the identical CreateDataSubscription with clientToken "tok-1" and assert the SAME `dataSubscriptionIdentifier` comes back (no duplicate created).
4. Call GetDataSubscription{catalog:"AWS", dataSubscriptionIdentifier:<ARN>} and assert datasetName, s3Arn, kmsKeyArn, deliveryMethod and createTimestamp match what was created.
5. Call ListDataSubscriptions{catalog:"AWS", maxResults:1} and assert the new subscription's summary is present; page with the returned nextToken.
6. Call TagResource{resourceArn:<ARN>, catalog:"AWS", tags:{"env":"prod"}} then ListTagsForResource{resourceArn:<ARN>, catalog:"AWS"} and assert tags == {"team":"analytics","env":"prod"}.
7. Call DeleteDataSubscription{catalog:"AWS", dataSubscriptionIdentifier:<ARN>}; call it a second time and assert it still succeeds.
8. Call ListDataSubscriptions{catalog:"AWS"} and assert the deleted subscription is absent, then GetDataSubscription on the same ARN and assert it still returns with deleteTimestamp set and deliveryStatus/deliveryState reflecting deletion.
9. Call GetDataSubscription with an ARN that was never created and assert ResourceNotFoundException (404).
