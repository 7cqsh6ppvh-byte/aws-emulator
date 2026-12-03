Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pi.get-resource-metrics-answers-every-query-whatever-the-token pi.list-available-resource-metrics-answers-one-page-whatever-the-token pi.list-available-resource-dimensions-metric-other-than-db-load-rejected
Issue-Shape-Id: com.amazonaws.pi#PerformanceInsightsv20180227
Issue-Key: pi.get-resource-metrics-answers-every-query-whatever-the-token|_source_instance#1|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Key: pi.list-available-resource-metrics-answers-one-page-whatever-the-token|_source_instance#2|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Key: pi.list-available-resource-dimensions-metric-other-than-db-load-rejected|_source_instance#1|AssertionError|raise AssertionError(f"the source instance was still {state!r} at its deadline")
Issue-Commit: 7d51c69f4bbcb803c8dee005aade57f357fca18a

# pi: GetResourceMetrics, ListAvailableResourceDimensions and ListAvailableResourceMetrics page their answers (and re-page a NextToken they never issued) where Performance Insights answers the whole queried set in one page with no NextToken

> _Note: this issue was identified against the code base at commit `7d51c69f4bbcb803c8dee005aade57f357fca18a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetResourceMetrics

## Description
One root cause, grounded in the three checks the behavioral suite lists under `### pi` that are failing in this run (see Traces). This cause is NOT covered by the open issue 20261120T153000Z-pi-rds-the-published-db-instance-endpoint-is-unreachable-from-the-replay-client.md (that one is about dialing a published DB endpoint; this one needs no DB session), and the resolved issue 20261127T145356Z-pi-5-net-new-causes-a-performance-insights.md explicitly does NOT cover it either — its Resolution section records this pagination divergence verbatim as "NOT part of this issue, recorded here for the next scan". This is that report.

Cause 1 of 1: the three MaxResults-bearing Performance Insights read operations split their answer into pages, and accept a NextToken the service never minted as a page cursor, instead of answering the whole queried set in one page.

AWS: Smithy (com.amazonaws.pi#PerformanceInsightsv20180227): GetResourceMetrics, ListAvailableResourceDimensions and ListAvailableResourceMetrics each declare `MaxResults` (shape MaxResults, @range 0..25), an input/output `NextToken` (@length 1..8192, @pattern ^[a-zA-Z0-9_=-]+$) and a `paginated` trait with inputToken/outputToken NextToken and pageSize MaxResults. The model therefore PERMITS a NextToken but never requires one to be emitted. Recorded behavior: for the sets these three checks ask for, the service answers everything in ONE response and omits NextToken entirely even when MaxResults=1 — GetResourceMetrics(MetricQueries=[db.load.avg, db.load.max], MaxResults=1) returns a MetricList holding BOTH metric keys and no NextToken; ListAvailableResourceDimensions(Metrics=["db.load"], MaxResults=1) returns every dimension Group of db.load (db.sql, db.wait_event, db.user, db.host among them) and no NextToken; ListAvailableResourceMetrics likewise answers its whole catalog in one page. A NextToken that matches the modeled pattern but the service never issued is NOT honoured as a cursor: the same request carrying it is answered with the same series/catalog over the same window (GetResourceMetrics also repeats the same AlignedStartTime/AlignedEndTime and the same Identifier), still with no NextToken.

Emulator: these three handlers run their results through a page-splitting path keyed off MaxResults, so a small MaxResults truncates the answer and mints a NextToken, and a forged NextToken is decoded and used as a cursor into that page sequence rather than being ignored. The repo's own replay experiment, recorded in the Resolution of 20261127T145356Z-pi-5-net-new-causes-a-performance-insights.md, states this directly: with the rds provisioning span forced to 0 ms all three checks got past their source-instance wait "and then failed further on, on pagination behaviours this issue does not name — MaxResults on GetResourceMetrics, ListAvailableResourceDimensions and ListAvailableResourceMetrics, each of which the recordings answer in one page with no NextToken".

Why: a client that passes MaxResults (as the SDK paginators do, and as any caller bounding a response does) receives a PARTIAL metric series or a partial dimension/metric catalog and is told to continue, where AWS already gave it everything; code that keys off the presence of NextToken loops over pages AWS never produces. Conversely a client that replays a stale or forged token is silently served a different slice instead of the full, window-stable answer, so the Identifier/AlignedStartTime/AlignedEndTime/series it gets back does not correspond to the query it made.

Fix: the GetResourceMetrics, ListAvailableResourceDimensions and ListAvailableResourceMetrics handlers in the pi crate (services/service-com-amazonaws-pi-performanceinsightsv20180227/src/ops/) must answer the whole queried set for these shapes and omit NextToken, rather than applying the crate's shared page-splitting/page-token decode to them; the forged-token path must not move the window or the slice.

Note for the fixer on replay: all three checks currently abort BEFORE reaching these assertions, in their own `_source_instance` provisioning wait with "AssertionError: the source instance was still 'creating' at its deadline". That blocking symptom is Cause 1 of the resolved issue 20261127T145356Z-pi-5-net-new-causes-a-performance-insights.md, which DECLINED it on the analysis that the checks' wait window (min(1500 s, time_left-600 s)) can be zero so they never poll a second time; it is deliberately NOT re-filed here and is not part of this issue. Reproduce this cause the way that issue's Resolution did — with the rds provisioning transition span set to 0 ms so the wait is satisfied on the first poll — or call the three operations directly against any available PI-enabled source.

Traces: pi.get-resource-metrics-answers-every-query-whatever-the-token, pi.list-available-resource-metrics-answers-one-page-whatever-the-token, pi.list-available-resource-dimensions-metric-other-than-db-load-rejected.

## Evidence
Expected (AWS, as the three checks encode the recordings):
- GetResourceMetrics(ServiceType='RDS', Identifier=<DbiResourceId>, MetricQueries=[{'Metric':'db.load.avg'},{'Metric':'db.load.max'}], StartTime=end-10min, EndTime=end, PeriodInSeconds=60, MaxResults=1) -> HTTP 200, sorted MetricList keys == ['db.load.avg','db.load.max'], 'NextToken' NOT in the response. The same request plus NextToken='Zm9yZ2VkLW1ldHJpY3MtcGFnZS10b2tlbi0wMDAx' (matches ^[a-zA-Z0-9_=-]+$, never issued) -> the same two keys, the same (AlignedStartTime, AlignedEndTime) and the same Identifier, still no NextToken.
- ListAvailableResourceDimensions(ServiceType='RDS', Identifier=<DbiResourceId>, Metrics=['db.load'], MaxResults=1) -> HTTP 200 listing the SAME dimension groups as the unbounded call (superset of db.sql, db.wait_event, db.user, db.host) and no NextToken.
- ListAvailableResourceMetrics(... MaxResults small / forged NextToken='c2ltMnJlYWwtbmV2ZXItaXNzdWVkLXRva2Vu') -> one page, whole catalog, no NextToken.

Actual (emulator): each of the three operations truncates its answer to MaxResults and emits a NextToken, and decodes the forged NextToken as a page cursor instead of ignoring it — recorded in this repo by the replay experiment documented in the Resolution of 20261127T145356Z-pi-5-net-new-causes-a-performance-insights.md ('each of which the recordings answer in one page with no NextToken, while this emulator pages each of them').

In THIS run the three checks never reach those assertions: each aborts in its own provisioning wait with 'AssertionError: the source instance was still \'creating\' at its deadline' (the already-declined Cause 1 of that resolved issue, not re-filed here).

## Steps to Reproduce
1. Create a Performance-Insights-enabled RDS source: rds.create_db_subnet_group over the VPC's subnets, then rds.create_db_instance(DBInstanceClass='db.t3.medium', Engine='mysql', AllocatedStorage=20, StorageType='gp2', BackupRetentionPeriod=0, MultiAZ=False, PubliclyAccessible=False, EnablePerformanceInsights=True, PerformanceInsightsRetentionPeriod=7, DBSubnetGroupName=..., VpcSecurityGroupIds=[...]); poll rds.describe_db_instances until DBInstanceStatus=='available' and read DbiResourceId. (If the poll does not settle, set the rds crate's provisioning transition span to 0 ms as the resolved issue 20261127T145356Z's Resolution did, or reuse any instance already available.)
2. pi.get_resource_metrics(ServiceType='RDS', Identifier=dbi, MetricQueries=[{'Metric':'db.load.avg'},{'Metric':'db.load.max'}], StartTime=now-10min, EndTime=now, PeriodInSeconds=60, MaxResults=1) -> assert both metric keys are present and 'NextToken' is absent. Repeat the identical call with NextToken='Zm9yZ2VkLW1ldHJpY3MtcGFnZS10b2tlbi0wMDAx' -> assert the same keys, the same AlignedStartTime/AlignedEndTime, the same Identifier and no NextToken.
3. pi.list_available_resource_dimensions(ServiceType='RDS', Identifier=dbi, Metrics=['db.load']) and then the same call with MaxResults=1 -> assert both answers list the identical set of dimension Groups and neither carries a NextToken.
4. pi.list_available_resource_metrics(ServiceType='RDS', Identifier=dbi, MetricTypes=['db'], MaxResults=1) and the same call with NextToken='c2ltMnJlYWwtbmV2ZXItaXNzdWVkLXRva2Vu' -> assert one page, the same catalog, no NextToken.

## Resolution

Cause 1 of 1 is FIXED. `GetResourceMetrics`, `ListAvailableResourceDimensions` and
`ListAvailableResourceMetrics` now answer the whole queried set in one response: the series of
every `MetricQueries` element, every dimension group of every named metric type, and the whole
catalog of every named metric type. None of the three issues a `NextToken`, none truncates its
answer to `MaxResults`, and a `NextToken` presented to one of them — which it never handed out —
selects nothing, so the same request is answered with the same `Identifier`, the same
`AlignedStartTime`/`AlignedEndTime` and the same series or catalog with or without it. The
cursor-scope digest and the page-token decode remain where cursors ARE issued: the operations
paging a stored record set (`DescribeDimensionKeys`, `ListPerformanceAnalysisReports`,
`ListPerformanceAnalysisReportRecommendations`), which still refuse a token they did not issue
with `state::INVALID_PAGE_TOKEN_MESSAGE`. The data-point budget `GetResourceMetrics` holds its
grid to is now measured against every metric query of the request, and its sentence no longer
advises `MaxResults`, which can no longer bring a response back inside it.

The rule is pinned by tables in the three suites
(`tests/all/resource_metrics.rs`, `tests/all/resource_dimensions.rs`,
`tests/all/available_resource_metrics.rs`), spanning the query/metric-type lists, both
`ServiceType` values, `MaxResults` absent and on and inside both modelled range bounds, and a
`NextToken` absent or one of the pattern-valid forgeries the shared harness lists.

NOT part of this issue: all three recorded checks still abort in their own `_source_instance`
provisioning wait ("the source instance was still 'creating' at its deadline"), which this
report names as the already-DECLINED Cause 1 of
`20261127T145356Z-pi-5-net-new-causes-a-performance-insights.md` — the checks' own wait window
can be zero, so only a zero provisioning span would satisfy their first poll, and a new DB
instance is never reported available to the first read. The convergence itself stays pinned by
`core/router/tests/all/pi_source_db_instance_reaches_available.rs`.
