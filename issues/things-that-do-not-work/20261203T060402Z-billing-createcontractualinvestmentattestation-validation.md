Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: b89dd4d632ecb76189ac38b5ae7cbdafbeedeab5

# An attestation is accepted past the investment summary's recorded maxAllowedInvestmentDisbursementValue ceiling, which nothing ever reads

_Filed: 2026-12-03T06:04:02Z_
_Operation: CreateContractualInvestmentAttestation | Class: validation_

> _Note: this issue was identified against the code base at commit `b89dd4d632ecb76189ac38b5ae7cbdafbeedeab5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

CreateContractualInvestmentAttestation weighs the value a submission claims against ONE ceiling only: the per-investment restriction cap (`terms.binding_cap_minor()`). The ceiling the contract records on the investment SUMMARY — the modelled `InvestmentSummary$maxAllowedInvestmentDisbursementValue`, "the maximum monetary value that can be disbursed against the investment summary, inclusive of all outcomes combined under the summary" — is stored by this crate (`ContractualInvestmentSummary::max_allowed_disbursement`, documented in the crate's own words as "the ceiling the contract puts on what the summary can disburse") and reported by ListContractualInvestmentSummaries, but no code in `src/` ever reads it for a decision: `grep max_allowed` finds only the struct field, the summary projection that echoes it, and tests that set it to `None`.

So a summary whose recorded ceiling is, say, 1000.00 accepts attestations whose combined claimed value is 5000.00 — each one answered 200 with a fresh `attestationId` and persisted — as long as every individual investment's own restriction caps admit it (an investment recording no restriction caps at all admits any value, since `binding_cap_minor()` is `None` and the gate is skipped entirely). The ceiling the read reports as the summary's maximum is therefore a value a client can read but that the write plane does not honour.

The sibling cap in the same handler shows what is missing and that the machinery exists: it measures the claim against "the value already disbursed against the investment plus the value the attestations still on their way to a disbursement claim" and refuses with the modelled `ConflictException` naming the capped resource. The summary-level ceiling needs the same accumulation taken over every investment of the summary rather than one.

## Evidence

Model (smithy_query query="shape" shape="InvestmentSummary"), member `maxAllowedInvestmentDisbursementValue`: "The maximum monetary value that can be disbursed against the investment summary, inclusive of all outcomes combined under the summary."

The crate stores it and repeats that sentence — services/service-com-amazonaws-billing-awsbilling/src/state/contractual_investments.rs:269-272: "/// The ceiling a contract puts on one investment summary — \"the maximum\n/// monetary value that can be disbursed against the investment summary,\n/// inclusive of all outcomes combined under the summary\" (the modeled\n/// `InvestmentSummary$maxAllowedInvestmentDisbursementValue`)." and :309-312: "/// The ceiling the contract puts on what the summary can disburse, or\n/// `None` for a summary it states none for ... pub max_allowed_disbursement: Option<InvestmentDisbursementCeiling>,"

It is reported — src/ops/list_contractual_investment_summaries.rs:254-260: "max_allowed_investment_disbursement_value: stored\n            .max_allowed_disbursement\n            .as_ref()\n            .map(|ceiling| Amount { ... })".

And it is never consulted by the writer — src/ops/create_contractual_investment_attestation.rs:412-446 is the ONLY cap gate, and it is the per-investment one: "// \"A restriction that caps the value that can be disbursed for an\n// investment. The cap applies for each attestation window.\" ...\nif let Some(cap_minor) = terms.binding_cap_minor() {\n    let claimed_minor = terms.disbursed_value_minor.saturating_add(\n        state.attested_value_claimed_minor(\n            &input.contract_arn,\n            &input.investment_summary_id,\n            &input.investment_id,\n        ),\n    );" — the accumulation is keyed by `investment_id`, so nothing sums a summary's outcomes together. No comment, doc or test in the crate states a reason for leaving the summary ceiling unenforced.

Test coverage: tests/all/contractual_investment_attestations.rs:972 `the_recorded_window_and_the_investments_cap_bound_what_can_be_attested` pins the per-investment cap; every attestation test seeds `max_allowed_disbursement: None` (tests/all/contractual_investment_attestations.rs:269, tests/all/contractual_investment_attestation_listing.rs:227), so no test exercises the summary ceiling at all — it is only asserted as a reported field in tests/all/contractual_investment_summaries.rs:389.

## Steps to Reproduce

1. Record a private pricing contract with an investment summary whose `max_allowed_disbursement` is 1000.00 USD, holding two OUTCOME_BASED investments whose own `restriction_caps_minor` are empty (no restriction) and whose attestation windows are open.
2. Call CreateContractualInvestmentAttestation for the first investment with an `attestationDetails.attestationValue.attestationAmount` of USD 900.00 — answered 200 with an attestationId.
3. Call CreateContractualInvestmentAttestation for the second investment of the SAME summary with USD 900.00 — answered 200 again, so 1800.00 is now claimed against a summary the contract caps at 1000.00.
4. Call ListContractualInvestmentSummaries and read `maxAllowedInvestmentDisbursementValue` = 1000.00 USD, then ListContractualInvestmentAttestations and sum the two pending `attestedValue` amounts: the store holds claims past the ceiling the read reports.
