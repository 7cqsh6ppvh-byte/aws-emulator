Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: c3b4fa78d1145b4ffce03b3770f49cb2f4beb72e

# MeterUsage's ClientToken fingerprint compares the raw Timestamp second, so an identical-after-rounding retry gets 409 IdempotencyConflictException instead of its metering record id

_Filed: 2026-12-07T05:43:59Z_
_Operation: MeterUsage | Class: error-response_

> _Note: this issue was identified against the code base at commit `c3b4fa78d1145b4ffce03b3770f49cb2f4beb72e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`MeterUsage` has two idempotency paths that disagree about what "the same request" is, inside one handler.

The de-duplication index rounds the reported `Timestamp` DOWN to the hour (`dedup_key` -> `hour_bucket`), which is the rule the model states and the rule the handler's own module doc quotes. The `ClientToken` path does not: `meter_usage_fingerprint` hashes the RAW `timestamp_secs`, and the token lookup runs BEFORE the de-duplication lookup. So a caller that retries the same report with the same `ClientToken` but a `Timestamp` differing anywhere inside the same hour (the normal case for a client that re-stamps `now` on retry, or that reports the same hour from two slightly different clocks) is answered HTTP 409 `IdempotencyConflictException` instead of the metering record id — even though the two requests are identical after the timestamp is rounded down, and even though the de-duplication index two lines below would have replayed the stored id for exactly that pair.

A second symptom of the same fingerprint, same class: the fingerprint keeps the WIRE ORDER of `UsageAllocations` significant (it hashes `allocations.len()` and then each allocation in list order), while the same crate treats an allocation's tags, and the set of allocations itself, as unordered — its own comment states the principle ("a tag set is a set and its wire order carries no meaning") but applies it only inside one allocation. So a retry that carries the same ClientToken and the same allocation buckets listed in a different order also gets 409 rather than replaying its record.

Nothing is written in either case, so the caller's usage for that hour is reported as a conflict it cannot resolve without changing its ClientToken.

## Evidence

The model states the rule the fingerprint breaks — `smithy_query(query="doc", shape="MeterUsage")`:

> "The Timestamp request parameter is rounded down to the hour and used to enforce this once-per-hour rule for idempotency. For requests that are identical after the Timestamp is rounded down, the API is idempotent and returns the metering record ID."

The handler's own module doc quotes the same sentence as THE idempotency rule — services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src/ops/meter_usage.rs:11-14:
```
//! * The same (product, customer, dimension, hour) reported again with the SAME
//!   quantity replays the stored id — "The Timestamp request parameter is rounded
//!   down to the hour and used to enforce this once-per-hour rule for idempotency" —
//!   and with a DIFFERENT quantity is a `DuplicateRequestException`.
```

One index rounds, the other does not. src/state.rs:405-425 (the de-duplication key):
```
pub fn dedup_key(... timestamp_secs: i64) -> DedupKey {
    (... hour_bucket(timestamp_secs))
}
/// The hour `timestamp_secs` falls in, as a bucket index.
pub fn hour_bucket(timestamp_secs: i64) -> i64 { timestamp_secs.div_euclid(USAGE_BUCKET_SECS) }
```
src/state.rs:500-511 (the ClientToken fingerprint) hashes the raw second:
```
pub fn meter_usage_fingerprint(
    product_code: &str, dimension: &str, timestamp_secs: i64, quantity: Quantity,
    allocations: &[UsageAllocation],
) -> u64 {
    ...
    timestamp_secs.hash(&mut hasher);
```

And the token path is judged FIRST, so the rounding index never gets the chance — src/ops/meter_usage.rs:381-406:
```
let fingerprint = crate::state::meter_usage_fingerprint(
    &input.product_code, &input.usage_dimension, timestamp_secs, quantity, &allocations,
);
if let Some(entry) = input.client_token.as_deref().and_then(|token| state.idempotency.get(token)) {
    if entry.request_fingerprint != fingerprint {
        return Err(MeterUsageErrorModeled::IdempotencyConflictException(...
```
while src/ops/meter_usage.rs:411-421 passes the SAME raw `timestamp_secs` into `dedup_entry`, which rounds it:
```
let already_metered = state.dedup_entry(&input.product_code, "", &customer, &input.usage_dimension, timestamp_secs).cloned();
```

The allocation-order half, both sides in this crate — src/state.rs:497-499 states the principle and src/state.rs:512-528 applies it only within one allocation:
```
/// Tags within one allocation are sorted, because a tag set is a set and its wire
/// order carries no meaning.
...
    allocations.len().hash(&mut hasher);
    for allocation in allocations {
```
while src/state/quantity.rs:261-272 and :325-330 normalise the allocations themselves:
```
/// The tag set of an allocation, normalized so two allocations carrying the same tags
/// in a different order compare equal.
fn allocation_tag_set(...)
...
    let mut tag_sets: Vec<Vec<(String, String)>> = allocations.iter().map(allocation_tag_set).collect();
    tag_sets.sort();
```

Test coverage: nothing pins either case. `tests/all/metering_loop.rs:888-936` (`meter_usage_client_token_replays_or_conflicts`) is the only ClientToken test; its rows vary only the quantity, the dimension and the allocations (`:896-905`, `:925-933`), and the retry reuses the SAME constant `"Timestamp": now - 60` (`:912`), so a retry differing only within the hour is never exercised, and no row reorders an allocation list. `meter_usage_deduplicates_within_the_reported_hour` (`:796-885`) sends no `ClientToken` at all, which is why the hour rounding looks correct there.

## Steps to Reproduce

1. Seed the engine as tests/all/metering_loop.rs::seeded does (a published PRODUCT with dimension "Users" and the caller account in entitled_customers).
2. POST / with X-Amz-Target: AWSMPMeteringService.MeterUsage, presenting a security token, body {"ProductCode": "<PRODUCT>", "UsageDimension": "Users", "UsageQuantity": 10, "Timestamp": <now-600>, "ClientToken": "11111111-2222-4333-8444-555555555555"}. Observe HTTP 200 and a MeteringRecordId.
3. Retry the identical request with the SAME ClientToken but "Timestamp": <now-540> — the same hour, 60 seconds later, i.e. identical after the Timestamp is rounded down.
4. Observe HTTP 409 IdempotencyConflictException (src/ops/meter_usage.rs:393-402) instead of the stored MeteringRecordId, although src/state.rs:417 would have bucketed both reports into the same hour and src/ops/meter_usage.rs:411-434 would have replayed the stored id had the request carried no ClientToken.
5. Drop the ClientToken from both requests and repeat: the second call now answers 200 with the first call's MeteringRecordId — the two idempotency paths of one handler disagree about the same pair of requests.
6. Second symptom: send {"UsageQuantity": 4, "UsageAllocations": [{"AllocatedUsageQuantity": 1, "Tags": [{"Key": "team", "Value": "blue"}]}, {"AllocatedUsageQuantity": 3, "Tags": [{"Key": "team", "Value": "red"}]}], "ClientToken": "<fresh>"}, then retry with the two allocation objects swapped — observe HTTP 409 even though src/state/quantity.rs:325-330 treats the allocation list as an unordered set of tag buckets.
