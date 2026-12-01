Issue-Source: trace-sweep-divergence
Issue-Trace: service-quotas-catalog-list-aws-default-service-quotas-awscloudmap
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: service-quotas-catalog-list-aws-default-service-quotas-awscloudmap service-quotas-catalog-list-aws-default-service-quotas-bedrock-websearch service-quotas-catalog-list-aws-default-service-quotas-cloudshell service-quotas-catalog-list-aws-default-service-quotas-cloudwatchpredictions service-quotas-catalog-list-aws-default-service-quotas-cognito-sync service-quotas-catalog-list-aws-default-service-quotas-connect-campaigns service-quotas-catalog-list-aws-default-service-quotas-events service-quotas-catalog-list-aws-default-service-quotas-imagebuilder
Issue-Shape-Id: com.amazonaws.servicequotas#ServiceQuotasV20190624
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0BA10AAE"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0FE3F50E"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2DA90E5C"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-514A639A"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-76CF203B"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D589BB26"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D95E8A57"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-39158EC4"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C4E07D49"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-91D31FC1"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-937D704D"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFB6CE78"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C2A56602"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-58896C49"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-58896C49"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-239B0C0A"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-31C1321D"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7F7B4C39"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8331B29E"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E2110C81"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-31E5726E"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D9E1BB3C"].Description
Issue-Commit: d720c64615b892beb52ef95a2ca2b3db7a379f20

# ListAWSDefaultServiceQuotas drops the Description and UsageMetric dimensions from returned quota rows

> _Note: this issue was identified against the code base at commit `d720c64615b892beb52ef95a2ca2b3db7a379f20`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAWSDefaultServiceQuotas

## Description
Shared fault: for these ServiceCodes the emulator DOES return the right quota rows with the right QuotaCode/QuotaName/Value, but it serialises each ServiceQuota without its `Description` member (and, for one code, without a MetricDimensions entry inside `UsageMetric`). The call answers HTTP 200 and the diverging keys are `$.Quotas[QuotaCode="..."].Description` reported as missing. This bundle carries EIGHT ServiceCodes; a fixer must close all eight before submitting.

Shared AWS behaviour. Smithy: ServiceQuota has a `Description` member (target QuotaDescription, @length 0..350, @pattern ^.{0,350}$) documented as "The quota description." and a `UsageMetric` member (MetricInfo: MetricNamespace, MetricName, MetricDimensions map @length 0..10, MetricStatisticRecommendation @pattern ^(Sum|Maximum)$). AWS populates Description for every default quota that has one, and populates the full MetricDimensions map (Class/Resource/Service/Type) for every quota that reports usage. These members are part of the catalog row, not optional decoration.

Shared why: a client that renders or indexes quotas loses the human-readable text entirely — console-style quota tables and quota-increase request flows show a blank description, and anything that searches quotas by description text matches nothing. A dropped `UsageMetric.MetricDimensions.Resource` additionally breaks the documented join from a quota to its AWS/Usage CloudWatch metric: a caller that builds a GetMetricData query from the returned dimensions produces an under-specified query and reads the wrong (or no) usage series.

Shared fix: the ListAWSDefaultServiceQuotas response serializer / the catalog rows it reads — the ServiceQuota projection must carry Description and the complete UsageMetric.MetricDimensions map. Open issue 20261111T000000Z-service-quotas-listawsdefaultservicequotas-residual-misbound-rows-events-firehose-fms-fsx-gamelift-glue-imagebuilder.md names some of the same service codes but does not carry the replay keys below, so these are net-new.

Cause 1 of 8: ServiceCode "awscloudmap". AWS: Description is populated on all seven rows, e.g. L-514A639A "The maximum steady rate to call DiscoverInstances operation from a single account.", L-0FE3F50E "The maximum number of namespaces that you can create per Region.", L-2DA90E5C "The maximum number of instances that you can register in a Region using the same service.". Emulator: those rows are returned but `Description` is absent on L-514A639A, L-76CF203B, L-0BA10AAE, L-0FE3F50E, L-2DA90E5C, L-D589BB26 and L-D95E8A57. Why/Fix: as shared. Traces: service-quotas-catalog-list-aws-default-service-quotas-awscloudmap#task#1.

Cause 2 of 8: ServiceCode "bedrock-websearch". AWS: L-39158EC4 Description "The maximum number of Bedrock Web Search Tool queries per second in this account in the current region." and L-C4E07D49 Description "The maximum number of Bedrock Web Fetch Tool queries per second in this account in the current region.". Emulator: both rows returned with `Description` absent. Why/Fix: as shared. Traces: service-quotas-catalog-list-aws-default-service-quotas-bedrock-websearch#task#1.

Cause 3 of 8: ServiceCode "cloudshell". AWS: Description populated on L-937D704D ("The maximum number of hours that you can use AWS CloudShell per month in this account in the current Region."), L-C2A56602, L-AFB6CE78 and L-91D31FC1 ("The maximum size of your shell's home directory."). Emulator: all four rows returned with `Description` absent. Why/Fix: as shared. Traces: service-quotas-catalog-list-aws-default-service-quotas-cloudshell#task#1.

Cause 4 of 8: ServiceCode "cloudwatchpredictions". AWS: L-58896C49 carries Description "The maximum number of CloudWatch Anomaly Detection models allowed per AWS account." AND UsageMetric.MetricDimensions.Resource = "AnomalyDetector". Emulator: the row is returned but both `$.Quotas[QuotaCode="L-58896C49"].Description` and `$.Quotas[QuotaCode="L-58896C49"].UsageMetric.MetricDimensions.Resource` are absent. Why/Fix: as shared — this is the cause that also loses the usage-metric join. Traces: service-quotas-catalog-list-aws-default-service-quotas-cloudwatchpredictions#task#1.

Cause 5 of 8: ServiceCode "cognito-sync". AWS: L-239B0C0A Description "The maximum wait time for a bulk publish after a successful request in hours.". Emulator: the row is returned with `Description` absent. Why/Fix: as shared. Traces: service-quotas-catalog-list-aws-default-service-quotas-cognito-sync#task#1.

Cause 6 of 8: ServiceCode "connect-campaigns". AWS: L-7F7B4C39 Description "The maximum number of active campaigns that an AWS account can configure per Connect instance" and L-31C1321D Description "The maximum total number of campaigns that an AWS account can configure per Connect instance". Emulator: both rows returned with `Description` absent. Why/Fix: as shared. Traces: service-quotas-catalog-list-aws-default-service-quotas-connect-campaigns#task#1.

Cause 7 of 8: ServiceCode "events". AWS: L-8331B29E Description "The maximum number of events per second ingested per custom event bus, counted across all event sources and all accounts the bus is shared with." and L-E2110C81 Description "The maximum event throughput per Event Group per Second. Counted as the sum of (number of events) + (total size of those events in KB) delivered to a given event group within any one-second window.". Emulator: both rows returned with `Description` absent. Why/Fix: as shared. Traces: service-quotas-catalog-list-aws-default-service-quotas-events#task#1.

Cause 8 of 8: ServiceCode "imagebuilder". AWS: L-D9E1BB3C Description "The maximum number of steps that a single image workflow can contain." and L-31E5726E Description "The maximum number of image workflows that can be associated with a single image.". Emulator: both rows returned with `Description` absent. Why/Fix: as shared. Traces: service-quotas-catalog-list-aws-default-service-quotas-imagebuilder#task#1.

## Evidence
Replay verdict for all eight clusters: mismatch, expected_status 200 / actual_status 200 — rows present, members dropped.

Diverging keys, expected -> actual:
- awscloudmap: $.Quotas[QuotaCode="L-514A639A"].Description expected "The maximum steady rate to call DiscoverInstances operation from a single account." -> None; same for L-76CF203B, L-0BA10AAE, L-0FE3F50E, L-2DA90E5C, L-D589BB26, L-D95E8A57 (7 keys).
- bedrock-websearch: L-39158EC4.Description and L-C4E07D49.Description expected non-empty -> None.
- cloudshell: L-91D31FC1.Description, L-937D704D.Description, L-AFB6CE78.Description, L-C2A56602.Description expected non-empty -> None.
- cloudwatchpredictions: L-58896C49.Description expected "The maximum number of CloudWatch Anomaly Detection models allowed per AWS account." -> None; L-58896C49.UsageMetric.MetricDimensions.Resource expected "AnomalyDetector" -> None.
- cognito-sync: L-239B0C0A.Description expected "The maximum wait time for a bulk publish after a successful request in hours." -> None.
- connect-campaigns: L-31C1321D.Description and L-7F7B4C39.Description expected non-empty -> None.
- events: L-8331B29E.Description and L-E2110C81.Description expected non-empty -> None.
- imagebuilder: L-31E5726E.Description and L-D9E1BB3C.Description expected non-empty -> None.

The description strings above are AWS's fixed published text for those QuotaCodes (ServiceQuota.Description is @length 0..350), not per-run values.

## Steps to Reproduce
1. Boot the emulator from this checkout and point an AWS client at the Service Quotas endpoint.
2. Call ListAWSDefaultServiceQuotas for each ServiceCode: awscloudmap, bedrock-websearch, cloudshell, cloudwatchpredictions, cognito-sync, connect-campaigns, events, imagebuilder (e.g. `aws service-quotas list-aws-default-service-quotas --service-code cloudshell`).
3. Inspect the returned `Quotas` elements: the rows are present with correct QuotaCode/QuotaName/Value but `Description` is absent on the rows listed in the evidence; for cloudwatchpredictions, `UsageMetric.MetricDimensions.Resource` is absent on L-58896C49 as well.
4. Replay service-quotas-catalog-list-aws-default-service-quotas-awscloudmap#task#1 plus the seven fixture#step tokens in trace_ids to confirm.
