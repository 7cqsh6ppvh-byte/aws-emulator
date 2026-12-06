Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: logs__opensearch.obs-opensearch-3-index-slow-and-application-logs-publish-to-their-own-log-groups logs__opensearch.opensearch-search-slow-logs-reach-the-log-group-only-for-an-index-over-threshold
Issue-Key: logs__opensearch.obs-opensearch-3-index-slow-and-application-logs-publish-to-their-own-log-groups|run#52|Timeout|time.sleep(2)
Issue-Key: logs__opensearch.opensearch-search-slow-logs-reach-the-log-group-only-for-an-index-over-threshold|run#43|Timeout|time.sleep(2)
Issue-Commit: 98207fefd2e845745863a495f6d0ac9b0d30896b

# logs__opensearch: domain log publishing delivers nothing — the INDEX_SLOW_LOGS/ES_APPLICATION_LOGS and SEARCH_SLOW_LOGS contracts both reach no verdict

> _Note: this issue was identified against the code base at commit `98207fefd2e845745863a495f6d0ac9b0d30896b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateDomainConfig

## Description
Cause 1 of 1: OpenSearch Service domain log publishing to CloudWatch Logs never produces a delivered event, so both log-publishing checks spend their entire per-check budget without reaching their terminal consumer read. Failing checks: logs__opensearch.obs-opensearch-3-index-slow-and-application-logs-publish-to-their-own-log-groups and logs__opensearch.opensearch-search-slow-logs-reach-the-log-group-only-for-an-index-over-threshold.

AWS: log publishing is disabled on a new domain ("All the logs are disabled by default"). One UpdateDomainConfig carrying LogPublishingOptions moves the domain Active → Processing → Active (the OpenSearch developer guide: enabling publishing "typically takes about 30 minutes"), after which DescribeDomain/DescribeDomainConfig echo each enabled LogType with the CloudWatchLogsLogGroupArn given (the bare group ARN, without the ':*' suffix DescribeLogGroups appends) and Enabled=true, and exactly the requested LogTypes enabled. From then on the engine publishes to the named group per log type and only per log type: with an index-level slowlog threshold of 0ms, indexing a document delivers an INDEX_SLOW_LOGS line naming that index and carrying `took` plus the document's marker, a search over an index whose threshold is exceeded delivers a SEARCH_SLOW_LOGS line naming that index, an untouched twin index (threshold -1 / no slowlog setting) delivers nothing, and a slow-log line never appears in the ES_APPLICATION_LOGS group. Recorded behavior only for the line content; the LogPublishingOptions echo is modeled on DescribeDomain's DomainStatus.

Emulator: both checks end with "Check timed out after 60.0s" and no assertion result, so no delivered event is ever read at the consumer (logs FilterLogEvents/GetLogEvents on the configured group). The blocking observations the budget is spent on are, in order: the domain settling with every configured LogPublishingOptions Status Active, the data plane stopping its 403 answers to SigV4-signed requests, and finally the delivery poll for the slow-log line (up to 900s). Hypothesis: nothing is ever published to the configured log group, so the terminal poll could never succeed even with a longer budget; the sibling checks under this same heading already show this domain's data plane and publishing never converging (20261201T041707Z-logs-opensearch-the-cloudformation-deployed-fgac-opensearch-domain-f0ac0e.md, 20261129T000034Z-logs-opensearch-the-directly-created-fgac-audit-logs.md), and those issues cover the FGAC/audit-log checks, not these two.

Why: a client that enables INDEX_SLOW_LOGS, SEARCH_SLOW_LOGS or ES_APPLICATION_LOGS to diagnose a slow index or a failing query sees an empty log group forever, with the control plane reporting the publishing option as enabled — an observability dead end that also makes per-log-type scoping (one group per LogType, nothing for an index below threshold) untestable.

Fix: the opensearch domain's log-publishing path — the UpdateDomainConfig/CreateDomain handler's LogPublishingOptions state (its Processing window and Status reaching Active) and the engine-side emitter that must write slow-log and application-log records into the configured CloudWatch Logs group, routed by LogType, plus the domain REST data plane's readiness for SigV4-signed requests that the delivery depends on.

Traces: logs__opensearch.obs-opensearch-3-index-slow-and-application-logs-publish-to-their-own-log-groups and logs__opensearch.opensearch-search-slow-logs-reach-the-log-group-only-for-an-index-over-threshold (both mismatch, timed out after 60.0s).

## Evidence
Expected: after UpdateDomainConfig enables INDEX_SLOW_LOGS → <index-group-arn> and ES_APPLICATION_LOGS → <app-group-arn> (or SEARCH_SLOW_LOGS → <group-arn>), DescribeDomain echoes each LogType with that exact bare group ARN and Enabled=true with exactly those types enabled; indexing into an index with slowlog threshold 0ms delivers an INDEX_SLOW_LOGS line naming the index and containing `took` and the document marker; a search over an index past its threshold delivers a SEARCH_SLOW_LOGS line naming that index; an untouched twin index delivers nothing and the slow-log line never lands in the ES_APPLICATION_LOGS group.
Actual: no line is ever delivered and no assertion is reached — the suite reports for both checks "Error: Check timed out after 60.0s". The 900s terminal poll of the configured log group is never satisfied, and the budget is consumed in the domain-settled / data-plane-ready waits that precede it.

## Steps to Reproduce
1. logs CreateLogGroup for the index-slow group and the application-logs group (and a resource policy permitting es.amazonaws.com delivery); note each bare group ARN.
2. opensearch CreateDomain with logs disabled; wait until DescribeDomain reports Processing=false with an Endpoint.
3. opensearch UpdateDomainConfig with LogPublishingOptions {INDEX_SLOW_LOGS:{CloudWatchLogsLogGroupArn:<index-arn>,Enabled:true}, ES_APPLICATION_LOGS:{CloudWatchLogsLogGroupArn:<app-arn>,Enabled:true}} (second check: SEARCH_SLOW_LOGS only); wait for the domain to settle with those options Active and assert the DescribeDomain echo.
4. On the domain REST endpoint (SigV4-signed), set index.indexing.slowlog.threshold.index.* to 0ms on one index and leave a twin untouched (search check: set search slowlog thresholds and run a search).
5. Index a marked document / run the search, then poll logs on the configured group for a line naming that index and carrying `took` — observe nothing is ever delivered and the check times out.
