Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 6aa747a6324eaf01fc1d38d8379da81029c44300

# Compute "when the next delivery falls due" once instead of twice in state/delivery.rs

_Filed: 2026-12-01T13:06:58Z_
_Operation: PutReportDefinition | Class: maintainability_

> _Note: this issue was identified against the code base at commit `6aa747a6324eaf01fc1d38d8379da81029c44300`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The rule "the next delivery of a report falls due one DELIVERY_INTERVAL after a given instant, saturating if the monotonic clock cannot reach that far" is implemented TWICE in this crate's own `src/state/delivery.rs`, once for each of the two places the schedule is set:

* `delivery_falls_due`, which `PutReportDefinition` and `ModifyReportDefinition` call before locking the store to decide when the first/next delivery of the definition they accept falls due;
* `StoredReport::record_delivery`, which `materialise_due_deliveries` (reached from `DescribeReportDefinitions`) calls to schedule the delivery AFTER the one it just performed.

The constant's own documentation states that one rule governs both cases ("How long after the call that accepts a definition the next delivery of its report falls due, and how long after one delivery the next one does"), yet the arithmetic that applies it is written out separately in each place, so the two copies can drift: a change to how the next due instant is derived (a different cadence, a different saturation choice) applied to one copy would leave a report scheduled by an accepting call and a report scheduled by a performed delivery on different rules, with no compile error.

The defect is the duplication only. The fix is to state the derivation once — e.g. a single private `fn next_due_after(now: Instant) -> Instant` in `src/state/delivery.rs` that both `delivery_falls_due` and `record_delivery` call — which leaves every computed instant, every response and every existing test byte-identical.

## Evidence

Copy 1 — services/.../src/state/delivery.rs:87-90:
```rust
pub fn delivery_falls_due<Eng: Send + Sync + 'static>(engine: &Eng) -> Instant {
    let now = ::service_common::clock::now(engine);
    now.checked_add(DELIVERY_INTERVAL).unwrap_or(now)
}
```

Copy 2 — services/.../src/state/delivery.rs:117 (inside `StoredReport::record_delivery`):
```rust
        self.next_delivery_due = Some(now.checked_add(DELIVERY_INTERVAL).unwrap_or(now));
```

`grep "checked_add\(DELIVERY_INTERVAL\)"` over `src/` returns exactly these two lines (delivery.rs:89 and delivery.rs:117).

The single rule both copies apply is stated once, on the constant — services/.../src/state/delivery.rs:43-52:
```rust
/// How long after the call that accepts a definition the next delivery of its report falls
/// due, and how long after one delivery the next one does.
...
pub const DELIVERY_INTERVAL: Duration = Duration::from_secs(3);
```

Call sites of each copy, showing both are live: `src/ops/put_report_definition.rs:180` (`let delivery_due = crate::state::delivery_falls_due(&*self.engine);`), `src/ops/modify_report_definition.rs:178` (same call), and `src/state/delivery.rs:174` (`report.record_delivery(due_at, status, now);`) reached from `src/ops/describe_report_definitions.rs:174` (`crate::state::materialise_due_deliveries(&*self.engine);`).

Existing test coverage that must stay unchanged by the extraction: `tests/all/recorded_report_delivery.rs::a_report_states_no_delivery_until_its_first_one_falls_due` (the first due instant, i.e. copy 1), and `tests/all/recorded_report_delivery.rs::a_definition_pointed_at_a_bucket_nothing_holds_reports_the_missing_destination` and `::a_destination_whose_policy_stops_granting_the_delivery_reports_the_permission_failure`, which each cross the delivery span two and three times in a row and so depend on the reschedule performed by copy 2.

## Steps to Reproduce

1. Open `services/service-com-amazonaws-costandusagereportservice-awsorigamiservicegatewayservice/src/state/delivery.rs` and read line 89 (inside `delivery_falls_due`) and line 117 (inside `StoredReport::record_delivery`): both spell `now.checked_add(DELIVERY_INTERVAL).unwrap_or(now)`.
2. Run `grep -n 'checked_add(DELIVERY_INTERVAL)' src/state/delivery.rs` — two hits, one per scheduling path.
3. Change the derivation in only one of them (e.g. make copy 1 add two intervals) and run `cargo test -p service-com-amazonaws-costandusagereportservice-awsorigamiservicegatewayservice`: the two scheduling paths now disagree about when a delivery is due, which is the drift the duplication permits.
4. Extract one private `fn next_due_after(now: Instant) -> Instant` in `src/state/delivery.rs`, call it from both `delivery_falls_due` and `record_delivery`, and re-run the suite — `tests/all/recorded_report_delivery.rs` must pass unchanged.
