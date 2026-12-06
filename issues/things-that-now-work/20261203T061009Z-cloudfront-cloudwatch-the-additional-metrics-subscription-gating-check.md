Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription
Issue-Key: cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription|run#49|Timeout|time.sleep(max(1.0, min(_METRIC_INTERVAL_S, float(until_next_round))))
Issue-Commit: c8d8a2c644c78aaf475a145037951b89bf0d95b6

# cloudfront__cloudwatch: the additional-metrics subscription-GATING check still reaches no verdict — a monitoring-subscribed distribution publishes no AWS/CloudFront CacheHitRate, so the differential against the unsubscribed twin is never evaluated (600 s budget exhausted)

> _Note: this issue was identified against the code base at commit `c8d8a2c644c78aaf475a145037951b89bf0d95b6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMonitoringSubscription

## Description
One root cause (Cause 1 of 1). Failing check: cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription.

This is a recurrence of the same symptom for the same check id that fixed issues 20261129T132236Z-cloudfront-cloudwatch-the-subscription-gating-differential-for-cloudfront.md, 20261128T150016Z-cloudfront-cloudwatch-the-monitoring-subscription-metric-gating-check--r2.md and 20261115T092147Z-cloudfront-cloudwatch-the-monitoring-subscription-metric-gating-check.md each recorded; a resolved issue never owns a failure, so it is re-reported here. Related but NOT covering: open issue 20261118T131652Z-cloudfront-cloudwatch-reopens-20261115t110550z-cloudfront-cloudwatch-the-obs.md carries the SIBLING reconciliation check (obs-cloudfront-1-additional-metrics-match-recorded-edge-outcomes), not this gating/negative half, and does not carry this check's replay key. The replay marked this check neither OWNED nor ALREADY FILED.

Cause 1 of 1: a distribution with an ENABLED real-time monitoring subscription publishes no AWS/CloudFront additional metric series for traffic its edge serves, so the subscribed/unsubscribed differential this check is built on never becomes observable and the check is killed at its budget without evaluating a single comparison.

AWS:      Smithy: CreateMonitoringSubscription (POST /2020-05-31/distributions/{DistributionId}/monitoring-subscription, 200) with MonitoringSubscription.RealtimeMetricsSubscriptionConfig.RealtimeMetricsSubscriptionStatus = Enabled|Disabled; GetMonitoringSubscription answers 404 NoSuchMonitoringSubscription for a distribution with none. The metric catalogue itself is recorded behavior only: once the subscription is Enabled and viewer requests are served at the distribution's published DomainName, the AWS/CloudFront namespace carries the subscription-gated series CacheHitRate (Average), OriginLatency (p90 extended statistic) and 403ErrorRate under the dimension PAIR DistributionId=<distribution id> + Region='Global' (CloudFront publishes distribution telemetry into us-east-1 only), while the always-on series Requests (Sum) and 4xxErrorRate are published for BOTH distributions. GetMetricStatistics returns a datapoint for the subscribed distribution's CacheHitRate within the check's 30 s polling cadence. The requirement is that gating relation — gated series present for the subscribed distribution and absent (no datapoints and not in ListMetrics) for an identically-driven unsubscribed twin, with Requests/4xxErrorRate matching what each edge served. Particular ids, counts and the minute of one run are not requirements.
Emulator: the check produces no assertion result at all — the replay detail is 'Error: Check timed out after 600.0s', verdict mismatch. Its awaited effects are GetDistribution until Status=='Deployed' (1200 s) for both distributions, a bounded GET of each distribution's DomainName until 200 (300 s, 15 s per request), and then _await_additional_metrics_live: GetMetricStatistics in AWS/CloudFront for CacheHitRate with Dimensions DistributionId=<subscribed id>, Region='Global' until >=1 datapoint (900 s at 30 s, driving identical warm-up GETs to both sides each round). The run budget expires inside those barriers; no AWS/CloudFront datapoint is ever observed, so the negative half (the unsubscribed twin staying empty) is never reached either.
Why:      a client that opts a distribution in to additional metrics gets permanently empty CacheHitRate / OriginLatency / 403ErrorRate series, so dashboards and alarms built on them never leave INSUFFICIENT_DATA and the opt-in cannot be distinguished from not subscribing at all — the exact boundary CloudFront bills for. Equally, nothing proves the gated series are WITHHELD without a subscription, so an emulator that published them unconditionally would also go unnoticed.
Fix:      the CloudFront edge data plane's per-request outcome recording plus the AWS/CloudFront metric-publication path that CreateMonitoringSubscription gates (served edge responses -> CloudWatch datapoints under DistributionId + Region='Global', in us-east-1), and the distribution lifecycle/edge host that must first reach Deployed and answer viewer GETs at the DomainName it publishes. Not the check: its per-request HTTP timeout is 15 s and it carries its own DATAPLANE_UNIMPLEMENTED marker precisely so a never-serving edge reads as a fidelity failure rather than a runner error.
Traces:   cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1213/1317 passed (92.1%); bootstrap_signal false. Under '### cloudfront__cloudwatch': 1/2 (50%), 1 failed.

  [mismatch] cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription
    Error: Check timed out after 600.0s

Actual: no assertion result is produced. The check creates one S3-origin OAC-protected bucket, TWO distributions over it with the same managed cache policy Managed-CachingOptimized (658327ea-f89d-4fab-a63d-7e88639e58f6) so the subscription is the only difference, enables the subscription on A, confirms GetMonitoringSubscription(A) reads back 'Enabled' and that GetMonitoringSubscription(B) is refused NoSuchMonitoringSubscription 'The monitoring subscription does not exist.', then blocks in _wait_distribution_deployed / _fetch_ok / _await_additional_metrics_live. No AWS/CloudFront CacheHitRate datapoint for Dimensions DistributionId=<A>, Region='Global' ever appears, and the 600 s run budget ends the check before its own 900 s give-up point.

Expected (AWS), per the check's contract: after both distributions reach Deployed and identical traffic is driven at both edges, GetMetricStatistics in us-east-1 for AWS/CloudFront CacheHitRate (Average), OriginLatency (ExtendedStatistics p90) and 403ErrorRate under DistributionId=<A>, Region='Global' returns datapoints for the subscribed distribution, the same queries plus ListMetrics return NOTHING for the unsubscribed distribution B, and Requests (Sum) and 4xxErrorRate are present for both and match the statuses/X-Cache values the edges actually answered (within the check's own ±1 request and 0.1 percentage-point slack).

This is not a runner fault: every HTTP call carries a 15 s timeout and the check raises its own DATAPLANE_UNIMPLEMENTED marker when an edge never serves, so that a dead edge is classified as fidelity, not environment.

## Steps to Reproduce
1. Clone the repo, boot the emulator built from that checkout, and replay simparity-behavioral-aws-v1.
2. Create an S3 bucket with objects at 'warmup.txt' and 'present-0.txt'..'present-9.txt', leaving 'absent-never-written.txt' unwritten; create an origin access control (type s3, sigv4/always) and grant both distributions s3:GetObject only.
3. CreateDistributionWithTags TWICE over that bucket with cache policy 658327ea-f89d-4fab-a63d-7e88639e58f6 (A = subscribed, B = control) and poll GetDistribution for each until Status == 'Deployed'.
4. CreateMonitoringSubscription(DistributionId=A, MonitoringSubscription={'RealtimeMetricsSubscriptionConfig': {'RealtimeMetricsSubscriptionStatus': 'Enabled'}}); confirm GetMonitoringSubscription(A) == 'Enabled' and GetMonitoringSubscription(B) is refused 404 NoSuchMonitoringSubscription.
5. GET '<DomainName>/warmup.txt' on BOTH distributions until each answers 200, then keep driving identical warm-up GETs while polling GetMetricStatistics (region us-east-1) Namespace='AWS/CloudFront', MetricName='CacheHitRate', Dimensions=[DistributionId=A, Region='Global'], Period=60, Statistics=['Average'] every 30 s.
6. Observed: no datapoint ever appears and the check is killed at the 600 s budget with no verdict. Expected: a CacheHitRate datapoint for A, and nothing at all for B.
7. Re-replay cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription to confirm the fix.
