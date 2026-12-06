Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c3b94c8dc787ed0299a974b99633f2d3f86de11a

# BatchMeterUsage judges product entitlement against only one of a record's two customer members

_Filed: 2026-12-06T01:16:16Z_
_Operation: BatchMeterUsage | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c3b94c8dc787ed0299a974b99633f2d3f86de11a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A `UsageRecord` can identify its buyer with `CustomerIdentifier`, with `CustomerAWSAccountId`, or with both. The handler collapses the pair into ONE string (`record_customer`, which prefers a non-empty `CustomerIdentifier` and otherwise falls back to `CustomerAWSAccountId`) and tests only that one string against the product's `entitled_customers` set. So a record that names BOTH members, for a buyer the seeded product entitles under the OTHER form, is answered `CustomerNotSubscribed` and its usage is silently dropped: no metering record is written and no `MeteringRecordId` is reported, even though the store holds that buyer as entitled to the product.

The same crate does the opposite everywhere else it has to decide whether a record's buyer is the buyer a stored object belongs to: `License::names_customer` tests BOTH forms before a license is accepted as naming the record's buyer, and `record_usage` persists both forms (`customer_identifier` AND `customer_aws_account_id`) on the ledger record, so the two-form identity is a fact the crate already models. Only the product-entitlement branch reduces the record to a single form, and the state field it consults is documented as holding either form.

The fix is to compare the record's two identifying members against `entitled_customers` the way the license path already compares them, instead of comparing only the preferred one.

## Evidence

The entitlement branch tests one string:

- `services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src/ops/batch_meter_usage.rs:454` — `let customer = record_customer(&record)` … `:479` — `if !licensed && !entitled_customers.contains(&customer) {` → pushes `STATUS_CUSTOMER_NOT_SUBSCRIBED` and `continue`s without writing anything.
- `.../src/ops/batch_meter_usage.rs:556-565`: "The customer a record meters usage for: its `CustomerIdentifier` when it carries a non-empty one (the member has a `""` default, which identifies nobody), otherwise its `CustomerAWSAccountId`." — `record.customer_identifier.as_deref().filter(|identifier| !identifier.is_empty()).or(record.customer_aws_account_id.as_deref())`.

The sibling rule in this same crate tests BOTH forms:

- `.../src/state/licenses.rs:46-52`: "/// Whether this license was granted to `customer`, named in either of the two forms a record identifies its customer by" — `(!self.customer_aws_account_id.is_empty() && self.customer_aws_account_id == customer) || (!self.customer_identifier.is_empty() && self.customer_identifier == customer)`.

And the state the entitlement branch reads is documented as holding either form:

- `.../src/state.rs:106-108`: "/// The customers entitled to the product, held by `CustomerIdentifier` and/or `CustomerAWSAccountId` — both forms identify a customer on the wire." — `pub entitled_customers: BTreeSet<String>`.
- `.../src/ops/batch_meter_usage.rs:511-512` stores both forms on the ledger record: `customer_identifier: customer,` / `customer_aws_account_id: record.customer_aws_account_id.clone(),`.

Test coverage: no existing test exercises a record that names BOTH members. `tests/all/metering_loop.rs:166-179` seeds the one product with BOTH forms of every buyer in `entitled_customers` (`caller_account()`, `CUSTOMER_BY_IDENTIFIER`, `CUSTOMER_BY_ACCOUNT`), and every batch record in `batch_meter_usage_computes_a_status_per_record` (`tests/all/metering_loop.rs:1186-1191`) and in `a_presented_identifier_that_names_no_entitled_buyer_is_reported_per_record` (`:3083-3088`) names exactly ONE of the two members — so the collapse is invisible to the suite and nothing pins the current behaviour.

## Steps to Reproduce

1. Seed the engine state as `tests/all/metering_loop.rs::seeded` does, but give the product only ONE identifying form for the buyer: `Product { entitled_customers: ["315241236658".to_string()].into_iter().collect(), dimensions: {"Users"}, .. }` (the account-id form only).
2. POST `/` with `X-Amz-Target: AWSMPMeteringService.BatchMeterUsage` and body `{"ProductCode": "<that product>", "UsageRecords": [{"Timestamp": <now-60>, "CustomerIdentifier": "Lp8TgKBdc2w", "CustomerAWSAccountId": "315241236658", "Dimension": "Users", "Quantity": 1}]}`.
3. Observe `Results[0].Status == "CustomerNotSubscribed"`, no `MeteringRecordId`, and `state.metering_records` still empty — although the record names, in its `CustomerAWSAccountId`, a customer the product entitles.
4. Repeat with the license style (no `ProductCode`, the record carrying a `LicenseArn` granted to `customer_aws_account_id = "315241236658"` plus a `CustomerIdentifier` the license does not carry) and observe the license path accepts it, because `License::names_customer` tests both forms — the two paths disagree about the same record.
