Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: d334ee7f87a67dcc68dd564ec03449f2d4cee753

# The MAX_BILLING_PERIOD_SPANS bound on a resource association is implemented three times — once by the shared adder, twice hand-rolled at the two sites that MINT a record

_Filed: 2026-12-04T03:37:44Z_
_Operation: BatchAssociateResourcesToCustomLineItem | Class: maintainability_

> _Note: this issue was identified against the code base at commit `d334ee7f87a67dcc68dd564ec03449f2d4cee753`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states that the span bound on a resource association is enforced in one place: `add_billing_period_spans` in `state/association_periods.rs` is documented as the addition "every store here shares" and as the place the whole addition "is REFUSED at the [`MAX_BILLING_PERIOD_SPANS`] bound". `BatchAssociateResourcesToCustomLineItem` uses it for the path that WIDENS an association the item already holds, and maps `PeriodsAddition::AtSpanLimit` to a per-element `SERVICE_LIMIT_EXCEEDED` failure.

But the two paths that MINT a brand-new association record do not go through it. `ResourceAssociationRecord::over(arn, spans)` — the constructor both minting sites use — stores the stretches verbatim and applies no bound at all (`state.rs:1992-1994`), so each caller re-states the same rule by hand against the length of the stretch list it is about to store:

* `BatchAssociateResourcesToCustomLineItem` hand-checks `added.len() > MAX_BILLING_PERIOD_SPANS` immediately before `ResourceAssociationRecord::over(...)`;
* `CreateCustomLineItem` hand-checks `in_effect.len() > MAX_BILLING_PERIOD_SPANS` immediately before its own `ResourceAssociationRecord::over(...)`.

So one rule has three implementations and two of them are written against a different quantity than the shared adder uses: the shared adder bounds the list AFTER `joined_billing_periods` has merged contiguous stretches, while the two hand-rolled copies bound the REQUESTED stretch count before any joining. The copies agree today only because `associable_billing_periods` happens to hand back non-contiguous pieces; any change to how a bounded range is carved, or to the bound itself, has to be made in three places or the mint path and the widen path start disagreeing about the same association.

The fix is to give the shared constructor the bound the shared adder already owns (e.g. a bounded `ResourceAssociationRecord::over` that reports the same `AtSpanLimit` outcome) and to let both minting sites raise their own modelled refusal from that one answer. Every response and every existing test stays exactly as it is: the refusals, their reasons and their messages are unchanged, only the place the bound is decided moves.

## Evidence

The crate's single-place rule, `services/service-com-amazonaws-billingconductor-awsbillingconductor/src/state/association_periods.rs:12-18`:

```
/// Each stretch goes in through the addition every store here shares
/// ([`add_billing_periods`]), so the spans stay disjoint and ascending and a stretch
/// every period of which is already in effect writes nothing. The whole addition is
/// REFUSED at the [`MAX_BILLING_PERIOD_SPANS`] bound, and nothing of it is written until
/// every stretch is through
```

Copy 1 — the WIDEN path, which does ask the shared adder, `src/ops/batch_associate_resources_to_custom_line_item.rs:440-464`:

```
            if let Some(outcome) = target
                .association_mut(&resource_arn)
                .map(|association| association.add_period_spans(&added))
            {
                match outcome {
                    ...
                    crate::state::PeriodsAddition::AtSpanLimit => {
                        failures.push(failed(
                            requested,
                            "SERVICE_LIMIT_EXCEEDED",
                            format!(
                                "the association of {resource_arn} is in effect over at most {} \
                                 separate ranges of billing periods",
                                crate::state::MAX_BILLING_PERIOD_SPANS
                            ),
                        ));
```

Copy 2 — the MINT path of the same handler, hand-rolled, `src/ops/batch_associate_resources_to_custom_line_item.rs:491-510`:

```
            // One stretch of billing periods more than a stored association may be in
            // effect over is the same bound for a record this call MINTS as for one it
            // widens, and nothing of the element is written past it.
            if added.len() > crate::state::MAX_BILLING_PERIOD_SPANS {
                failures.push(failed(
                    requested,
                    "SERVICE_LIMIT_EXCEEDED",
                    format!(
                        "the association of {resource_arn} is in effect over at most {} \
                         separate ranges of billing periods",
                        crate::state::MAX_BILLING_PERIOD_SPANS
                    ),
                ));
                continue;
            }
            target
                .associated_resources
                .push(crate::state::ResourceAssociationRecord::over(
                    resource_arn, added,
                ));
```

Copy 3 — the other MINT path, `src/ops/create_custom_line_item.rs:386-412`:

```
            // A stored association is in effect over at most
            // [`crate::state::MAX_BILLING_PERIOD_SPANS`] separate stretches of billing
            // periods, whichever call wrote it, so a resource whose own periods would
            // carve this one into more is refused at that bound rather than stored past
            // it — the refusal the batch association answers the same bound with.
            ...
            if in_effect.len() > crate::state::MAX_BILLING_PERIOD_SPANS {
                return Err(CreateCustomLineItemErrorModeled::ServiceLimitExceededException(
```

The shared constructor both minting sites use applies no bound, `src/state.rs:1992-1994`:

```
    pub fn over(arn: String, spans: Vec<BillingPeriodSpan>) -> Self {
        Self { arn, spans }
    }
```

and the shared adder bounds the JOINED list rather than the requested one, `src/state.rs:646-654`:

```
    let left = joined_billing_periods(spans, added);
    if left == *spans {
        return PeriodsAddition::Unchanged;
    }
    if left.len() > MAX_BILLING_PERIOD_SPANS {
        return PeriodsAddition::AtSpanLimit;
    }
```

Test coverage that pins the behaviour a collapse must leave unchanged: `tests/all/percentage_custom_line_item_resource_associations.rs`, `tests/all/create_custom_line_item_association_periods.rs`, `tests/all/custom_line_item_associations_accumulate.rs`, `tests/all/resource_association_billing_periods.rs`, `tests/all/association_size_is_billing_period_scoped.rs`, `tests/all/resource_re_association_restores_billing_periods.rs`.

## Steps to Reproduce

1. Open services/service-com-amazonaws-billingconductor-awsbillingconductor/src/state/association_periods.rs and read the header of `add_billing_period_spans` (lines 12-18): it states that the whole addition is refused at the MAX_BILLING_PERIOD_SPANS bound and that every store adds stretches through it.
2. Open src/state.rs:1992 and confirm `ResourceAssociationRecord::over` stores the stretch list verbatim with no bound check.
3. Open src/ops/batch_associate_resources_to_custom_line_item.rs: the widen path (lines 440-464) gets the bound from `add_period_spans`/`PeriodsAddition::AtSpanLimit`, while the mint path (lines 494-510) re-states it by hand as `added.len() > crate::state::MAX_BILLING_PERIOD_SPANS` with a byte-identical reason and message.
4. Open src/ops/create_custom_line_item.rs:394 and find the third copy, `in_effect.len() > crate::state::MAX_BILLING_PERIOD_SPANS`, immediately before its own `ResourceAssociationRecord::over(...)`.
5. Note that the shared adder compares the length of the JOINED list (src/state.rs:646-652) while both hand-rolled copies compare the length of the REQUESTED list, so the three copies encode the bound against two different quantities and can drift.
6. Collapse the rule into the shared constructor (a bounded `ResourceAssociationRecord::over`) and re-run the named tests: responses, reasons and messages must be identical.
