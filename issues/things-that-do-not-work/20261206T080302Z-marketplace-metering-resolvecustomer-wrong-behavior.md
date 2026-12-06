Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 2855035d78c9b62f8f6155db712f32ad08833bea

# ResolveCustomer answers a blank CustomerAWSAccountId instead of omitting the member

_Filed: 2026-12-06T08:03:02Z_
_Operation: ResolveCustomer | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `2855035d78c9b62f8f6155db712f32ad08833bea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler builds its response by filtering the EMPTY string out of `CustomerIdentifier` — the crate's documented representation of "this registration carries none" — but hands `CustomerAWSAccountId` straight through unfiltered. `TokenEntry.customer_aws_account_id` is a plain `String` on a `#[derive(Default)]` struct, and everywhere else in this same crate an empty account id means "names nobody" and is guarded against before use (`License::names_customer` tests `!self.customer_aws_account_id.is_empty()` before comparing it). So a registration token stored without an account id — a legacy registration that identifies its buyer by `CustomerIdentifier` only — is answered with `"CustomerAWSAccountId": ""`, a value the member's own modelled constraints exclude (`@length` min 1, `@pattern ^[0-9]+$`), rather than with the member left out as the optional member it is.

The two members are built in the same expression, one line apart: one applies the crate's empty-means-absent rule, its sibling skips it.

## Evidence

The handler, filtering one member and not its sibling:

- `services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src/ops/resolve_customer.rs:226-233`:
  "// `ResolveCustomerResult$CustomerIdentifier` is not populated for a new SaaS integration ... a token registered without one is stored with it empty and the member is left out of the response rather than returned blank."
  `customer_identifier: Some(token.customer_identifier.clone()).filter(|identifier| !identifier.is_empty()),`
  `product_code: Some(token.product_code.clone()),`
  `customer_aws_account_id: Some(token.customer_aws_account_id.clone()),`  ← no filter

The stored field can be empty — it is a plain `String` on a `Default`-derived struct:

- `.../src/state.rs:74-83`: `#[derive(Debug, Clone, Default)] pub struct TokenEntry { ... pub customer_identifier: String, ... pub customer_aws_account_id: String,` with the sibling documented as "EMPTY for a new-style SaaS integration, for which `ResolveCustomer` leaves the member out of the response".

The same crate treats an empty account id as naming nobody, and guards it:

- `.../src/state/licenses.rs:32-37`: "/// The buyer's AWS account id — digits only ... EMPTY for a license granted without one." and "/// The legacy `CustomerIdentifier` of the same buyer, EMPTY for a license granted to a new-style integration".
- `.../src/state/licenses.rs:49-52`: `(!self.customer_aws_account_id.is_empty() && self.customer_aws_account_id == customer) || (!self.customer_identifier.is_empty() && self.customer_identifier == customer)` — both forms are guarded against emptiness before being used as an identity.

The model constrains the member the handler blanks, and documents clients feeding it onward:

- `smithy_query(query="operation", operation="ResolveCustomer")`: `"CustomerAWSAccountId": {"target": "CustomerAWSAccountId", "length": {"min": 1, "max": 255}, "pattern": "^[0-9]+$"}` — the empty string satisfies neither.
- `ResolveCustomerResult$CustomerAWSAccountId` doc: "The `CustomerAWSAccountId` provides the Amazon Web Services account ID associated with the `CustomerIdentifier` for the individual customer. Calls to `BatchMeterUsage` require `CustomerAWSAccountId` for each `UsageRecord`."

Test coverage: nothing pins the current behaviour — every seeded token in the suite carries a non-empty account id (`tests/all/metering_loop.rs:78-139`, rows at `:85-86`, `:100-101`, `:116-117`, `:128-129`, and the expired token at `:199-209`), so the unfiltered path is never exercised.

## Steps to Reproduce

1. Seed the engine as `tests/all/metering_loop.rs::seeded` does (`:146-216`), adding one legacy-only token: `state.registration_tokens.insert("legacy-no-account-id".to_string(), TokenEntry { customer_identifier: "Lp8TgKBdc2w".to_string(), customer_aws_account_id: String::new(), product_code: PRODUCT.to_string(), license_arn: None, metadata: None, expires_at: None });`
2. POST `/` with `X-Amz-Target: AWSMPMeteringService.ResolveCustomer` and body `{"RegistrationToken": "legacy-no-account-id"}`.
3. Observe the 200 response carries `"CustomerAWSAccountId": ""` — a value outside the member's modelled `@length` 1..255 and `^[0-9]+$` — while the sibling `CustomerIdentifier` is populated.
4. Compare with the same token stored with `customer_identifier: String::new()` and a populated account id: there the empty member is OMITTED (`src/ops/resolve_customer.rs:230-231`), which is the treatment the account-id member skips.
