Issue-Severity: HIGH
Issue-Gap-Class: wrong-behavior
Issue-Commit: f5d27e81d07d3abfc1c1996e1ce25a299e46aea3

# The product catalog, token table and license table the handlers read are never populated in src/, so every operation of the service can only fail

_Filed: 2026-12-07T00:38:27Z_
_Operation: MeterUsage | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f5d27e81d07d3abfc1c1996e1ce25a299e46aea3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All four handlers compute their answer from three state maps — `products`, `registration_tokens` and `licenses` — which the crate's own state module documents as SEEDED fixtures that no request creates entries in. Nothing in `src/` ever inserts into any of the three: the state struct's only initializer is `#[derive(Debug, Default)]` (three empty `BTreeMap`s), and the only code in the whole repository that populates them is this crate's own test harness. The consequence is that on a running emulator (the router registers the service over a fresh `InMemoryEngine`) the metering loop cannot be driven at all:

* `ResolveCustomer` answers `InvalidTokenException` for every `RegistrationToken`, because `registration_tokens` is empty.
* `MeterUsage` answers `InvalidProductCodeException` for every `ProductCode`, because `products` is empty — so no record is ever appended to the ledger, and `MeteringRecordId`, the dedup rule, the `ClientToken` replay and `DryRun` are all unreachable.
* `RegisterUsage` answers `InvalidProductCodeException` for every product, so no signature is ever minted.
* `BatchMeterUsage` answers `InvalidProductCodeException` for a product-named batch and `InvalidLicenseException` for a license-named one (`licenses` is empty too), so `Results`/`UnprocessedRecords` are never computed.

The handler docs state the opposite of what the code can deliver ("Everything the answer depends on is persisted state: the product's published dimensions and entitled customers"), and the state doc asserts the maps are "Seeded" — a rule nothing under it fulfils. Every behaviour this crate implements is therefore observable only from a test that reaches into the engine and inserts the fixtures itself.

## Evidence

The state module asserts the maps are seeded fixtures — services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src/state.rs:290-304:
```
/// Every store a caller can grow is bounded. The two seeded maps
/// (`registration_tokens`, `products`) are fixtures no request writes to; ...
#[derive(Debug, Default)]
pub struct ComAmazonawsMarketplacemeteringAwsmpmeteringserviceState {
    /// Registration tokens, keyed by the token itself. Seeded; a lookup never
    /// creates one, so no request grows this map.
    pub registration_tokens: BTreeMap<String, TokenEntry>,
    /// The published products, keyed by `ProductCode`. Seeded; no request grows it.
    pub products: BTreeMap<String, Product>,
    /// The granted licenses, keyed by `LicenseArn`. Seeded; a metering call only ever
    /// reads them, so no request grows this map.
    pub licenses: BTreeMap<String, License>,
```
and src/state/licenses.rs:11-14: "A license is granted out of band (a buyer's purchase), exactly like a registration token, so it is seeded into state and NEVER created by a metering call".

But `#[derive(Debug, Default)]` (state.rs:295) is the only initializer, and the only `insert` into any of the three maps in the whole tree is in the TEST harness — services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/tests/all/metering_loop.rs:166-199:
```
        state.products.insert(
            PRODUCT.to_string(),
            Product { ... },
        );
...
        for row in token_rows() {
            state
                .registration_tokens
                .insert(row.token.to_string(), row.entry);
        }
        for (license_arn, license) in license_rows() {
            state.licenses.insert(license_arn.to_string(), license);
        }
```
(grep for `products.insert|registration_tokens|licenses.insert` across `services/**/*.rs` returns, for this crate, only `src/state.rs` doc lines, `src/ops/resolve_customer.rs:203` (a read) and `tests/all/metering_loop.rs`.)

What the handlers then do with an empty map:
* src/ops/meter_usage.rs:317-323 — `let product = state.products.get(&input.product_code).ok_or_else(|| MeterUsageErrorModeled::InvalidProductCodeException(...))?;`
* src/ops/resolve_customer.rs:202-209 — `state.registration_tokens.get(&input.registration_token).ok_or_else(|| ... InvalidTokenException { message: Some("Registration token is invalid") })?`
* src/ops/register_usage.rs:249-255 — `state.products.get(&input.product_code).ok_or_else(|| ... InvalidProductCodeException ...)`
* src/ops/batch_meter_usage.rs:323-332 / 413-417 — `if !state.products.contains_key(&named_product_code) { return Err(... InvalidProductCodeException ...) }` and `state.licensed_product(&licensed_usages).ok_or_else(|| ... InvalidLicenseException ...)`

The handler doc that this contradicts — src/ops/meter_usage.rs:5-9: "Appends one metering record to this service's ledger and returns the `MeteringRecordId` it stored the record under. Everything the answer depends on is persisted state: the product's published dimensions and entitled customers, the hour bucket the reported `Timestamp` falls in...".

The service is registered over a bare engine with no seeding step — core/router/src/lib.rs:687: `router.register_service(service_com_amazonaws_marketplacemetering_awsmpmeteringservice::EmulatedService::new(engine.clone()));`

Test coverage: every happy path in tests/all/metering_loop.rs runs through `fn seeded()` (metering_loop.rs:146-216), which inserts the fixtures directly into the engine state before the router is built, so no test exercises the service as a client reaches it.

## Steps to Reproduce

1. Start the emulator (the router registers this service over a fresh `InMemoryEngine`: core/router/src/lib.rs:687) without any test harness touching the engine state.
2. POST / with `X-Amz-Target: AWSMPMeteringService.ResolveCustomer` and any `RegistrationToken` → HTTP 400 `InvalidTokenException`; no token can ever resolve because `registration_tokens` is empty.
3. POST / with `X-Amz-Target: AWSMPMeteringService.MeterUsage` for any `ProductCode`/`UsageDimension`/`Timestamp` → HTTP 400 `InvalidProductCodeException` from src/ops/meter_usage.rs:317-323, so no metering record is ever stored and no `MeteringRecordId` is ever returned.
4. POST / with `AWSMPMeteringService.RegisterUsage` → HTTP 400 `InvalidProductCodeException`; POST / with `AWSMPMeteringService.BatchMeterUsage` → HTTP 400 `InvalidProductCodeException` (product-named) or `InvalidLicenseException` (license-named).
5. Grep the crate for a writer of the three maps: `rg 'products\.insert|registration_tokens\.insert|licenses\.insert' services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src` returns nothing.
