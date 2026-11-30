Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.metrics-math-and-emf-period-buckets-anchor-at-minute-rounded-start-time cloudwatch.period-rollup-query-alignment
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.metrics-math-and-emf-period-buckets-anchor-at-minute-rounded-start-time|run#9|AssertionError|assert got == want, (
Issue-Key: cloudwatch.period-rollup-query-alignment|run#30|AssertionError|assert shifted[0]["SampleCount"] == 5.0, (
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# cloudwatch: StartTime is not rounded down to the whole minute before bucketing, so GetMetricData/GetMetricStatistics drop the datapoints between the rounded boundary and a sub-minute StartTime

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricStatistics

## Description
Cause 1 of 1: GetMetricData and GetMetricStatistics select the datapoints of a period bucket using the raw StartTime from the request instead of the rounded StartTime, so every datum whose timestamp falls between the rounded bucket boundary and the un-rounded StartTime is silently excluded from that bucket's statistics. Failing checks: cloudwatch.metrics-math-and-emf-period-buckets-anchor-at-minute-rounded-start-time, cloudwatch.period-rollup-query-alignment.

AWS: the Smithy model states the rule for both operations. Smithy: GetMetricStatisticsInput.StartTime and GetMetricDataInput.StartTime — "The value specified is inclusive; results include data points with the specified time stamp" and "CloudWatch rounds the specified time stamp as follows: Start time less than 15 days ago - Round down to the nearest whole minute. For example, 12:32:34 is rounded down to 12:32:00" (then nearest 5-minute clock interval for 15-63 days, nearest 1-hour interval beyond 63 days; and for Period 5/10/20/30 the start time is rounded down to the matching even second division of the minute). The rounding applies to the WINDOW the request selects, not only to the stamp that labels the returned bucket: after rounding, a bucket that begins at the rounded start includes every datum at or after that rounded instant, so a StartTime part-way inside a bucket returns that bucket whole.

Emulator: the returned bucket is labelled at the correctly rounded boundary, but its aggregate is computed only over the datapoints at or after the UN-rounded StartTime. Both replays show the label right and the contents short by exactly the datapoints lying in the discarded head of the bucket:
  - GetMetricData, Period=300, StartTime = base+2m30s over a 1-per-minute series of values 1..10 stamped at base+0m..base+9m: the emulator returned buckets [(base+2m, 22.0), (base+7m, 27.0)]; AWS returns [(base+2m, 25.0), (base+7m, 27.0)]. 25 is the sum of the minutes 2..6 (3+4+5+6+7) that the rounded start base+2m admits; 22 is that sum with the base+2m datum (3.0) dropped because its timestamp precedes the raw StartTime, even though the bucket is still stamped base+2m.
  - GetMetricStatistics, Period=300, StartTime = base+30s over five 1-minute points at base+0m..base+4m: the emulator returned one bucket stamped base (correct) with SampleCount 4.0; AWS returns SampleCount 5.0, Sum 15, Minimum 1, Maximum 5. The datum at exactly `base` is dropped because it precedes the raw StartTime.
No status code or error code diverges here — both calls succeed; only the aggregated values are wrong. The whole-minute StartTime variants of the same queries agree with AWS, which isolates the defect to the sub-minute remainder.

Why: a client that asks for a window with any sub-minute (or, for older data, sub-5-minute / sub-hour) StartTime gets an under-counted leading bucket with no indication of it — Sum, SampleCount, Minimum, Maximum and Average of that bucket are all wrong. Dashboards, alarm back-testing and any metric-math expression whose StartTime comes from a wall-clock "now - N" (which is almost never on a minute boundary) silently read a partial first bucket, and the same bucket read twice with StartTimes differing only in seconds returns different values. Because the bucket is still stamped at the rounded boundary, the client cannot even detect that the window it got is narrower than the one the stamp claims.

Fix: the shared period-bucketing/datapoint-selection path behind the GetMetricData and GetMetricStatistics handlers in the cloudwatch service. StartTime must be rounded down (whole minute under 15 days; 5-minute clock interval for 15-63 days; 1-hour clock interval beyond 63 days; even 5/10/20/30-second division of the minute when Period is 5/10/20/30) ONCE, and that rounded instant must be used both to label the first bucket and as the inclusive lower bound for datapoint membership — not the raw request value for membership and the rounded value for the label.

Traces: cloudwatch.metrics-math-and-emf-period-buckets-anchor-at-minute-rounded-start-time (GetMetricData Period=300 from B+2m30s: got bucket sum 22.0, expected 25.0; the Period=300-from-B+2m and Period=60 arms of the same check pass) and cloudwatch.period-rollup-query-alignment (GetMetricStatistics Period=300 from base+30s: got SampleCount 4.0, expected 5.0; the un-shifted Period=300 and Period=60 arms pass).

## Evidence
Check cloudwatch.metrics-math-and-emf-period-buckets-anchor-at-minute-rounded-start-time [mismatch]:
  AssertionError: GetMetricData Period=300 from B+2m30s: buckets [('2026-11-30T02:32:00+00:00', 22.0), ('2026-11-30T02:37:00+00:00', 27.0)]; expected [('2026-11-30T02:32:00+00:00', 25.0), ('2026-11-30T02:37:00+00:00', 27.0)]
  (values shown are one run's; the requirement is that the bucket beginning at the minute-rounded StartTime carries every datum at or after that rounded instant — here the five points at minutes 2..6 of the 1..10 series, sum 25 — and the emulator omits the datum at the rounded boundary itself, sum 22.)

Check cloudwatch.period-rollup-query-alignment [mismatch]:
  AssertionError: the aligned bucket carries all 5 samples regardless of where StartTime lands inside it, got 4.0
  (GetMetricStatistics Namespace=<unique ns>, MetricName=Requests, Period=300, StartTime=base+30s, EndTime=base+5m over five 1-minute points 1.0..5.0 at base+0m..base+4m. Expected Timestamp=base, SampleCount=5.0, Sum=15.0, Minimum=1.0, Maximum=5.0. Emulator: Timestamp=base (correct), SampleCount=4.0.)

Model basis: GetMetricStatisticsInput.StartTime / GetMetricDataInput.StartTime documentation — inclusive, and "Start time less than 15 days ago - Round down to the nearest whole minute. For example, 12:32:34 is rounded down to 12:32:00."

## Steps to Reproduce
1. Pick a 5-minute-aligned instant `base` safely in the past (e.g. now - 15 min, seconds=0) so no bucket is partial, and a fresh namespace.
2. PutMetricData into that namespace: MetricName=Requests, Unit=Count, one datum per minute at base+0m..base+4m with Values 1.0,2.0,3.0,4.0,5.0.
3. Poll GetMetricStatistics(Period=60, StartTime=base, EndTime=base+5m, Statistics=[Sum,SampleCount,Minimum,Maximum]) until all five buckets are readable — these agree with AWS.
4. Call GetMetricStatistics with the SAME EndTime and Period=300 but StartTime=base+30s (30 s into the bucket). AWS rounds StartTime down to base and returns exactly one datapoint: Timestamp=base, SampleCount=5.0, Sum=15.0, Minimum=1.0, Maximum=5.0. The emulator returns Timestamp=base with SampleCount=4.0 (and correspondingly short Sum/Minimum), having dropped the datum stamped exactly at base.
5. For the GetMetricData arm: publish ten 1-minute points with Values 1..10 at base+0m..base+9m, then GetMetricData with a single MetricStat (Stat=Sum, Period=300), StartTime=base+2m30s, EndTime=base+12m, ScanBy=TimestampAscending. AWS returns [(base+2m, 25.0), (base+7m, 27.0)]; the emulator returns [(base+2m, 22.0), (base+7m, 27.0)].
6. Repeat step 5 with StartTime=base+2m (already minute-aligned): both agree, confirming the divergence is only the discarded sub-minute head of the first bucket.
