Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: logs__opensearch.osdocstat-log-publishing-update-while-creating-rejected
Issue-Key: logs__opensearch.osdocstat-log-publishing-update-while-creating-rejected|run#11|AssertionError|assert status.get("Processing") is True and not status.get("Endpoint"), (
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# opensearch CreateDomain settles instantly: DescribeDomain reports Processing=false with an Endpoint already published, so no configuration change is ever in flight and UpdateDomainConfig's in-progress refusal never fires

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDomain

## Description
Cause 1 of 1: a domain is reported as fully settled by the very first DescribeDomain after CreateDomain, so the "a change is in flight" state does not exist and the serialisation rule that depends on it cannot be exercised. Failing check: logs__opensearch.osdocstat-log-publishing-update-while-creating-rejected.

Related open issues that do NOT cover this check (the suite reported no owner for it) and describe the opposite symptom — a domain that never becomes usable: 20261120T043219Z-logs-opensearch-a-domain-created-for-slow-log.md, 20261125T144848Z-logs-opensearch-the-cloudformation-deployed-fgac-opensearch-domain.md, 20261129T000034Z-logs-opensearch-the-directly-created-fgac-audit-logs.md. This finding is the inverse (settled too early) and is filed separately.

AWS: Smithy (opensearch, 2021-01-01) models CreateDomain POST /2021-01-01/opensearch/domain returning DomainStatus, and DescribeDomain GET /2021-01-01/opensearch/domain/{DomainName} returning a required DomainStatus. DomainStatus$Processing is documented as "The status of the domain configuration. True if OpenSearch Service is processing configuration changes. False if the configuration is active." DomainStatus$Endpoint is documented as the "Domain-specific endpoint used to submit index, search, and data upload requests to the domain." A domain that has only just been created is therefore still processing its initial creation: Processing is true and no Endpoint is published yet; Endpoint appears, and Processing goes false, only once the cluster is active. While a change is in flight, UpdateDomainConfig (POST /2021-01-01/opensearch/domain/{DomainName}/config, modelled error ValidationException, httpError 400) refuses a further configuration change — here adding INDEX_SLOW_LOGS to LogPublishingOptions — with the fixed message "A change/update is in progress. Please wait for it to complete before requesting another change." (no variable parts), leaving LogPublishingOptions at exactly what CreateDomain set.

Emulator: the first DescribeDomain issued immediately after an accepted CreateDomain returns `Processing=False` and an already-populated `Endpoint` (the recorded run shows a bare host:port value for it; the address itself is per-environment and not the requirement — its presence this early is). Because the domain is never in a processing state, the in-flight precondition does not exist, and the ValidationException refusal of a concurrent UpdateDomainConfig that depends on it can never be produced.

Why: a client that polls DescribeDomain until Processing goes false — the documented way to wait for a domain or a configuration change to finish — gets an immediate "done" and proceeds against a domain whose creation it has not actually waited out. Conversely, a client that relies on OpenSearch serialising configuration changes sees a concurrent UpdateDomainConfig accepted where AWS refuses it 400 ValidationException, so code paths that handle the in-progress refusal (back off and retry) are never taken and a second change can silently overwrite the first.

Fix: the opensearch domain state machine behind CreateDomain/DescribeDomain — the domain's creation/change-in-flight tracking and the DescribeDomain serializer that projects Processing and Endpoint from it — must hold a newly created domain in Processing=true with Endpoint absent until creation completes, and UpdateDomainConfig's validation must refuse a configuration change while a change is in flight with ValidationException and AWS's fixed in-progress message, leaving LogPublishingOptions unchanged.

Traces: logs__opensearch.osdocstat-log-publishing-update-while-creating-rejected.

## Evidence
Expected (AWS): DescribeDomain immediately after CreateDomain reports DomainStatus.Processing = true and no DomainStatus.Endpoint; UpdateDomainConfig issued in that window fails with HTTP 400, Error.Code "ValidationException" and Error.Message exactly "A change/update is in progress. Please wait for it to complete before requesting another change."; a subsequent DescribeDomain still reports LogPublishingOptions as CreateDomain set them (ES_APPLICATION_LOGS enabled against the granted log group, no INDEX_SLOW_LOGS).
Actual (emulator): `AssertionError: expected the just-created domain to still be Processing with no endpoint, got Processing=False Endpoint='127.0.0.1:40397'` (check_logs__opensearch_osdocstat_log_publishing_update_while_creating_rejected.py line 45). The endpoint string is a per-run address and not itself the requirement; the divergence is Processing=false and an Endpoint present on the first read after create, which leaves the ValidationException refusal unreachable.

## Steps to Reproduce
1. logs.CreateLogGroup(<group>) and logs.PutResourcePolicy granting es.amazonaws.com logs:PutLogEvents/logs:CreateLogStream on arn:aws:logs:<region>:<account>:log-group:<group>:* scoped to the domain ARN.
2. opensearch.CreateDomain(DomainName=<name>, EngineVersion="OpenSearch_2.11", ClusterConfig={t3.small.search, 1}, EBSOptions={gp3, 10 GiB}, AccessPolicies=<account root es:*>, LogPublishingOptions={"ES_APPLICATION_LOGS": {CloudWatchLogsLogGroupArn: <group arn>, Enabled: true}}).
3. Immediately call opensearch.DescribeDomain(DomainName=<name>) and read DomainStatus.Processing and DomainStatus.Endpoint.
4. Observe Processing=false and Endpoint already set, instead of Processing=true with no Endpoint.
5. Call opensearch.UpdateDomainConfig(DomainName=<name>, LogPublishingOptions={"INDEX_SLOW_LOGS": {CloudWatchLogsLogGroupArn: <group arn>, Enabled: true}}) in that window and observe it is not refused with 400 ValidationException "A change/update is in progress. Please wait for it to complete before requesting another change."
