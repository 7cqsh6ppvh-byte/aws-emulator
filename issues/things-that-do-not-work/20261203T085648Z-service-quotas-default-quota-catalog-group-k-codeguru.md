Issue-Source: trace-sweep-divergence
Issue-Trace: service-quotas-catalog-list-aws-default-service-quotas-codeguru-reviewer
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: service-quotas-catalog-list-aws-default-service-quotas-codeguru-reviewer service-quotas-catalog-list-aws-default-service-quotas-ec2fastlaunch service-quotas-catalog-list-aws-default-service-quotas-elastic-inference service-quotas-catalog-list-aws-default-service-quotas-emr-serverless service-quotas-catalog-list-aws-default-service-quotas-inspector2 service-quotas-catalog-list-aws-default-service-quotas-license-manager-linux-subscriptions service-quotas-catalog-list-aws-default-service-quotas-opensearch service-quotas-catalog-list-aws-default-service-quotas-pcs service-quotas-catalog-list-aws-default-service-quotas-private-networks service-quotas-catalog-list-aws-default-service-quotas-resource-groups service-quotas-catalog-list-aws-default-service-quotas-thinclient service-quotas-catalog-list-aws-default-service-quotas-timestream-influxdb service-quotas-catalog-list-aws-default-service-quotas-docdb-elastic service-quotas-catalog-list-aws-default-service-quotas-payment-cryptography service-quotas-catalog-list-aws-default-service-quotas-qbusiness service-quotas-catalog-list-aws-default-service-quotas-route53-recovery-control-config service-quotas-catalog-list-aws-default-service-quotas-schemas service-quotas-catalog-list-aws-default-service-quotas-ssm-guiconnect service-quotas-catalog-list-aws-default-service-quotas-eks-mcp service-quotas-catalog-list-aws-default-service-quotas-evs service-quotas-catalog-list-aws-default-service-quotas-outposts service-quotas-catalog-list-aws-default-service-quotas-rbin service-quotas-catalog-list-aws-default-service-quotas-resource-explorer-2 service-quotas-catalog-list-aws-default-service-quotas-rum service-quotas-catalog-list-aws-default-service-quotas-s3-outposts service-quotas-catalog-list-aws-default-service-quotas-s3files service-quotas-catalog-list-aws-default-service-quotas-shield service-quotas-catalog-list-aws-default-service-quotas-sms service-quotas-catalog-list-aws-default-service-quotas-snowball service-quotas-catalog-list-aws-default-service-quotas-vmimportexport service-quotas-catalog-list-aws-default-service-quotas-workspaces-instances service-quotas-catalog-list-aws-default-service-quotas-elemental-inference service-quotas-catalog-list-aws-default-service-quotas-emr-containers service-quotas-catalog-list-aws-default-service-quotas-entityresolution service-quotas-catalog-list-aws-default-service-quotas-lex service-quotas-catalog-list-aws-default-service-quotas-neptune service-quotas-catalog-list-aws-default-service-quotas-rtbfabric service-quotas-catalog-list-aws-default-service-quotas-social-messaging service-quotas-catalog-list-aws-default-service-quotas-supportauthz service-quotas-catalog-list-aws-default-service-quotas-evidently service-quotas-catalog-list-aws-default-service-quotas-voiceid service-quotas-catalog-list-aws-default-service-quotas-fargate service-quotas-catalog-list-aws-default-service-quotas-kendra-ranking service-quotas-catalog-list-aws-default-service-quotas-m2 service-quotas-catalog-list-aws-default-service-quotas-networkinsights service-quotas-catalog-list-aws-default-service-quotas-frauddetector service-quotas-catalog-list-aws-default-service-quotas-mediatailor service-quotas-catalog-list-aws-default-service-quotas-mgn service-quotas-catalog-list-aws-default-service-quotas-signer service-quotas-catalog-list-aws-default-service-quotas-gameliftstreams
Issue-Shape-Id: com.amazonaws.servicequotas#ServiceQuotasV20190624
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[*]
Issue-Commit: 5df89a88648f250c32f3668f018002a02638e56f

# service-quotas default-quota catalog group K: codeguru-reviewer docdb-elastic eks-mcp elemental-inference emr-containers entityresolution evidently fargate frauddetector gameliftstreams return no rows

> _Note: this issue was identified against the code base at commit `5df89a88648f250c32f3668f018002a02638e56f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAWSDefaultServiceQuotas

## Description
TEN causes, one fault family: for these ten ServiceCodes the emulator's ListAWSDefaultServiceQuotas default-quota catalog holds NO rows at all. The emulator answers HTTP 200 with an empty (or absent) $.Quotas list where AWS returns the service's full published default-quota set, so every element from $.Quotas[0] onward is reported missing. This issue bundles 10 causes; ALL TEN must be closed before it is resolved. Four of the ten clusters additionally cover further ServiceCodes that diverge identically and are closed by the same catalog data (listed per cause).

Smithy (services/service-com-amazonaws-servicequotas-servicequotasv20190624/smithy-model/com-amazonaws-servicequotas-servicequotasv20190624.json): ListAWSDefaultServiceQuotas(ServiceCode required @length 1..63 @pattern ^[a-zA-Z][a-zA-Z0-9-]{1,63}$, NextToken, MaxResults @range 1..100) -> ListAWSDefaultServiceQuotasResponse{Quotas: ServiceQuotaListDefinition, NextToken}; paginated items=Quotas pageSize=MaxResults; errors AccessDeniedException(403), IllegalArgumentException(400), InvalidPaginationTokenException(400), NoSuchResourceException(404), ServiceException(500), TooManyRequestsException(429). ServiceQuota members: ServiceCode, ServiceName, QuotaArn, QuotaCode, QuotaName, Value (double @range 0..10000000000), Unit, Adjustable (bool default false), GlobalQuota (bool default false), UsageMetric, Period, QuotaContext, Description (@length 0..350). The model does NOT enumerate catalog contents, so the required rows are recorded behavior only: every value quoted below comes from the recorded HTTP 200 response.

AWS behavior (shared by all ten causes): for a ServiceCode that Service Quotas publishes, ListAWSDefaultServiceQuotas returns a non-empty Quotas list containing one ServiceQuota per published default quota, each with its ServiceCode, ServiceName, QuotaArn (arn:aws:servicequotas:<region>::<ServiceCode>/<QuotaCode>), QuotaCode, QuotaName, Value, Unit, Adjustable, GlobalQuota and Description, plus Period/UsageMetric where the quota is rate- or usage-scoped. An unknown ServiceCode is the only case that yields no rows, and AWS signals that with NoSuchResourceException (HTTP 404) — not with an empty 200.
Emulator behavior (shared): HTTP 200 with no rows for the ServiceCode, so every expected index is reported 'missing ... got None'.
Why (shared): a client walking the quota catalog concludes the service publishes no quotas, so quota-aware sizing, pre-flight limit checks and quota-increase workflows silently skip the service; the emulator's 200-with-nothing is a response AWS never produces for a published ServiceCode.
Fix (shared): add the per-ServiceCode row sets to the default-quota catalog data that backs ListAWSDefaultServiceQuotas in the service-quotas crate. The row-assembly and serialization path already emits complete rows for the ServiceCodes it does hold, so no handler, status or error-path change is required.

--- Cause 1 of 10: ServiceCode "codeguru-reviewer" (fixture service-quotas-catalog-list-aws-default-service-quotas-codeguru-reviewer, step task#1) ---
AWS: at least the row L-F5129FC6 QuotaName 'Allowed Code Reviews' Value 5000.0 Adjustable true GlobalQuota false Unit 'None' ServiceName 'Amazon CodeGuru Reviewer' Description 'The maximum number of code reviews per account per month in the current region.'
Emulator: $.Quotas[0] missing (got None) — no rows at all.
Traces: service-quotas-catalog-list-aws-default-service-quotas-codeguru-reviewer#task#1. This cluster also covers the identically-empty ServiceCodes ec2fastlaunch, elastic-inference, emr-serverless, inspector2, license-manager-linux-subscriptions, opensearch, pcs, private-networks, resource-groups, thinclient and timestream-influxdb (12 further fixtures), all closed by the same catalog data.

--- Cause 2 of 10: ServiceCode "docdb-elastic" (fixture service-quotas-catalog-list-aws-default-service-quotas-docdb-elastic, step task#1) ---
AWS: five rows — L-00CE4D32 'Manual cluster snapshots' 20.0 Adjustable true; L-B3699347 'Elastic clusters' 20.0 Adjustable true; L-BA054AA8 'Elastic clusters vCPU limit' 1024.0 Adjustable true; L-5CF76496 'Shards per elastic cluster' 32.0 Adjustable false; L-A5B61A35 'Tags per resource' 50.0 Adjustable false (ServiceName 'Amazon DocumentDB Elastic Clusters').
Emulator: $.Quotas[0..4] all missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-docdb-elastic#task#1. This cluster also covers payment-cryptography, qbusiness, route53-recovery-control-config, schemas and ssm-guiconnect (5 further fixtures).

--- Cause 3 of 10: ServiceCode "eks-mcp" (fixture service-quotas-catalog-list-aws-default-service-quotas-eks-mcp, step task#1) ---
AWS: two rows — L-87AD797A 'Rate of EKS MCP requests' Value 2.0 Adjustable false; L-C59CF311 'Burst rate of EKS MCP requests' Value 10.0 Adjustable false (ServiceName 'Amazon EKS MCP').
Emulator: $.Quotas[0] and $.Quotas[1] missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-eks-mcp#task#1. This cluster also covers evs, outposts, rbin, resource-explorer-2, rum, s3-outposts, s3files, shield, sms, snowball, vmimportexport and workspaces-instances (12 further fixtures).

--- Cause 4 of 10: ServiceCode "elemental-inference" (fixture service-quotas-catalog-list-aws-default-service-quotas-elemental-inference, step task#1) ---
AWS: 23 rows (indices 0..22), including L-108A9B78 'Request rate for CreateFeed, in a burst' 30.0 Unit 'Count'; L-6FCCF60B 'Total dictionaries per account' 10.0 Adjustable true Unit 'Count'; L-311DEE9A 'Request rate for PutMedia, in a burst' 5.0; L-F477E895 'Request rate for DeleteFeed, in a burst' 30.0 (ServiceName 'AWS Elemental Inference').
Emulator: all 23 indices missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-elemental-inference#task#1.

--- Cause 5 of 10: ServiceCode "emr-containers" (fixture service-quotas-catalog-list-aws-default-service-quotas-emr-containers, step task#1) ---
AWS: 42 rows (indices 0..41), including L-A95AA2BC 'DeleteVirtualCluster API throttle rate quota' 1.0; L-752AC3ED 'CancelJobRun API throttle burst quota' 25.0 with UsageMetric {AWS/Usage, CallCount, Sum, dimensions Resource 'CancelJobRun', Service 'EMR Containers', Type 'API'}; L-6DDC2BC3 'DescribeSecurityConfiguration API throttle burst quota' 25.0 with the matching UsageMetric (ServiceName 'Amazon EMR on EKS').
Emulator: all 42 indices missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-emr-containers#task#1.

--- Cause 6 of 10: ServiceCode "entityresolution" (fixture service-quotas-catalog-list-aws-default-service-quotas-entityresolution, step task#1) ---
AWS: 13 rows (indices 0..12), including L-6FC8FD6D 'Concurrent matching jobs' 1.0 Adjustable false; L-0A2F654F 'Concurrent ID mapping jobs' 1.0 Adjustable false; L-00E43259 'Schema mappings' 50.0 Adjustable true; L-C5007B10 'Records per rule-based matching workflow' 100000000.0 Adjustable true (ServiceName 'AWS Entity Resolution').
Emulator: all 13 indices missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-entityresolution#task#1. This cluster also covers lex, neptune, rtbfabric, social-messaging and supportauthz (5 further fixtures).

--- Cause 7 of 10: ServiceCode "evidently" (fixture service-quotas-catalog-list-aws-default-service-quotas-evidently, step task#1) ---
AWS: 9 rows (indices 0..8), including L-2992F357 'Rate of PostProjectEvents requests' 1000.0; L-63083ACB 'Total launches per project' 500.0; L-E477E349 'Total experiments per project' 500.0; L-B63A538F 'Projects per AWS account' 50.0; L-DA4D659A the running-launches-per-project row (ServiceName 'Amazon CloudWatch Evidently').
Emulator: all 9 indices missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-evidently#task#1. This cluster also covers voiceid (1 further fixture).

--- Cause 8 of 10: ServiceCode "fargate" (fixture service-quotas-catalog-list-aws-default-service-quotas-fargate, step task#1) ---
AWS: 6 rows (indices 0..5), including L-FAA52651 'Fargate Spot Sustained Launch Rate' 20.0; L-6BAD92DD 'Fargate On-Demand Burst Launch Rate' 100.0; L-F6E37E82 'Fargate Spot Burst Launch Rate' 100.0; L-551A4E9D the on-demand sustained launch-rate row (all Adjustable true, ServiceName 'AWS Fargate').
Emulator: all 6 indices missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-fargate#task#1. This cluster also covers kendra-ranking, m2 and networkinsights (3 further fixtures).

--- Cause 9 of 10: ServiceCode "frauddetector" (fixture service-quotas-catalog-list-aws-default-service-quotas-frauddetector, step task#1) ---
AWS: 19 rows (indices 0..18), including L-A8E1A12A 'Outcomes per account' 5000.0; L-EB925C6F 'Detectors per account' 100.0; L-17F80A78 'Versions per model' 200.0; L-4CB84A5D 'Rules per account' 5000.0; L-9729D5BB 'Total concurrent training jobs' 3.0 (all Adjustable false, ServiceName 'Amazon Fraud Detector').
Emulator: all 19 indices missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-frauddetector#task#1. This cluster also covers mediatailor, mgn and signer (3 further fixtures).

--- Cause 10 of 10: ServiceCode "gameliftstreams" (fixture service-quotas-catalog-list-aws-default-service-quotas-gameliftstreams, step task#1) ---
AWS: 46 rows (indices 0..45) — the per-location GPU capacity quotas, e.g. L-71AE9182 'Gen6n GPUs, ap-south-1' Value 0.0 Adjustable true with Period {MINUTE, 5} and UsageMetric {AWS/Usage, ResourceCount, Maximum, dimensions Resource 'Gen6nGPU-AP-South-1', Service 'GameLift Streams', Type 'Resource'}; L-9DE2CD9C 'Gen5n GPUs, eu-west-1' Value 0.0 with the matching Period/UsageMetric (ServiceName 'Amazon GameLift Streams').
Emulator: all 46 indices missing (got None).
Traces: service-quotas-catalog-list-aws-default-service-quotas-gameliftstreams#task#1.

RELATED OPEN ISSUES (none owns these ten fixture steps — the replay reports owned_by = [] for all ten): 20261124T184940Z-service-quotas-default-quota-catalog-group-b-listawsdefaultservicequotas.md, 20261127T111841Z-service-quotas-default-quota-catalog-group-d-acm.md, 20261128T203019Z-service-quotas-default-quota-catalog-group-e-cognito.md, 20261201T050222Z-service-quotas-default-quota-catalog-group-f-dynamodb.md, 20261201T150258Z-service-quotas-default-quota-catalog-group-g-cassandra.md, 20261201T195858Z-service-quotas-default-quota-catalog-group-h-awscloudmap.md, 20261201T195858Z-service-quotas-default-quota-catalog-group-i-sns.md, 20261202T205611Z-service-quotas-listawsdefaultservicequotas-omits-published-rows-for-aoss.md. They describe the same mechanism for OTHER ServiceCodes and cover none of the ten here.

## Evidence
All ten steps: request ListAWSDefaultServiceQuotas{"ServiceCode": <code>}; expected HTTP 200, actual HTTP 200 (verdict: mismatch) — the status matches and only $.Quotas diverges. Divergence key family: service=service-quotas|ListAWSDefaultServiceQuotas|status=200->200|keys=$.Quotas[0],$.Quotas[1],...

Cause 1 — fixture ...-codeguru-reviewer, step task#1 (affected_count 13):
  $.Quotas[0]: missing (expected {'Adjustable': True, 'Description': 'The maximum number of code reviews per account per month in the current region.', 'GlobalQuota': False, 'QuotaArn': 'arn:aws:servicequotas:us-west-2::codeguru-reviewer/L-F5129FC6', 'QuotaCode': 'L-F5129FC6', 'QuotaName': 'Allowed Code Reviews', 'ServiceCode': 'codeguru-reviewer', 'ServiceName': 'Amazon CodeGuru Reviewer', 'Unit': 'None', 'Value': 5000.0}, got None)

Cause 2 — fixture ...-docdb-elastic, step task#1 (affected_count 6), keys $.Quotas[0..4]:
  $.Quotas[0]: missing (expected L-00CE4D32 'Manual cluster snapshots' Value 20.0, got None)
  $.Quotas[1]: missing (expected L-B3699347 'Elastic clusters' Value 20.0, got None)
  $.Quotas[2]: missing (expected L-BA054AA8 'Elastic clusters vCPU limit' Value 1024.0, got None)
  $.Quotas[3]: missing (expected L-5CF76496 'Shards per elastic cluster' Value 32.0, got None)
  $.Quotas[4]: missing (expected L-A5B61A35 'Tags per resource' Value 50.0, got None)

Cause 3 — fixture ...-eks-mcp, step task#1 (affected_count 13), keys $.Quotas[0],$.Quotas[1]:
  $.Quotas[0]: missing (expected L-87AD797A 'Rate of EKS MCP requests' Value 2.0, got None)
  $.Quotas[1]: missing (expected L-C59CF311 'Burst rate of EKS MCP requests' Value 10.0, got None)

Cause 4 — fixture ...-elemental-inference, step task#1, keys $.Quotas[0]..$.Quotas[22] (23 rows), e.g.:
  $.Quotas[0]: missing (expected L-108A9B78 'Request rate for CreateFeed, in a burst' Value 30.0 Unit 'Count', got None)
  $.Quotas[1]: missing (expected L-6FCCF60B 'Total dictionaries per account' Value 10.0, got None)

Cause 5 — fixture ...-emr-containers, step task#1, keys $.Quotas[0]..$.Quotas[41] (42 rows), e.g.:
  $.Quotas[0]: missing (expected L-A95AA2BC 'DeleteVirtualCluster API throttle rate quota' Value 1.0, got None)
  $.Quotas[1]: missing (expected L-752AC3ED 'CancelJobRun API throttle burst quota' Value 25.0 with UsageMetric CallCount/AWS/Usage, got None)

Cause 6 — fixture ...-entityresolution, step task#1 (affected_count 6), keys $.Quotas[0]..$.Quotas[12] (13 rows), e.g.:
  $.Quotas[0]: missing (expected L-6FC8FD6D 'Concurrent matching jobs' Value 1.0, got None)
  $.Quotas[3]: missing (expected L-C5007B10 'Records per rule-based matching workflow' Value 100000000.0, got None)

Cause 7 — fixture ...-evidently, step task#1 (affected_count 2), keys $.Quotas[0]..$.Quotas[8] (9 rows), e.g.:
  $.Quotas[0]: missing (expected L-2992F357 'Rate of PostProjectEvents requests' Value 1000.0, got None)
  $.Quotas[3]: missing (expected L-B63A538F 'Projects per AWS account' Value 50.0, got None)

Cause 8 — fixture ...-fargate, step task#1 (affected_count 4), keys $.Quotas[0]..$.Quotas[5] (6 rows), e.g.:
  $.Quotas[0]: missing (expected L-FAA52651 'Fargate Spot Sustained Launch Rate' Value 20.0, got None)
  $.Quotas[1]: missing (expected L-6BAD92DD 'Fargate On-Demand Burst Launch Rate' Value 100.0, got None)

Cause 9 — fixture ...-frauddetector, step task#1 (affected_count 4), keys $.Quotas[0]..$.Quotas[18] (19 rows), e.g.:
  $.Quotas[0]: missing (expected L-A8E1A12A 'Outcomes per account' Value 5000.0, got None)
  $.Quotas[4]: missing (expected L-9729D5BB 'Total concurrent training jobs' Value 3.0, got None)

Cause 10 — fixture ...-gameliftstreams, step task#1, keys $.Quotas[0]..$.Quotas[45] (46 rows), e.g.:
  $.Quotas[0]: missing (expected L-71AE9182 'Gen6n GPUs, ap-south-1' Value 0.0 with Period {'PeriodUnit': 'MINUTE', 'PeriodValue': 5} and UsageMetric {'MetricDimensions': {'Class': 'None', 'Resource': 'Gen6nGPU-AP-South-1', 'Service': 'GameLift Streams', 'Type': 'Resource'}, 'MetricName': 'ResourceCount', 'MetricNamespace': 'AWS/Usage', 'MetricStatisticRecommendation': 'Maximum'}, got None)

No host, port, request id, timestamp or generated id is relied on: every quoted value is published AWS default-quota reference data, and the region inside the quoted QuotaArns is a template slot.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture service-quotas-catalog-list-aws-default-service-quotas-codeguru-reviewer, step task#1 — POST ListAWSDefaultServiceQuotas {"ServiceCode": "codeguru-reviewer"}; assert $.Quotas is non-empty and contains L-F5129FC6 (Value 5000.0). Re-replay the 12 sibling fixtures in the same cluster (ec2fastlaunch, elastic-inference, emr-serverless, inspector2, license-manager-linux-subscriptions, opensearch, pcs, private-networks, resource-groups, thinclient, timestream-influxdb).
3. Cause 2: fixture ...-docdb-elastic, step task#1 — {"ServiceCode": "docdb-elastic"}; assert the 5 rows L-00CE4D32, L-B3699347, L-BA054AA8, L-5CF76496, L-A5B61A35 are present. Siblings: payment-cryptography, qbusiness, route53-recovery-control-config, schemas, ssm-guiconnect.
4. Cause 3: fixture ...-eks-mcp, step task#1 — {"ServiceCode": "eks-mcp"}; assert L-87AD797A and L-C59CF311 present. Siblings: evs, outposts, rbin, resource-explorer-2, rum, s3-outposts, s3files, shield, sms, snowball, vmimportexport, workspaces-instances.
5. Cause 4: fixture ...-elemental-inference, step task#1 — {"ServiceCode": "elemental-inference"}; assert 23 rows are returned.
6. Cause 5: fixture ...-emr-containers, step task#1 — {"ServiceCode": "emr-containers"}; assert 42 rows are returned, with UsageMetric populated on the API-throttle rows.
7. Cause 6: fixture ...-entityresolution, step task#1 — {"ServiceCode": "entityresolution"}; assert 13 rows. Siblings: lex, neptune, rtbfabric, social-messaging, supportauthz.
8. Cause 7: fixture ...-evidently, step task#1 — {"ServiceCode": "evidently"}; assert 9 rows. Sibling: voiceid.
9. Cause 8: fixture ...-fargate, step task#1 — {"ServiceCode": "fargate"}; assert 6 rows. Siblings: kendra-ranking, m2, networkinsights.
10. Cause 9: fixture ...-frauddetector, step task#1 — {"ServiceCode": "frauddetector"}; assert 19 rows. Siblings: mediatailor, mgn, signer.
11. Cause 10: fixture ...-gameliftstreams, step task#1 — {"ServiceCode": "gameliftstreams"}; assert 46 rows, each per-location GPU row carrying Period and UsageMetric.
12. All ten steps must come back with an empty divergence set; each already returns HTTP 200, so the assertion is on the $.Quotas body only.
