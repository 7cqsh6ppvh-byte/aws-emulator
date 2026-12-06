Issue-Severity: MEDIUM
Issue-Gap-Class: event-propagation
Issue-Commit: 32a30a0a3f063386e39b1f85734dbe6f48234104

# Nothing in src/ ever records an investment summary, so the whole contractual-investment surface is empty-or-404 for every request a client can make

_Filed: 2026-12-03T09:20:37Z_
_Operation: ListContractualInvestmentSummaries | Class: event-propagation_

> _Note: this issue was identified against the code base at commit `32a30a0a3f063386e39b1f85734dbe6f48234104`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The three contractual-investment reads and the one write are fully implemented against `ComAmazonawsBillingAwsbillingState::contractual_investments`, but no production path in this crate ever puts an entry in that map. `Default` starts it empty and the only writer, `record_contractual_investment_summary`, has exactly one caller in the whole repository: this crate's in-process test suite.

The consequences for a wire client are:

* `ListContractualInvestmentSummaries` answers HTTP 200 with `items: []` for every provisioned contract, whatever `maxResults`/`nextToken` it carries — so the summary projection (`investmentName`, `investmentType`, `maxAllowedInvestmentDisbursementValue`) and the paging are exercised over a store that is empty for the whole life of the emulator;
* `ListContractualInvestments` answers 404 `ResourceNotFoundException` ("investment summary") for EVERY `investmentSummaryId` a client can name, because `contractual_investment_summary` can only ever return `None`;
* `CreateContractualInvestmentAttestation` answers the same 404 before it reaches any of its own rules, so no attestation can ever be created — which in turn makes `ListContractualInvestmentAttestations` permanently empty.

This crate has already decided how to handle a record negotiated with AWS outside the API: the private pricing CONTRACTS the investments hang off are provisioned into the store at construction (`private_pricing_contracts: provisioned_private_pricing_contracts(now)`), on the stated ground that "a private pricing contract is negotiated with Amazon Web Services outside this API, so no call of this service mints one and the agreements the account holds are provisioned here, with the store". The investment TERMS of those very contracts are left empty on exactly the same ground, so the crate provisions the contract but nothing a caller can read inside it. The already-fixed sibling issue `20261129T065525Z-billing-listcontracts-event-propagation` is the identical gap one level up.

## Evidence

The state field admits the gap — services/service-com-amazonaws-billing-awsbilling/src/state.rs:996-1000:
```
    /// Empty on a fresh emulator: an investment is a TERM of a contract
    /// negotiated with Amazon Web Services outside this API, so no call of this
    /// service mints one — see the `contractual_investments` module.
    pub contractual_investments: BTreeMap<String, ContractualInvestmentSummary>,
```
and `Default` starts it empty, directly BELOW the contrasting decision taken for the contracts themselves — src/state.rs:1106-1117:
```
            // A private pricing contract is negotiated with AWS outside this
            // API, so no call of this service mints one and the agreements the
            // account holds are provisioned here, with the store — the way the
            // PRIMARY view above and the price schedule below are. Their terms
            // are read off the civil calendar around this instant, so each one
            // covers the emulator's own present.
            private_pricing_contracts: provisioned_private_pricing_contracts(now),
            // An investment is a TERM negotiated into such a contract, which
            // the agreements above award none of, and nothing has been attested
            // against one.
            contractual_investments: BTreeMap::new(),
            investment_attestations: BTreeMap::new(),
```

The only writer — src/state/contractual_investments.rs:562-574:
```
    pub fn record_contractual_investment_summary(
        &mut self,
        summary: ContractualInvestmentSummary,
    ) -> bool {
        let key = summary.key();
        ...
        self.contractual_investments.insert(key, summary);
```
A repo-wide grep for `record_contractual_investment_summary` finds that declaration, its doc reference (src/state/contractual_investments.rs:13) and FOUR test call sites only — e.g. services/service-com-amazonaws-billing-awsbilling/tests/all/contractual_investment_summaries.rs:224-232:
```
fn record_summary(engine: &Arc<engine::InMemoryEngine>, summary: ContractualInvestmentSummary) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    let named = summary.investment_summary_id.clone();
    assert!(
        state.record_contractual_investment_summary(summary),
```
(the same in-process seeding at tests/all/contractual_investments.rs:198, tests/all/contractual_investment_attestations.rs:260 and tests/all/contractual_investment_attestation_listing.rs:218) — a path no wire client has.

The reads are wholly keyed on that store. src/ops/list_contractual_investment_summaries.rs:363-370:
```
        let mut remaining = state
            .contractual_investment_summaries_of(&input.contract_arn)
            .map(|(_, held)| held)
```
src/ops/list_contractual_investments.rs:451-459 — the permanent 404:
```
        let summary = state
            .contractual_investment_summary(&input.contract_arn, &input.investment_summary_id)
            .ok_or_else(|| {
                resource_not_found(
                    "investment summary",
                    &input.investment_summary_id,
                    crate::state::INVESTMENT_SUMMARY_RESOURCE_TYPE,
                )
            })?;
```
src/ops/create_contractual_investment_attestation.rs:308-325 — the same, so no attestation is reachable:
```
        let investment = state
            .contractual_investment_summary(&input.contract_arn, &input.investment_summary_id)
            .ok_or_else(|| {
                resource_not_found(
                    "investment summary",
```

The model says these summaries are what the operation exists to return — `smithy_query(query="doc", shape="ListContractualInvestmentSummaries")`: "Lists the investment summaries within a specific private pricing contract. This operation is read-only and paginated.", and `InvestmentSummary$investmentSummaryId`: "Pass this value to `ListContractualInvestments` to list the investments within the summary, and to `CreateContractualInvestmentAttestation` to attest an investment." — a value no client of this emulator can ever obtain.

Test coverage: every non-empty assertion in tests/all/contractual_investment_summaries.rs, contractual_investments.rs, contractual_investment_attestations.rs and contractual_investment_attestation_listing.rs first seeds the store in-process through `record_contractual_investment_summary`; nothing in those suites reaches the store through an operation.

## Steps to Reproduce

1. Boot the emulator and point an awsJson1_0 `billing` client at it (the harness in tests/all/contractual_investment_summaries.rs, minus its in-process `record_summary` seeding).
2. Call `ListContracts` with an empty body and take any `arn` from `items` — the contracts provisioned at src/state.rs:1112 are there.
3. Call `ListContractualInvestmentSummaries(contractArn=<that arn>)`: observe HTTP 200 with `{"items": []}` and no `nextToken`, for every `maxResults` 1..100.
4. Call `ListContractualInvestments(contractArn=<that arn>, investmentSummaryId=<any value matching ^[a-zA-Z0-9_\\-]+$>)`: observe 404 ResourceNotFoundException naming the investment summary, for every possible id.
5. Call `CreateContractualInvestmentAttestation` with any well-formed body against that contract: observe the same 404 from src/ops/create_contractual_investment_attestation.rs:308-325, so `ListContractualInvestmentAttestations` can never report an entry either.
6. grep `record_contractual_investment_summary` under `services/*/src`: the only hit is the declaration at src/state/contractual_investments.rs:562, so no sequence of client calls can place a summary in the store these four operations read.
