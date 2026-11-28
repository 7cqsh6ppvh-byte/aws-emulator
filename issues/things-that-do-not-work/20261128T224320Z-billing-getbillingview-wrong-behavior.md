Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 27ac608296be658d4eee96666349bca639b96a4f

# derivedViewCount (and the delete-conflict gate behind it) counts billing views of OTHER accounts, the records the crate's other enumerating read skips for exactly that reason

_Filed: 2026-11-28T22:43:20Z_
_Operation: GetBillingView | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `27ac608296be658d4eee96666349bca639b96a4f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ComAmazonawsBillingAwsbillingState::derived_view_arns` enumerates `self.billing_views.values()` with NO account predicate. It is the one enumerating walk of the view store that does not apply `state::is_caller_account_view`, although the crate states on that very helper that an enumerating read applies it per candidate so that "a record of another account is no more observable through a listing than through an ARN" — and `ListBillingViews` applies it, with that reasoning spelled out in its own loop.

Two paths consume the unscoped answer:

1. `GetBillingView` reports its length as `derivedViewCount` ("the number of billing views that use this billing view as a source"). A record the store holds under an ARN of ANOTHER account that names one of the caller's views as a source therefore raises the caller's `derivedViewCount` — a read of the caller's own view discloses that a view exists in another account, which is precisely what the crate (and its cross-account suite) claims this API never does. The same handler, asked about that foreign record by ARN, answers 403 and discloses nothing.

2. `DeleteBillingView` uses the same list as its conflict gate: a foreign-account view that names the caller's view as a source makes the delete answer `ConflictException` ("is a source view of N billing view(s); retry with force set to true") naming a count of resources the caller can neither see nor address, so the refusal is unresolvable from the caller's own account. With `force: true`, `forget_view` then walks `self.billing_views.values_mut()` and rewrites that other account's record — stripping a source from it and moving its `updatedAt` / `viewDefinitionLastUpdatedAt`.

One fix at the helper (or at both call sites) covers both: the derived views of a view are the views of the caller's own account that draw from it, exactly as `ListBillingViews` decides which views are part of its sequence. Foreign-account records are a state this crate's own test harness creates and keeps a whole suite for (`CreateBillingView` only ever mints ARNs in the caller's account), and no test pins or justifies counting them: every `derivedViewCount` assertion in the suite is over own-account views only.

## Evidence

The unscoped enumeration — services/service-com-amazonaws-billing-awsbilling/src/state.rs:975-984:
```
    /// The ARNs of the views that use `arn` as one of their source views —
    /// the resources a delete would break, and the count `derivedViewCount`
    /// reports.
    pub fn derived_view_arns(&self, arn: &str) -> Vec<String> {
        self.billing_views
            .values()
            .filter(|view| view.source_views.iter().any(|source| source == arn))
            .map(|view| view.arn.clone())
            .collect()
    }
```
The rule the crate states for exactly this kind of walk — services/service-com-amazonaws-billing-awsbilling/src/state.rs:1532-1542:
```
/// Whether `view` is a billing view of the caller's own account.
///
/// The account a view belongs to is the one its ARN names, decided by
/// [`is_caller_account_arn`] — the same decision every operation that identifies
/// a view by ARN makes. A read that ENUMERATES views instead of naming one
/// applies this to each candidate, so the views it reports are exactly the views
/// an ARN-addressed read of this service resolves, and a record of another
/// account is no more observable through a listing than through an ARN.
pub fn is_caller_account_view(view: &BillingView) -> bool {
    is_caller_account_arn(&view.arn)
}
```
The sibling enumerating read that DOES apply it — services/service-com-amazonaws-billing-awsbilling/src/ops/list_billing_views.rs:559-570:
```
        for view in state.billing_views.values() {
            // This read reports the caller's own billing views: the account
            // boundary is the same one every ARN-addressed read of a view
            // decides (`state::is_caller_account_view`), so a record the store
            // holds under an ARN of ANOTHER account is no part of the sequence
            // this walk is over — it is not reported, not counted towards a
            // page, and never a cut point.
            if !crate::state::is_caller_account_view(view) {
                continue;
            }
```
Call site 1, the reported count — services/service-com-amazonaws-billing-awsbilling/src/ops/get_billing_view.rs:215-216:
```
        let derived_view_count = caller_created
            .then(|| i32::try_from(state.derived_view_arns(&view.arn).len()).unwrap_or(i32::MAX));
```
Call site 2, the delete gate — services/service-com-amazonaws-billing-awsbilling/src/ops/delete_billing_view.rs:194-206:
```
        let derived = state.derived_view_arns(&input.arn);
        if !input.force && !derived.is_empty() {
            return Err(DeleteBillingViewErrorModeled::ConflictException(ConflictException {
                message: format!(
                    "Billing view {} is a source view of {} billing view(s); retry with force set to true",
```
and the cascade the forced delete then runs over every stored view, foreign ones included — services/service-com-amazonaws-billing-awsbilling/src/state.rs:1022-1029:
```
        for view in self.billing_views.values_mut() {
            if !view.source_views.iter().any(|source| source == arn) {
                continue;
            }
            view.source_views.retain(|source| source != arn);
            view.updated_at = Some(at);
            view.view_definition_last_updated_at = Some(at);
        }
```
The property the crate's own suite claims for the whole API — services/service-com-amazonaws-billing-awsbilling/tests/all/cross_account_existence_signal.rs:6-11:
```
//! One rule: an operation that identifies a resource of this service by ARN
//! decides the caller-account boundary BEFORE it consults the store, so a
//! well-formed ARN whose embedded account id is not the caller's is
//! `AccessDeniedException` (403) and the answer carries nothing a record stored
//! under that ARN would have contributed — the existence of a resource in another
//! account is not observable through this API.
```
and the harness that makes such a record (same file:61-83, `plant_record` over `billing_views.rs:177` `plant_view`): "The store is written to through the harness's planting helper because the API mints an ARN in the caller's own account only, so a record under a FOREIGN ARN … is not reachable through `CreateBillingView`."

Test coverage: every `derivedViewCount` assertion in the suite is over the caller's own views only — tests/all/billing_views.rs:505-514, tests/all/source_views_tags_and_policy.rs:64-73/219-222, tests/all/billing_view_delete_cascade.rs:244-247/334-337/384-387 — and tests/all/cross_account_existence_signal.rs plants its foreign records with a FOREIGN source ARN (same file:154-160), so no test exercises a foreign view that draws from the caller's view, and nothing pins or justifies counting it.

## Steps to Reproduce

1. Stand the emulator up with the harness in tests/all/billing_views.rs::emulator_with_engine() (caller = 000000000000, whose PRIMARY view is arn:aws:billing::000000000000:billingview/primary).
2. Create a custom view of the caller: CreateBillingView {"name":"own","sourceViews":[PRIMARY_ARN]} and note the ARN it mints, OWN_ARN.
3. Plant a view under an ARN of ANOTHER account that draws from OWN_ARN, the way tests/all/cross_account_existence_signal.rs plants its records: plant_view(&engine, "arn:aws:billing::111122223333:billingview/foreign", |view| { view.billing_view_type = CUSTOM; view.owner_account_id = "111122223333"; view.source_views = vec![OWN_ARN.clone()]; }).
4. Call GetBillingView {"arn": OWN_ARN}: derivedViewCount is 1, although ListBillingViews (with or without filters) reports no such view and GetBillingView on arn:aws:billing::111122223333:billingview/foreign answers 403 AccessDeniedException with nothing of the record in it (cross_account_existence_signal.rs:171-194).
5. Call DeleteBillingView {"arn": OWN_ARN, "force": false}: 409 ConflictException "is a source view of 1 billing view(s); retry with force set to true" — naming a resource the caller cannot see or address.
6. Call DeleteBillingView {"arn": OWN_ARN, "force": true} and re-read the store: the foreign account's record has had OWN_ARN stripped from its source_views and its updatedAt / viewDefinitionLastUpdatedAt moved (src/state.rs:1022-1029).
7. Compare with src/state.rs:1532-1542 and src/ops/list_billing_views.rs:559-570: the crate states that an enumerating read applies is_caller_account_view so a foreign record is not observable, and derived_view_arns is the one such read that does not.
