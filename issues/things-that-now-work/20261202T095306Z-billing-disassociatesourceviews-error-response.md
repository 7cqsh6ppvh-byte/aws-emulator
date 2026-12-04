Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 693da31bcb0c6e62200dc44cd1fc24f21628b846

# DisassociateSourceViews answers 404 "does not exist" for a BILLING_GROUP billing view the rest of the plane serves, where its own sibling answers the managed-view ValidationException

_Filed: 2026-12-02T09:53:06Z_
_Operation: DisassociateSourceViews | Class: error-response_

> _Note: this issue was identified against the code base at commit `693da31bcb0c6e62200dc44cd1fc24f21628b846`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The `BILLING_GROUP` billing views of an account are not stored in this service's `billing_views` map: they are projected on every request off Billing Conductor's billing groups (`crate::state::billing_group_views`). Every other operation of this plane that resolves a `BillingViewArn` therefore looks the ARN up in BOTH places — `GetBillingView`, `ListBillingViews`, `ListSourceViewsForBillingView`, `ListBillingViewSegments`, the three tagging operations and `AssociateSourceViews` all do — and refuses a projected view for the KIND of view it is, not as a resource that does not exist.

`DisassociateSourceViews` is the one ARN-addressed handler that never reads the projection. It resolves `arn` against `state.billing_views` alone, so for an own-account ARN naming a `BILLING_GROUP` view it takes the `not_found` branch and answers 404 `ResourceNotFoundException` — the refusal its own doc comment reserves for "an `arn` no billing view of this account is stored under" — instead of the 400 `ValidationException` ("Only custom billing views can have source views disassociated") that its module header promises for a managed view and that `AssociateSourceViews` answers for the very same ARN.

Two consequences a client can observe: (1) one ARN gets contradictory existence answers from one service — `GetBillingView` serves it 200 with `billingViewType: BILLING_GROUP` while `DisassociateSourceViews` reports it does not exist; (2) the two halves of the same source-view association disagree, so a caller that discovers the refusal shape from `AssociateSourceViews` (400, field `arn`) is handed a 404 by the mirror operation.

## Evidence

The crate's stated rule for a projected view, in the shared tagging decision — services/service-com-amazonaws-billing-awsbilling/src/state/tagging.rs:100-104:
```
    /// `billing_group_views` are the `BILLING_GROUP` views this account has,
    /// projected off Billing Conductor's store by the caller before this one was
    /// locked ([`super::billing_group_views`]): a view of that type is one of
    /// this account's views, so this plane refuses it as a MANAGED view rather
    /// than as a resource that does not exist.
```
and in the projection module itself — src/state/billing_group_views.rs:25-28:
```
//! What a read of this plane reports is therefore the stored views and these
//! derived ones together ([`visible_billing_views`]); a handler resolves them
//! BEFORE it locks this service's own store, so serving one request never holds
//! two services' stores at once.
```

The SIBLING writer of the same field does exactly that — src/ops/associate_source_views.rs:229-248:
```
        // The `BILLING_GROUP` views this account has are Billing Conductor's
        // billing groups seen from this plane, read off that service's store
        // before this one is locked: an ARN naming one resolves to the view
        // every read of this plane reports, and is then refused by the managed
        // gate below rather than as a view that does not exist.
        let billing_group_views = crate::state::billing_group_views(&*self.engine);
        ...
        let Some(target) = state
            .billing_views
            .get(&input.arn)
            .or_else(|| billing_group_views.get(&input.arn))
        else {
            return Err(not_found(&input.arn));
        };
```
...and refuses it 400 — associate_source_views.rs:284-291:
```
        // A managed view's definition — which views it aggregates — is the
        // service's to maintain, not the customer's: see `BillingView::is_managed`.
        if target_is_managed {
            return Err(invalid_field(
                "arn",
                "Managed billing views cannot be modified",
            ));
        }
```

The handler under review never reads the projection — src/ops/disassociate_source_views.rs:256-274 (no `billing_group_views` call anywhere in the file; `grep -n billing_group_views src/` lists associate_source_views.rs, get_billing_view.rs, tag_resource.rs, untag_resource.rs, list_tags_for_resource.rs, list_billing_views.rs, list_source_views_for_billing_view.rs, list_billing_view_segments.rs — not this one):
```
        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            DisassociateSourceViewsErrorModeled::InternalServerException(InternalServerException {
                message: "the billing view store is unavailable".to_string(),
            })
        })?;
        let mut state = state.lock();

        if !state.billing_views.contains_key(&input.arn) {
            return Err(not_found(&input.arn));
        }
```
where that branch is documented as the ARN-names-nothing refusal — disassociate_source_views.rs:141-149:
```
/// The modeled `ResourceNotFoundException` (HTTP 404) for an `arn` no billing
/// view of this account is stored under, in this service's one form for the view
/// a request identifies by `arn` (`state::unresolved_billing_view_arn`).
fn not_found(arn: &str) -> DisassociateSourceViewsError {
```
while the branch this input should reach is documented one page further down — disassociate_source_views.rs:151-153:
```
/// The modeled `ValidationException` (HTTP 400) for an `arn` that names a
/// billing view this account holds but which is not `CUSTOM`.
```
and the module header states the same promise — disassociate_source_views.rs:7-9:
```
//! billing view has a source-view association a caller owns; a managed view's
//! definition is the service's, so one is refused with a `ValidationException`.
```

The read that contradicts the 404 for the same ARN — src/ops/get_billing_view.rs:189 and 197-210:
```
        let billing_group_views = crate::state::billing_group_views(&*self.engine);
        ...
        let view = state
            .billing_views
            .get(&input.arn)
            .or_else(|| billing_group_views.get(&input.arn))
```

Test coverage: the non-custom refusal of this operation is exercised ONLY through a record stored in `billing_views` whose type was flipped in place — tests/all/refusal_message_text.rs:217-236 (`disassociating_from_a_non_custom_view_answers_its_own_sentence` … `set_view_type(&engine, &arn, view_type)`), so no row reaches a view that exists only as a projection. The projected view is set up in tests/all/billing_group_billing_views.rs:107-112 (`record_group` writing `state.billing_groups`) and asserted to read back through `GetBillingView` at tests/all/billing_group_billing_views.rs:294-326 — nothing there calls DisassociateSourceViews.

## Steps to Reproduce

1. Boot the emulator with Billing Conductor mounted (the harness in tests/all/billing_group_billing_views.rs::emulator_with_engine) and record one billing group for the caller account the way tests/all/billing_group_billing_views.rs:107-112 does.
2. Call GetBillingView(arn="arn:aws:billing::<account>:billingview/billing-group-<group id>") and observe HTTP 200 with billingViewType=BILLING_GROUP — the view exists on this plane (get_billing_view.rs:189, 197-210).
3. Call AssociateSourceViews(arn=<that same ARN>, sourceViews=["arn:aws:billing::<account>:billingview/primary"]) and observe 400 ValidationException "Managed billing views cannot be modified" (associate_source_views.rs:229-248, 284-291).
4. Call DisassociateSourceViews(arn=<that same ARN>, sourceViews=["arn:aws:billing::<account>:billingview/primary"]).
5. Observe 404 ResourceNotFoundException for an ARN this service answered 200 for in step 2, instead of the 400 ValidationException "Only custom billing views can have source views disassociated" that disassociate_source_views.rs:7-9 and :151-153 state for a view this account holds that is not CUSTOM.
