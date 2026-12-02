Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 438ffdaab231d46c23985f6c98275e29abbf0ac4

# The reported window admits one interval more than the window the handler's own refusal and docs state (91 daily points, 4 monthly points)

_Filed: 2026-12-02T22:03:25Z_
_Operation: ListEfficiencyMetrics | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `438ffdaab231d46c23985f6c98275e29abbf0ac4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListEfficiencyMetrics` bounds how far back a `timePeriod` may reach with `Window::earliest`, computed as `present - max_intervals` (90 days back for `Daily`, 3 months back for `Monthly`), and accepts any period whose inclusive start is at or after that day. Because the start is INCLUSIVE and the window's other edge (`latest_end`) is the interval AFTER the present one, a period from `earliest` to `latest_end` is served and carries `max_intervals + 1` data points: 91 daily points (`today-90 .. today`) or 4 monthly points (`M-3 .. M`).

That contradicts the window this same handler states everywhere else it mentions one: `MAX_DAILY_DAYS`/`MAX_MONTHLY_MONTHS` are documented as "a daily series covers up to ninety days of history and a monthly one up to three months", and the refusal of a period one interval further back advertises "Daily granularity supports up to 90 days." / "Monthly granularity supports up to 3 months." with the field clause "a daily series reaches back at most 90 days". So the service refuses a 92-day period while telling the caller the maximum is 90 days, and then serves a 91-day one. The crate's own test helper encodes the same invariant it breaks: `reported_window()` is documented as "How many data points one series carries over the periods above" and the served-period assertion is `points > 0 && points <= reported_window(granularity)` — an in-window period at the far edge (start = `earliest`, end = `latest_end`) produces 91 / 4 points and would break that assertion, which only passes today because every served case in the table stops one interval short of the edge.

The defect is the off-by-one in `Window::earliest`: for a window of `max_intervals` intervals ending at the present one, the earliest nameable start is `present - (max_intervals - 1)` (and, for `Monthly`, `previous_month` applied `max_intervals - 1` times), not `present - max_intervals`. Nothing else in the window is affected: `present` and `latest_end` already describe the near edge correctly, and every period the existing tests serve (89 days back, 2 months back) stays served.

## Evidence

The window the handler states, src/ops/list_efficiency_metrics.rs:417-427:
```
/// How far back a series reaches, one per granularity: a daily series covers up
/// to ninety days of history and a monthly one up to three months, which is the
/// same stretch of the calendar read at each granularity's unit.
...
const MAX_DAILY_DAYS: usize = 90;
const MAX_MONTHLY_MONTHS: usize = 3;
```
and src/ops/list_efficiency_metrics.rs:600-608: "The most intervals one series at this granularity reaches BACK over, which is how far back either bound of a period may reach".

The window the handler ENFORCES, src/ops/list_efficiency_metrics.rs:626-644:
```
    fn reported_window(self) -> Option<Window> {
        let present = self.present_bound()?;
        let intervals = i64::try_from(self.max_intervals()).ok()?;
        let earliest = match self {
            Self::Daily => present.checked_sub(intervals)?,
            Self::Monthly => {
                let mut month = present;
                for _ in 0..intervals {
                    month = previous_month(month)?;
                }
                month
            }
        };
        Some(Window {
            earliest,
            present,
            latest_end: self.next_bound(present)?,
        })
    }
```
with src/ops/list_efficiency_metrics.rs:655-658 ("The earliest interval either bound may name: the present one less the most intervals a series reaches back over") and the only check against it, src/ops/list_efficiency_metrics.rs:806-808:
```
    if start < window.earliest {
        return Err(period_too_long(granularity));
    }
```
So `start = present - 90` (daily) and `start = M-3` (monthly) are accepted, and with the exclusive end at `latest_end` the series spans 91 days / 4 months.

The sentence the service advertises for the refused neighbour, src/ops/list_efficiency_metrics.rs:1156-1170:
```
fn period_too_long(granularity: Granularity) -> ListEfficiencyMetricsError {
    let intervals = granularity.max_intervals();
    let name = granularity.intervals_name();
    stated_refusal(
        format!(
            "Invalid {TIME_PERIOD} specified. {} granularity supports up to {intervals} {name}.",
            granularity.as_str()
        ),
        START,
        format!(
            "a {} series reaches back at most {intervals} {name}",
            granularity.aggregation()
        ),
    )
}
```

The crate's tests pin the refused neighbour and the invariant the accepted edge breaks — tests/all/efficiency_metrics_period_refusal.rs:327-339 refuses `day_text(today() - 91)` as "one day before the window" (so `today() - 90` is accepted), and tests/all/efficiency_metrics_period_refusal.rs:424-440:
```
        assert!(
            points > 0 && points <= reported_window(granularity),
            "case {case:?}: expected between 1 and {} points, got {points}",
            reported_window(granularity)
        );
...
/// How many data points one series carries over the periods above, which is the
/// window stated in that granularity's own intervals
fn reported_window(granularity: &str) -> usize {
```
Every served case in that table deliberately stops one interval inside the edge (`daily_period(89, 89)`, `monthly_period(2, 2)`, and tests/all/efficiency_metrics_period_refusal.rs:547-552 `start: now - 88`), so the 91st/4th point is never exercised.

## Steps to Reproduce

1. Boot the emulator and opt the caller's account into AWS Compute Optimizer (the precondition at src/ops/list_efficiency_metrics.rs:306-314), then enroll it in Cost Optimization Hub so the catalog is readable.
2. POST / with X-Amz-Target: CostOptimizationHubService.ListEfficiencyMetrics and body {"granularity":"Monthly","timePeriod":{"start":"<the month 3 months before the present one>","end":"<the month after the present one>"}}.
3. Observe HTTP 200 whose single group's `metricsByTime` carries FOUR data points (M-3, M-2, M-1, M), although the same request with start one month earlier is refused with "Invalid TimePeriod specified. Monthly granularity supports up to 3 months."
4. Repeat with {"granularity":"Daily","timePeriod":{"start":"<today minus 90 days>","end":"<tomorrow>"}}: HTTP 200 with 91 daily data points, while start = today minus 91 days is refused with "Daily granularity supports up to 90 days."
5. Compare with tests/all/efficiency_metrics_period_refusal.rs:424-428, whose invariant for an in-window period is `points <= reported_window(granularity)` (90 / 3).
