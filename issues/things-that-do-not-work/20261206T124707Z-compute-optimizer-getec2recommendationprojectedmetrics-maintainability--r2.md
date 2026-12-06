Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 352040c154661a6cf5de7694a264fedf58d8388b

# The projected-metrics window rule (positive period, forward window, data-point ceiling) is written out verbatim in all three projected-metrics handlers

_Filed: 2026-12-06T12:47:06Z_
_Operation: GetEC2RecommendationProjectedMetrics | Class: maintainability_

> _Note: this issue was identified against the code base at commit `352040c154661a6cf5de7694a264fedf58d8388b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All three projected-metrics operations of this service share one rule for turning `period`/`startTime`/`endTime` into a series: the period must be positive, the window must run forwards, and the window must not cover more than `crate::state::MAX_PROJECTED_METRIC_DATA_POINTS` points. The crate's own style elsewhere is to state such a rule once (e.g. `crate::state::export::create_export_job` — "Admitting the request and recording the job is the rule EVERY `Export*Recommendations` operation of this service applies, so it lives once in [...]"; `crate::state::page_size` — "The rule every one of them follows, stated once").

Here it is written out three times, character-for-character, including the three refusal messages, in `get_ec2_recommendation_projected_metrics.rs`, `get_ecs_service_recommendation_projected_metrics.rs` and `get_rds_database_recommendation_projected_metrics.rs`. Worse, two of the three conditions are ALSO re-stated a fourth time inside the shared helper the three copies call: `crate::state::projected_metric_timestamps` itself returns `None` for `period <= 0.0` and for `end <= start`, so the handler-side copies exist only to attach a message — and three copies of two conditions can drift from the helper's own reading of the same two conditions (e.g. the handlers compare the i32 `input.period` while the helper compares the f64 it was widened to, and only the helper checks `is_finite`).

The fix is a single shared entry point in `crate::state` that answers either the timestamps or the reason the window is not a series, returning exactly the three messages the handlers produce today — so every response byte and every existing assertion stays identical.

## Evidence

Copy 1 — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_ec2_recommendation_projected_metrics.rs:246-281:
```
        // `period` is "The granularity, in seconds, of the projected metrics data points", so
        // it is a span of time: the member's modelled default `0` — which a request omitting
        // it carries — divides the window into no data points at all.
        if input.period <= 0 {
            return Err(invalid_parameter(format!(
                "The value supplied for parameter period is not valid: the granularity of the \
                 projected metrics data points must be a positive number of seconds, not {}.",
                input.period
            )));
        }
        // `startTime` is "the first projected metrics data point to return" and `endTime`
        // "the last", so the window runs forwards and holds at least one data point.
        let start = input.start_time.as_secs_f64();
        let end = input.end_time.as_secs_f64();
        if end <= start {
            return Err(invalid_parameter(
                "The value supplied for parameter startTime is not valid: it must be earlier \
                 than endTime."
                    .to_string(),
            ));
        }
        // The data points of the window, at the requested granularity. Capped at
        // `MAX_PROJECTED_METRIC_DATA_POINTS`, so no number a request carries can size the
        // response or the allocation that builds it.
        let Some(timestamps) =
            crate::state::projected_metric_timestamps(start, end, f64::from(input.period))
        else {
            return Err(invalid_parameter(format!(
                "The value supplied for parameter period is not valid: a window of {} seconds \
                 at a granularity of {} seconds covers more than {} projected metrics data \
                 points; ask for a coarser period or a shorter window.",
                end - start,
                input.period,
                crate::state::MAX_PROJECTED_METRIC_DATA_POINTS
            )));
        };
```

Copy 2 — src/ops/get_ecs_service_recommendation_projected_metrics.rs:258-293 (identical text, same three messages):
```
        if input.period <= 0 {
            return Err(invalid_parameter(format!(
                "The value supplied for parameter period is not valid: the granularity of the \
                 projected metrics data points must be a positive number of seconds, not {}.",
                input.period
            )));
        }
```

Copy 3 — src/ops/get_rds_database_recommendation_projected_metrics.rs:244-279 (identical text, same three messages):
```
        if input.period <= 0 {
            return Err(invalid_parameter(format!(
                "The value supplied for parameter period is not valid: the granularity of the \
                 projected metrics data points must be a positive number of seconds, not {}.",
                input.period
            )));
        }
```

The fourth statement of two of the same conditions, inside the helper all three call — src/state.rs:3430-3436:
```
pub fn projected_metric_timestamps(start: f64, end: f64, period: f64) -> Option<Vec<DateTime>> {
    if !period.is_finite() || period <= 0.0 || !start.is_finite() || !end.is_finite() {
        return None;
    }
    if end <= start {
        return None;
    }
```

The crate's own contrasting rule, stated once — src/ops/export_ec2_instance_recommendations.rs:197-200:
```
        // Admitting the request and recording the job is the rule EVERY
        // `Export*Recommendations` operation of this service applies, so it lives once in
        // [`crate::state::export::create_export_job`] and this operation supplies only what
        // its own surface settles.
```

Test coverage that pins all three copies' behaviour (status + modelled error for a zero period, a negative period, a window that ends where it starts, a backwards window and one data point past the ceiling): tests/all/ecs_service_recommendation_projected_metrics.rs:464-500, and the matching tables in tests/all/ec2_recommendation_projected_metrics.rs and tests/all/rds_database_recommendation_projected_metrics.rs (both also pin the data-point series shape at :332-347 and :345-359 respectively).

## Steps to Reproduce

1. Open src/ops/get_ec2_recommendation_projected_metrics.rs:246-281, src/ops/get_ecs_service_recommendation_projected_metrics.rs:258-293 and src/ops/get_rds_database_recommendation_projected_metrics.rs:244-279 side by side: the three blocks are identical, including the three refusal message literals.
2. Open src/state.rs:3430-3436 and see that `projected_metric_timestamps` re-checks `period <= 0.0` and `end <= start` itself, so those two conditions exist in four places.
3. Confirm the responses are pinned: run the refusal tables in tests/all/ec2_recommendation_projected_metrics.rs, tests/all/ecs_service_recommendation_projected_metrics.rs:464-500 and tests/all/rds_database_recommendation_projected_metrics.rs — all three assert 400 InvalidParameterValueException for the same five window/granularity cases.
4. Collapse the three copies into one `crate::state` entry point returning either the timestamps or the reason, producing the same three messages, and re-run the suites above: every assertion must still pass unchanged.
