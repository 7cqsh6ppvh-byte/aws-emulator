Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription
Issue-Key: cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription|run#49|Timeout|time.sleep(max(1.0, min(_METRIC_INTERVAL_S, float(until_next_round))))
Issue-Commit: e02659c66366b0bc97b83397312c7d9ae8b6a15e

# cloudfront__cloudwatch: the subscription-gating differential for CloudFront additional metrics reaches no verdict — the subscribed/unsubscribed barrier never completes and the check is killed at its 600 s cap

> _Note: this issue was identified against the code base at commit `e02659c66366b0bc97b83397312c7d9ae8b6a15e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricStatistics

## Description
Cause 1 of 1: with two identically configured distributions differing only in their monitoring subscription, the AWS/CloudFront series needed to compare them never all appear for one shared minute, so the check's bounded differential barrier never becomes ready and the whole run is killed at its replay cap (`Check timed out after 600.0s`) with no assertion evaluated. Failing check: cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription.

AWS:      Smithy models only the control plane here — CreateMonitoringSubscription/GetMonitoringSubscription carry MonitoringSubscription.RealtimeMetricsSubscriptionConfig.RealtimeMetricsSubscriptionStatus (enum Enabled|Disabled), and CloudWatch's GetMetricStatistics takes Namespace/MetricName/Dimensions/Period/Statistics|ExtendedStatistics and returns Datapoints without constraining which series exist. The metric split is documented AWS behavior: in namespace AWS/CloudFront, dimensions DistributionId + Region='Global', the DEFAULT series — Requests, BytesDownloaded, BytesUploaded, TotalErrorRate, 4xxErrorRate, 5xxErrorRate — are published for EVERY distribution with no opt-in, while the ADDITIONAL series — CacheHitRate, OriginLatency and the per-status 401/403/404/502/503/504 error rates — are published only while that distribution's monitoring subscription is Enabled and are withheld entirely from a distribution that has none. The requirement is that gating relation plus the fact that served edge outcomes produce a datapoint for the minute in which they were served; one run's distribution ids, counts and minutes are not requirements.

Emulator: the check warms both edges, then issues identical bursts (one first request + 3 repeats on a present key, 2 requests on a never-written key) to the subscribed distribution A and the unsubscribed control B inside a single minute, and polls every 30 s for a minute in which it can read, together, A's CacheHitRate (Average), A's 403ErrorRate (Average), A's OriginLatency (p90), B's Requests (Sum) >= the burst size and B's 4xxErrorRate (Average). That set is never complete: no barrier minute is ever reached, the loop runs on until the replay cap, and the check dies with `Check timed out after 600.0s` without ever evaluating its claim (that none of CacheHitRate/OriginLatency/403ErrorRate has a datapoint, and ListMetrics lists none of them, for the unsubscribed control while its Requests metric IS listed). Its twin in the same service group, cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-match-recorded-edge-outcomes, PASSES in this replay (cloudfront__cloudwatch 1/2), so the edge serves and the subscribed side's gated series exist — what is missing is specific to the two-distribution differential. Hypothesis (neither the model nor the recording states the mechanism): the unsubscribed control's DEFAULT series are being withheld too — most likely 4xxErrorRate (and/or Requests) is treated as subscription-gated rather than default, or the second, unsubscribed distribution publishes no AWS/CloudFront datapoints at all — so the barrier's B-side conditions can never hold.

Why:      a client relying on AWS's behavior loses the baseline it gets for free: 4xxErrorRate, 5xxErrorRate, TotalErrorRate, Requests and the byte counters must exist for every distribution, and they are what console graphs, error-rate alarms and anomaly detectors use before anyone opts in to additional metrics. If the default series are gated behind CreateMonitoringSubscription, every such alarm on an unsubscribed distribution sits in INSUFFICIENT_DATA forever and an outage at the edge is invisible; conversely a client cannot verify that enabling the subscription is what unlocks CacheHitRate/OriginLatency, because the control it compares against is silent.

Fix:      the AWS/CloudFront metric publication path and the gate CreateMonitoringSubscription controls — the per-distribution outcome recording that must publish the default series (Requests, BytesDownloaded, BytesUploaded, TotalErrorRate, 4xxErrorRate, 5xxErrorRate) for every distribution regardless of subscription state, and publish CacheHitRate/OriginLatency/<status>ErrorRate (and list them in ListMetrics) only while RealtimeMetricsSubscriptionStatus is Enabled — applied per distribution, so a second, unsubscribed distribution in the same account is metered independently.

Related OPEN issues that do NOT cover this check (the replay marked it neither ALREADY FILED nor OWNED, so no open issue carries its current replay key): 20261125T060021Z-cloudfront-cloudwatch-a-deployed-distribution-s-announced-edge.md lists this check id but was filed for the earlier symptom where BOTH additional-metrics checks aborted at their _fetch_ok barrier with DATAPLANE_UNIMPLEMENTED because the edge served nothing — the edge now serves and the twin check passes, so that cause is not this one; likewise 20261118T131652Z-cloudfront-cloudwatch-reopens-20261115t110550z-cloudfront-cloudwatch-the-obs.md and 20261110T105638Z-cloudfront-4-net-new-causes-origin-group-failover.md.

Traces:   cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription (killed at the 600 s cap inside the differential barrier loop, before the gating assertions).

## Evidence
Failing check: [mismatch] cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription
  Error: Check timed out after 600.0s

Passing twin in the same service group (so the edge data plane and the subscribed side's gated series are not the gap): cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-match-recorded-edge-outcomes — cloudfront__cloudwatch 1/2 (50%).

The barrier that never completes (from the check): for one round minute it must read, together,
  A (subscribed): CacheHitRate (Average), 403ErrorRate (Average), OriginLatency (ExtendedStatistics p90)
  B (unsubscribed control): Requests (Sum) >= <requests sent to B> - 1, 4xxErrorRate (Average)
each with Namespace 'AWS/CloudFront', Dimensions DistributionId=<id> + Region='Global', Period 60, plus ListMetrics for A:CacheHitRate and B:Requests. Both distributions use the managed cache policy Managed-CachingOptimized (658327ea-f89d-4fab-a63d-7e88639e58f6) over the same S3 origin and receive identical traffic; the ONLY difference is the monitoring subscription.

Expected (AWS): within a few minutes of the burst that minute's datapoints exist — for A all five series above, and for B at least Requests (Sum == requests sent, +-1) and 4xxErrorRate (Average == 100 * 4xx responses / requests, +-0.1), since Requests and 4xxErrorRate are default metrics needing no subscription. The check would then assert that for B, GetMetricStatistics returns Datapoints == [] for CacheHitRate, OriginLatency (p90) and 403ErrorRate and ListMetrics lists none of them, while ListMetrics does list B's Requests.
Actual: the barrier set is never complete for any round minute, the 30 s poll loop runs until the replay cap, and the check is killed with no assertion evaluated — the gating claim is entirely unverified. (The run's distribution ids, host names, minutes and counts are per-run values, not requirements.)

## Steps to Reproduce
1. Clone the repo, boot the emulator built from that checkout, and replay simparity-behavioral-aws-v1.
2. Create an S3 bucket holding the present key and leaving the absent key unwritten; create an origin access control and grant s3:GetObject (no s3:ListBucket, so a signed GET for a missing key is answered 403) to both distributions.
3. CreateDistribution TWICE over that bucket with identical configuration, both using managed cache policy 658327ea-f89d-4fab-a63d-7e88639e58f6; poll GetDistribution until both report Status 'Deployed'.
4. CreateMonitoringSubscription on distribution A with RealtimeMetricsSubscriptionConfig.RealtimeMetricsSubscriptionStatus 'Enabled' (confirm GetMonitoringSubscription reads back 'Enabled'); leave distribution B with NO monitoring subscription.
5. Inside one 60 s period send identical traffic to each: a present key once plus 3 repeats (200) and a never-written key twice (403 from the origin through OAC).
6. Read AWS/CloudFront, Dimensions DistributionId=<id> + Region='Global', Period 60 for that minute: A's CacheHitRate/403ErrorRate (Average) and OriginLatency (p90), and B's Requests (Sum) and 4xxErrorRate (Average). Observed: these never all resolve for any one minute, so the run is cut off at its budget. Expected: A's gated series and B's default Requests/4xxErrorRate are all present for the burst minute.
7. Then assert B has NO datapoints and NO ListMetrics entries for CacheHitRate, OriginLatency or 403ErrorRate while its Requests metric IS listed.
8. Re-replay cloudfront__cloudwatch.obs-cloudfront-1-additional-metrics-withheld-without-monitoring-subscription to confirm the fix.
