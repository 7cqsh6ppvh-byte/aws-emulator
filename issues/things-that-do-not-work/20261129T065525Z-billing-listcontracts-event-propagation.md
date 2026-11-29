Issue-Severity: MEDIUM
Issue-Gap-Class: event-propagation
Issue-Commit: cc8e834e4d9284c99dddfcdde1f98de11147d583

# Nothing in src/ ever records a private pricing contract, so ListContracts answers the empty list for every request a client can make

_Filed: 2026-11-29T06:55:25Z_
_Operation: ListContracts | Class: event-propagation_

> _Note: this issue was identified against the code base at commit `cc8e834e4d9284c99dddfcdde1f98de11147d583`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListContracts` is fully implemented against `ComAmazonawsBillingAwsbillingState::private_pricing_contracts`: it pages that store, filters it to the contracts whose ARN names the caller's account, and projects each record into the modeled `ContractSummary`. But no production path in this workspace ever writes an entry into that store. The store's writer `record_private_pricing_contract` has exactly ONE caller, this crate's own in-process test suite, and the `Default` impl of the state starts the map empty — unlike `billing_views`, which is seeded with the account's PRIMARY view.

The consequence is that every wire request to `ListContracts`, whatever `maxResults`/`nextToken` it carries, is answered 200 with `items: []`. The ARN-account scoping, the ARN-ordered walk, the `ContractSummary` projection (term interval, contract type, `associationStatus`, `lastUpdatedAt`) and the pagination are all exercised over a store that is empty for the entire life of the emulator, so a client can never observe a single contract summary — and no sequence of client calls can put one there. This is the same shape of gap as the already-filed "nothing in src/ ever records a credit allocation" and "nothing in src/ ever records Support-eligible spend" issues, for a read that has no issue of its own yet.

## Evidence

The store's own module doc admits the gap — services/service-com-amazonaws-billing-awsbilling/src/state/private_pricing_contracts.rs:6-13:
```
//! A private pricing contract is NEGOTIATED with Amazon Web Services outside
//! this API: no operation of this service mints one, which is why the store is
//! empty on a fresh emulator and the account is an eligible payer account of no
//! contract until one is recorded — the same reason the credit and
//! Support-eligible-spend stores start empty. Only this service's test suite
//! writes it today, through
//! [`ComAmazonawsBillingAwsbillingState::record_private_pricing_contract`];
//! nothing synthesises a contract.
```
The state field says the same — src/state.rs:854-863:
```
    /// Every private pricing contract an account of this emulator is an
    /// eligible payer account of, keyed and ordered by the contract's ARN, so
    /// `ListContracts` answers in a deterministic order and its page
    /// boundaries are stable. Bounded by
    /// [`PrivatePricingContract::MAX_RESIDENT`].
    ///
    /// Empty on a fresh emulator: a private pricing contract is negotiated
    /// with Amazon Web Services outside this API, so no call of this service
    /// mints one — see the `private_pricing_contracts` module.
    pub private_pricing_contracts: BTreeMap<String, PrivatePricingContract>,
```
and the `Default` impl starts it empty — src/state.rs:951: `private_pricing_contracts: BTreeMap::new(),` (contrast src/state.rs:904-905, where the same `Default` seeds `billing_views` with the account's PRIMARY view: `billing_views.insert(primary.arn.clone(), primary);`).

The only writer, with no `src/` caller anywhere — src/state/private_pricing_contracts.rs:112-123:
```
    pub fn record_private_pricing_contract(&mut self, contract: PrivatePricingContract) -> bool {
```
A repo-wide grep for `record_private_pricing_contract` / `private_pricing_contracts` finds only that declaration, the doc references, the `Default` initialiser, the reader at src/state/private_pricing_contracts.rs:136-143, the handler's doc reference at src/ops/list_contracts.rs:5 — and one test call site, services/service-com-amazonaws-billing-awsbilling/tests/all/private_pricing_contracts.rs:148: `state.record_private_pricing_contract(contract.clone()),`.

The read is wholly keyed on that store — src/ops/list_contracts.rs:263-274:
```
        let mut remaining = state
            .payer_eligible_contracts(crate::state::caller_account_id())
            .filter(|(arn, _)| {
                resume_after
                    .as_deref()
                    .is_none_or(|after| arn.as_str() > after)
            });
        let page: Vec<&crate::state::PrivatePricingContract> = remaining
            .by_ref()
            .take(limit)
```
and the handler's own header states the outcome — src/ops/list_contracts.rs:13-15:
```
//! A contract is negotiated with Amazon Web Services outside this API, so the
//! store holds none on a fresh emulator and this read then answers the empty
//! list the required `items` member still carries.
```
The model says these summaries are what the operation exists to return — `ContractSummary` doc: "A summary of a private pricing contract visible to your account. `ListContracts` returns these summaries.", with `items` `@required` on `ListContractsResponse` (OPERATIONS.md:169: "**Output:** `items` (list<ContractSummary>, required), `nextToken` ...").

Test coverage: every non-empty assertion in tests/all/private_pricing_contracts.rs first seeds the store in-process at :148 — a path no wire client has; nothing in that suite reaches the store through an operation.

## Steps to Reproduce

1. Boot the emulator and point an awsJson1_0 `billing` client at it (the harness in tests/all/private_pricing_contracts.rs, minus its in-process `record_private_pricing_contract` seeding).
2. Call `ListContracts` with an empty body: observe HTTP 200 with `{"items": []}` and no `nextToken`.
3. Repeat with `maxResults` 1..100 and with any `nextToken` value: the answer is always the empty list (a fabricated token is refused 400, so no token can ever be obtained either).
4. grep `record_private_pricing_contract` under `services/*/src`: the only hit is the declaration at services/service-com-amazonaws-billing-awsbilling/src/state/private_pricing_contracts.rs:112, so no sequence of client calls can place a contract in the store the read walks.
5. Contrast `GetBillingView` on the seeded PRIMARY view (src/state.rs:904-905), which answers from state a client can observe without in-process seeding.
