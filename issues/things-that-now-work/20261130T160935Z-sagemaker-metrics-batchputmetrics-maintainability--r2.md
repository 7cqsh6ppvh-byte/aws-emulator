Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: b43b9a139ec5959f0a2c02ce4f25f2e6420d9e04

# The put handler's doc still promises every modelled instant is "stored at the instant it names", which the millisecond quantisation 120 lines below it breaks

_Filed: 2026-11-30T16:09:35Z_
_Operation: BatchPutMetrics | Class: maintainability_

> _Note: this issue was identified against the code base at commit `b43b9a139ec5959f0a2c02ce4f25f2e6420d9e04`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The surviving `VALIDATION_ERROR` paragraph of the `BatchPutMetrics` handler doc states one rule the code under it breaks. After the fixed issue 20261122T000917Z collapsed the duplicated copies of that paragraph and corrected its `MetricName` claims, the paragraph's last clause still asserts that "every instant the modelled `Timestamp` can hold is stored at the instant it names". The handler does NOT store the instant the request names: `instant()`, in the same file, quantises the nanosecond remainder DOWN to the millisecond, so a point whose `Timestamp` carries sub-millisecond precision (the model binds no `@timestampFormat`, so the codec reads a JSON number such as `1700000000.0001` into a `DateTime` with nanoseconds) is stored at a DIFFERENT instant, and a sibling point that differs from a stored point only below the millisecond collides on the stored coordinate and is reported `CONFLICT_ERROR` instead of being stored.

Which side is stale is settled inside the crate: `crate::state` declares the millisecond resolution deliberate, states why (an epoch-millisecond count would overflow `i64` at the extremes; integers keep the `BatchGetMetrics` period bucketing exact) and spells out the consequence this handler's prose denies — "Two points of one series that differ only BELOW the millisecond therefore share a coordinate, so the second is a re-write of the first (identical value) or a conflict (different value)". `instant()`'s own doc says the same. So the defect is the handler-level sentence, which is the one place a reader meets this operation's storage rules first: taken at face value it makes the `/ 1_000_000` in `instant()` and the `CONFLICT_ERROR` arm look like bugs to "correct", which would change the stored coordinate of every point and the wire of the conflict path.

The fix is prose-only — state in the handler's paragraph the resolution the store actually keeps (the instant quantised DOWN to the millisecond, so two points of one series differing only below it share a coordinate), leaving every status, every per-index code, every response body and every existing test exactly as they are.

## Evidence

The claim — `services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/ops/batch_put_metrics.rs:43-51`:
```
//! `VALIDATION_ERROR`, the fourth modelled code, is reported for no point: this service
//! judges nothing about a point it can store. An INFINITE `Value` is a number and is
//! stored as one; a `MetricName` is otherwise an opaque series key, so a point whose name
//! states a value within that byte cap is stored under the name as sent — at whatever
//! length, in whatever characters, surrounding blanks kept — and read back under that same
//! name; a `Step` is stored as sent; and every instant the modelled `Timestamp` can hold is
//! stored at the instant it names.
```

The code in the same file that breaks it — `src/ops/batch_put_metrics.rs:167-176`:
```
/// The instant `timestamp` names, as the epoch second it falls in and the millisecond
/// within that second.
///
/// `aws_smithy_types::DateTime` owns both parts (`secs`, `subsec_nanos`), so every instant
/// it can hold is storable ... The
/// nanosecond remainder is quantised DOWN to the millisecond, which is the resolution this
/// store keeps ([`crate::state::MetricDatum`]).
fn instant(timestamp: &::aws_smithy_types::DateTime) -> (i64, u32) {
    (timestamp.secs(), timestamp.subsec_nanos() / 1_000_000)
}
```
used at `src/ops/batch_put_metrics.rs:241-248` to build the datum whose coordinate decides storage.

The crate's own statement of the rule the prose denies — `src/state.rs:67-74`:
```
/// The instant is kept as the epoch SECOND plus the millisecond within it, which is the
/// `aws_smithy_types::DateTime` the request carried, quantised to the millisecond: every
/// instant that type can hold is storable (an epoch-millisecond count would overflow `i64`
/// for the extremes of it), ... Two points of one
/// series that differ only BELOW the millisecond therefore share a coordinate, so the
/// second is a re-write of the first (identical value) or a conflict (different value).
```
and the coordinate/conflict code it refers to — `src/state.rs:104-106` and `src/state.rs:195-198`:
```
    fn coordinate(&self) -> (i64, u32, Option<i32>) {
        (self.epoch_second, self.subsec_millis, self.step)
    }
...
        match series.binary_search_by_key(&datum.coordinate(), MetricDatum::coordinate) {
            // Same coordinate: identical value is a no-op, a different value conflicts.
            Ok(at) if series[at].value == datum.value => Ok(()),
            Ok(_) => Err(RecordRejection::Conflict),
```
which `src/ops/batch_put_metrics.rs:259-261` maps to `CODE_CONFLICT_ERROR`.

Test coverage leaves the sub-millisecond case unpinned, so a prose fix changes no assertion: the instant table's only fractional row is a HALF second, which survives millisecond quantisation — `tests/all/envelope_and_per_item_reporting.rs:973-977`:
```
        (
            "a fraction of a second past an epoch second",
            "1700000000.5",
            Some(1_700_000_000),
        ),
```
and no test anywhere sends two points differing below the millisecond (`grep -n 'subsec|millis' services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice` matches only `src/state.rs` and `src/ops/batch_put_metrics.rs`). The conflict path itself is pinned only at whole-second coordinates (`tests/all/metrics_roundtrip.rs:1322` `every_write_order_reads_back_ascending_and_is_idempotent`).

Distinct from the already-fixed `20261122T000917Z-sagemaker-metrics-batchputmetrics-maintainability`: that issue was about the DUPLICATED copies of this paragraph and their `MetricName` claims (blank / over-long names), both of which the surviving copy now states correctly; the `Timestamp` clause quoted above was never addressed.

## Steps to Reproduce

1. Read src/ops/batch_put_metrics.rs:48-49: "every instant the modelled `Timestamp` can hold is stored at the instant it names".
2. Read src/ops/batch_put_metrics.rs:167-176 directly below it: `instant()` returns `(timestamp.secs(), timestamp.subsec_nanos() / 1_000_000)`, i.e. the instant truncated to the millisecond, and says so in its own doc.
3. Read src/state.rs:67-74 with src/state.rs:104-106 and :195-198: the millisecond resolution is deliberate and two points of one series differing only below the millisecond share a coordinate, so the second is a conflict — the opposite of the handler's sentence.
4. Observe the consequence on the wire: PUT /BatchPutMetrics with {"TrialComponentName":"tc-ms","MetricData":[{"MetricName":"loss","Timestamp":1700000000.0001,"Step":0,"Value":1.0},{"MetricName":"loss","Timestamp":1700000000.0002,"Step":0,"Value":2.0}]} — both instants quantise to subsec_millis 0, so the second point is answered CONFLICT_ERROR at MetricIndex 1 and is not stored, although the request named two distinct instants the modelled Timestamp can hold.
5. Confirm the behaviour is the justified side and the prose the stale one: src/state.rs:68-72 gives the reason for the millisecond resolution, and no test exercises a sub-millisecond instant (tests/all/envelope_and_per_item_reporting.rs:973-977 uses only "1700000000.5").
6. Reword the handler paragraph to state the millisecond resolution and its coordinate consequence; every response, per-index code and existing test stays unchanged.
