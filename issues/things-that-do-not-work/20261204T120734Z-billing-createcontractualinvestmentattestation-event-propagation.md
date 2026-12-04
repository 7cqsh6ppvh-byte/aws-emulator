Issue-Severity: MEDIUM
Issue-Gap-Class: event-propagation
Issue-Commit: addf8642a79ded7fc09ff5dcab1b8c815e5aa038

# No path in src/ ever moves an attestation past PENDING_C_LEVEL_APPROVAL, so PENDING_REVIEW/REJECTED/DISBURSED are unreachable, rejectionReasons is always absent and an investment's cap is claimed forever

_Filed: 2026-12-04T12:07:34Z_
_Operation: CreateContractualInvestmentAttestation | Class: event-propagation_

> _Note: this issue was identified against the code base at commit `addf8642a79ded7fc09ff5dcab1b8c815e5aa038`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateContractualInvestmentAttestation` mints every attestation with the single status `PENDING_C_LEVEL_APPROVAL`, and the only other two writes of `ContractualInvestmentAttestation::status` anywhere in `src/` are the cancellation pair (`PENDING_CANCELLATION` when a cancellation is asked for, `CANCELLED` when the clock settles it). Nothing in `src/` ever writes `PENDING_REVIEW`, `REJECTED` or `DISBURSED`, and nothing ever grows an investment's `disbursed_value_minor`.

Three consequences are observable on the wire:

1. `ListContractualInvestmentAttestations` reports `attestationStatus` as `PENDING_C_LEVEL_APPROVAL` for every submitted attestation forever (or `PENDING_CANCELLATION`/`CANCELLED` if the caller cancels it). The model's lifecycle — "The values `DISBURSED`, `REJECTED`, and `CANCELLED` are terminal" — can only ever reach `CANCELLED`, the one branch a caller drives itself.
2. `rejectionReasons` can never be populated, because the only status it is reported for is never written; `isCancellable` is therefore `true` for the whole life of every attestation.
3. The restriction-cap accounting in the create handler is never released. `attested_value_claimed_minor` counts every attestation that is not `REJECTED`/`CANCELLED`/`DISBURSED`, and the handler measures the investment's cap against it, so each submitted attestation consumes the cap permanently: the awarded value is never disbursed into `disbursed_value_minor` (which `ListContractualInvestments` reports as `disbursedValue`) and never released by a review, so a second legitimate attestation of the same investment is refused 409 forever.

The crate is not missing the machinery for this: it already owns the clock-settled transition pattern (`settle_due_cancellations`, which every attestation handler calls before it reads the store) and it already has code written to branch on the statuses no production path can produce (`is_terminal`, `claims_value`, whose own doc explains what a `DISBURSED` attestation means for the investment's recorded disbursed value). This is the same shape of gap as the already-fixed "Nothing in src/ ever moves a billing view out of HEALTHY, so every BillingViewHealthStatusException gate is unreachable and healthStatus is a constant" in this crate.

## Evidence

The modelled lifecycle — smithy_query(query="shape", shape="InvestmentAttestationStatus"):
```
"values": ["PENDING_REVIEW", "PENDING_C_LEVEL_APPROVAL", "PENDING_CANCELLATION", "REJECTED", "CANCELLED", "DISBURSED"]
"The current state of a submitted investment attestation in its lifecycle. ... The values DISBURSED, REJECTED, and CANCELLED are terminal. The values PENDING_REVIEW, PENDING_C_LEVEL_APPROVAL, and PENDING_CANCELLATION indicate the attestation is still in progress."
```
and `InvestmentAttestation$rejectionReasons`: "The reasons the attestation was rejected. This value is present only when `attestationStatus` is `REJECTED`."

The only status a create can mint — services/service-com-amazonaws-billing-awsbilling/src/ops/create_contractual_investment_attestation.rs:475-478:
```
            // "This operation starts an asynchronous review and returns an
            // attestationId while the attestation is pending": what the
            // attestation waits for first is the executive's click-to-accept.
            status: crate::state::ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL.to_string(),
```
and the reasons it can never carry — create_contractual_investment_attestation.rs:483-485:
```
            // Nothing has rejected the attestation, and the reasons are
            // reported "only when attestationStatus is REJECTED".
            rejection_reasons: Vec::new(),
```

Every write of the field in the whole crate (`grep "status = |status:"` over `src/`): only create_contractual_investment_attestation.rs:478 (`PENDING_C_LEVEL_APPROVAL`), src/state/contractual_investments.rs:600 (`self.status = ATTESTATION_STATUS_PENDING_CANCELLATION.to_string();`) and src/state/contractual_investments.rs:685 (`held.status = ATTESTATION_STATUS_CANCELLED.to_string();`). The three remaining constants are declared and never written — src/state/contractual_investments.rs:53-69:
```
/// `PENDING_REVIEW`, the status of an attestation under review by Amazon Web
/// Services.
pub const ATTESTATION_STATUS_PENDING_REVIEW: &str = "PENDING_REVIEW";
...
/// `REJECTED`, a terminal status (same doc).
pub const ATTESTATION_STATUS_REJECTED: &str = "REJECTED";

/// `DISBURSED`, a terminal status (same doc).
pub const ATTESTATION_STATUS_DISBURSED: &str = "DISBURSED";
```

The code written for a status that can never occur — src/state/contractual_investments.rs:559-568:
```
    /// Whether the attestation is still in progress, i.e. its value is still
    /// claimed against the investment: the complement of [`Self::is_terminal`]
    /// for every status except `DISBURSED`, whose value HAS been disbursed and
    /// is counted by the investment's own disbursed value instead.
    pub fn claims_value(&self) -> bool {
```
and the cap it feeds — src/state/contractual_investments.rs:734-752:
```
    /// A rejected or cancelled attestation claims nothing — its value was never
    /// awarded — and a disbursed one is already counted by the investment's own
    /// recorded disbursed value, so the sum covers the attestations still on
    /// their way to a disbursement. It is what an investment's restriction cap
    /// is measured against, so two submissions cannot each fit under a cap that
    /// only one of them does.
```
measured in the create handler at create_contractual_investment_attestation.rs:423-430:
```
        if let Some(cap_minor) = terms.binding_cap_minor() {
            let claimed_minor = terms.disbursed_value_minor.saturating_add(
                state.attested_value_claimed_minor(
```
where `disbursed_value_minor` is only ever READ (create_contractual_investment_attestation.rs:424 and src/ops/list_contractual_investments.rs:366 `disbursed_value: amount(&stored.currency_code, terms.disbursed_value_minor)`) and never written by any handler.

The clock-settled transition the crate DOES implement, which the missing ones would follow — src/state/contractual_investments.rs:657-668:
```
    /// Take every attestation whose requested cancellation has fallen due by
    /// `now` to the terminal `CANCELLED`, dating the record at the instant the
    /// cancellation took effect rather than at this reading of the clock.
    ...
    pub fn settle_due_cancellations(&mut self, now: SystemTime) {
```
called by all three attestation handlers (create_contractual_investment_attestation.rs:266, cancel_contractual_investment_attestation.rs:281, list_contractual_investment_attestations.rs:440).

The wire projection that can only ever report the frozen status — src/ops/list_contractual_investment_attestations.rs:340 and :358-362:
```
            attestation_status: stored.status.clone(),
...
            rejection_reasons: optional_list(stored.rejection_reasons.clone()),
            // "You can cancel an attestation only while it is still pending":
            // the record's own status decides it, so the flag moves with the
            // status rather than being stored beside it.
            is_cancellable: Some(stored.is_cancellable()),
```

Test coverage: the other statuses are exercised ONLY by planting records straight into the store — tests/all/contractual_investment_attestation_listing.rs:321/334/347 and :521/535/549 build `ATTESTATION_STATUS_PENDING_REVIEW`, `ATTESTATION_STATUS_REJECTED` and `ATTESTATION_STATUS_DISBURSED` records by hand, and tests/all/attestation_cancellation.rs:393/414/421 does the same; no test drives an attestation out of `PENDING_C_LEVEL_APPROVAL` through the API, because no code can.

## Steps to Reproduce

1. Provision a private pricing contract with an OUTCOME_BASED investment carrying a restriction cap (the store's own recording seam, as tests/all/contractual_investment_attestations.rs does).
2. Call CreateContractualInvestmentAttestation for that investment with an attested value under the cap; note the returned attestationId.
3. Call ListContractualInvestmentAttestations for the contract: the entry reports attestationStatus=PENDING_C_LEVEL_APPROVAL, no rejectionReasons and isCancellable=true.
4. Wait any length of time and call ListContractualInvestmentAttestations again: the status is unchanged — grep src/ for writes of the attestation status and find only create_contractual_investment_attestation.rs:478, state/contractual_investments.rs:600 and :685, none of which can produce PENDING_REVIEW, REJECTED or DISBURSED.
5. Call ListContractualInvestments for the same investment: disbursedValue is still the provisioned value — nothing ever grows it.
6. Submit a second attestation for the same investment whose value would fit under the cap only once the first is disbursed: it is refused 409 ConflictException ("exceeds the ... still available under the ... cap") forever, because attested_value_claimed_minor keeps counting the first attestation that can never reach DISBURSED.
