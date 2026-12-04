Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 46ee88ac9cc9dbe22dedcffe4d0bf51b41aef47f

# GetCreditAllocationHistory re-derives the UTC month-of-a-timestamp parse and the month index that state/billing_month.rs already owns

_Filed: 2026-11-29T02:21:44Z_
_Operation: GetCreditAllocationHistory | Class: maintainability_

> _Note: this issue was identified against the code base at commit `46ee88ac9cc9dbe22dedcffe4d0bf51b41aef47f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state`'s billing-month module states that the reading of a billing month — the parse, the clock's month and the month index two months are compared and subtracted on — lives in that module "rather than beside each handler", and it exports `month_index` and `billing_period` publicly (the crate's own tests import both). `GetCreditAllocationHistory` nevertheless carries its own private `billing_month_of`, which repeats BOTH computations beside the handler: it renders the instant with `Format::DateTime` and slices `0..4` / `5..7` exactly as `crate::state::billing_period` does, and it computes `year * 12 + month - 1` inline, which is exactly the body of `crate::state::month_index`. Two copies of the same month arithmetic in one crate can drift: a change to how the shared module places a month (its saturating index, or its parse) would silently leave this handler's copy behind, and this handler's index is what the operation's documented 24-billing-month range check is measured with. The fix is to move this one reading (DateTime -> (`YYYY-MM`, index), including the four-digit-year guard the handler needs) into `src/state/billing_month.rs` beside `parse_month`/`month_index`, have `billing_period` and this handler both read it from there, and leave every response and every existing test byte-identical.

## Evidence

The crate's stated rule — services/service-com-amazonaws-billing-awsbilling/src/state/billing_month.rs:5-14:
```
//! Every charge report of this service takes a modeled billing month
//! (`^\d{4}-(0[1-9]|1[0-2])$`), compares it with the month the clock is in and
//! reports the UTC period its charges accrued in, so that reading of a month —
//! the parse, the clock's month and the comparison of the two
//! ([`requested_month`]) ... — lives here
//! rather than beside each handler.
```
...and, for the parse itself, billing_month.rs:36-39: "Every reader of a month takes its parts from here, so no value a caller can state reaches the arithmetic below outside the range the model admits."

Copy 1, the shared month index — src/state/billing_month.rs:66-69:
```
pub fn month_index((year, month): (i32, i32)) -> i32 {
    year.saturating_mul(MONTHS_PER_YEAR)
        .saturating_add(month - 1)
}
```
Copy 1b, the shared timestamp->month parse — src/state.rs:1498-1508:
```
pub fn billing_period(at: SystemTime) -> Option<(i32, i32)> {
    // `Format::DateTime` renders RFC 3339 in UTC, `YYYY-MM-DDThh:mm:ss[.fff]Z`,
    // so the year is the first four characters and the month the sixth and
    // seventh.
    let rendered = ::aws_smithy_types::DateTime::from(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .ok()?;
    let year = rendered.get(0..4)?.parse().ok()?;
    let month = rendered.get(5..7)?.parse().ok()?;
    Some((year, month))
}
```
Copy 2, the same two computations written again beside the handler — src/ops/get_credit_allocation_history.rs:290-302:
```
fn billing_month_of(at: &::aws_smithy_types::DateTime) -> Option<(String, i32)> {
    let rendered = at
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .ok()?;
    ...
    let year: i32 = rendered.get(0..4)?.parse().ok()?;
    let month: i32 = rendered.get(5..7)?.parse().ok()?;
    Some((rendered.get(0..7)?.to_string(), year * 12 + month - 1))
}
```
its own doc even names the function it duplicates — get_credit_allocation_history.rs:279-283: "`Format::DateTime` renders RFC 3339 in UTC, `YYYY-MM-DDThh:mm:ss[.fff]Z`, the same rendering [`crate::state::billing_period`] reads a billing period from".

That the shared pair is reachable from outside `state` is shown by the crate's own test — tests/all/refusal_message_text.rs:52:
```
use service_com_amazonaws_billing_awsbilling::state::{billing_period, month_index};
```

Test coverage that pins the behaviour the refactor must not change: tests/all/credit_allocation_history.rs (the month window, the 24-month range refusal at lines 498-581 and the descending-month walk), tests/all/credit_allocation_history_token_scope.rs (the month-range token scope, which is built from the resolved months this function returns), tests/all/credit_allocation_family.rs, and tests/all/refusal_and_projection_fidelity.rs:12 (the half-open startDate/endDate rule).

## Steps to Reproduce

1. Read services/service-com-amazonaws-billing-awsbilling/src/state/billing_month.rs:5-14 and :36-39: the crate states that the reading of a billing month lives in that module rather than beside each handler, and that every reader takes a month's parts from there.
2. Read src/state/billing_month.rs:66-69 (`month_index`: `year * 12 + month - 1`, saturating) and src/state.rs:1498-1508 (`billing_period`: render with `Format::DateTime`, then slice `0..4` and `5..7`).
3. Read src/ops/get_credit_allocation_history.rs:290-302: `billing_month_of` renders with `Format::DateTime`, slices `0..4` and `5..7`, and computes `year * 12 + month - 1` — both computations again, in the handler.
4. Observe that both shared functions are public and already imported from outside the module by tests/all/refusal_message_text.rs:52, so the handler has no access reason to re-derive them: the two copies can drift with no test failing.
