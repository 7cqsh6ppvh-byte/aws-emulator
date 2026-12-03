Issue-Source: trace-sweep-divergence
Issue-Trace: service-quotas-catalog-list-aws-default-service-quotas-awscloudmap
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: service-quotas-catalog-list-aws-default-service-quotas-awscloudmap service-quotas-catalog-list-aws-default-service-quotas-cloudshell service-quotas-catalog-list-aws-default-service-quotas-scheduler service-quotas-catalog-list-aws-default-service-quotas-secretsmanager
Issue-Shape-Id: com.amazonaws.servicequotas#ServiceQuotasV20190624
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D95E8A57"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFB6CE78"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C2A56602"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-21ED5C4A"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-44A0C1A0"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-4F80D7BE"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E7A3E659"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-06876EE2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7823223D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7AA14F8F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7DA53705"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7E29BE3F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8D63BBB6"]
Issue-Commit: be8c4168790aa60222bf7cc81bb611c6cd9c5736

# service-quotas default-quota catalog group H: awscloudmap cloudshell scheduler secretsmanager rows and Descriptions omitted

> _Note: this issue was identified against the code base at commit `be8c4168790aa60222bf7cc81bb611c6cd9c5736`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAWSDefaultServiceQuotas

## Description
FOUR causes, all one fault family: for these four ServiceCodes the emulator's default-quota catalog is INCOMPLETE — it either omits whole ServiceQuota rows from $.Quotas, or emits the row with its Description member absent. Every step returns HTTP 200 and no error, so this is purely a body-fidelity defect in the ListAWSDefaultServiceQuotas catalog. This issue bundles 4 causes; all four must be closed before it is resolved.

Smithy (services/service-com-amazonaws-servicequotas-servicequotasv20190624): ListAWSDefaultServiceQuotas(ServiceCode required, @length 1..63, @pattern ^[a-zA-Z][a-zA-Z0-9-]{1,63}$) -> ListAWSDefaultServiceQuotasResponse{Quotas: ServiceQuotaListDefinition, NextToken}; paginated items=Quotas, pageSize=MaxResults; errors AccessDeniedException(403), IllegalArgumentException(400), InvalidPaginationTokenException(400), NoSuchResourceException(404), ServiceException(500), TooManyRequestsException(429). ServiceQuota members: ServiceCode, ServiceName, QuotaArn, QuotaCode, QuotaName, Value (double, range 0..10000000000), Unit, Adjustable (bool, default false), GlobalQuota (bool, default false), UsageMetric (MetricInfo), Period (QuotaPeriod{PeriodValue,PeriodUnit}), QuotaContext (QuotaContextInfo), Description (@length 0..350). The model does not enumerate the catalog contents, so the required ROWS and their published text are recorded behavior only: the values below are taken from the recorded 200 responses.

--- Cause 1 of 4: ServiceCode "awscloudmap" ---
AWS: the row for QuotaCode L-D95E8A57 carries Description 'The maximum number of service instances that you can register using the same namespace.'
Emulator: emits the L-D95E8A57 row with Description absent (got None); the other members of that row match.
Why: a client that renders or reasons over the quota catalog (console-style quota browsers, compliance tooling) sees a quota with no human-readable description for a member AWS always populates, and any code that reads Description without a null guard breaks on a response AWS never sends.
Fix: the per-ServiceCode default-quota catalog data in the service-quotas crate (the row for awscloudmap/L-D95E8A57 must carry its published Description) — not the serializer, which already emits Description for other rows.
Traces: service-quotas-catalog-list-aws-default-service-quotas-awscloudmap#task#1.

--- Cause 2 of 4: ServiceCode "cloudshell" ---
AWS: L-C2A56602 Description 'The maximum number of concurrent shells that you can run at the same time in this account in the current Region.'; L-AFB6CE78 Description 'The number of days that the data in the home directory will be retained after a shell was last accessed.'
Emulator: both rows come back with Description missing (got None).
Why: same as cause 1 — two of the handful of CloudShell quotas are undescribed, so a client cannot tell the concurrent-shell ceiling from the home-directory retention window by description, only by code.
Fix: the cloudshell entries of the default-quota catalog data in the service-quotas crate.
Traces: service-quotas-catalog-list-aws-default-service-quotas-cloudshell#task#1.

--- Cause 3 of 4: ServiceCode "scheduler" ---
AWS: the EventBridge Scheduler default quotas include four request-rate rows the emulator does not know at all: L-21ED5C4A QuotaName 'CreateScheduleGroup request rate' Value 10.0, L-4F80D7BE 'DeleteScheduleGroup request rate' Value 10.0, L-E7A3E659 'TagResource request rate' Value 1.0, L-44A0C1A0 'UntagResource request rate' Value 1.0 — each Adjustable true, GlobalQuota false, Unit 'None', ServiceName 'Amazon EventBridge Scheduler', QuotaArn of the form arn:aws:servicequotas:<region>::scheduler/<QuotaCode>.
Emulator: those four QuotaCodes are absent from $.Quotas entirely (got None for each row).
Why: a client that looks up its CreateScheduleGroup/TagResource request-rate ceiling by QuotaCode gets no row and must treat the quota as unknown or unlimited; a quota-inventory walk under-reports the service.
Fix: add the four missing rows to the scheduler entry of the default-quota catalog data in the service-quotas crate; the row-assembly step in the ListAWSDefaultServiceQuotas handler already emits complete rows for the codes it does hold.
Traces: service-quotas-catalog-list-aws-default-service-quotas-scheduler#task#1.

--- Cause 4 of 4: ServiceCode "secretsmanager" ---
AWS: the Secrets Manager default quotas include rows the emulator omits, among them L-7AA14F8F 'Resource-based policy length' Value 20480.0 Adjustable false Description 'The maximum number of characters in a resource-based permissions policy attached to a secret.'; L-06876EE2 'Staging labels attached across all versions of a secret' Value 20.0 Adjustable false; L-8D63BBB6 'Combined rate of PutSecretValue, RemoveRegionsFromReplication, ReplicateSecretToRegion, StopReplicationToReplica, UpdateSecret, and UpdateSecretVersionStage API requests' Value 50.0 with Period {PeriodUnit SECOND, PeriodValue 1}; L-7DA53705 the ListSecretVersionIds per-second row; the replay also reports L-7823223D and L-7E29BE3F missing.
Emulator: all six QuotaCodes are absent from $.Quotas (got None).
Why: Secrets Manager clients size their write/rotation call rate and their resource-policy document against exactly these codes; with the rows missing, a client cannot discover the 50 rps combined write ceiling or the 20480-character policy limit and will either self-throttle arbitrarily or submit a policy the real service rejects.
Fix: add the missing rows to the secretsmanager entry of the default-quota catalog data in the service-quotas crate, including the Period member for the rate-limited rows.
Traces: service-quotas-catalog-list-aws-default-service-quotas-secretsmanager#task#1.

FIX (all four causes): one repair in the per-ServiceCode default-quota catalog that backs ListAWSDefaultServiceQuotas in the service-quotas crate — the table must hold EVERY published (ServiceCode, QuotaCode) row and must carry each row's full member set (Description always, plus Period/UsageMetric where the quota is rate- or usage-scoped). No change is needed in the ListAWSDefaultServiceQuotas status or error path: all four steps already answer HTTP 200.

RELATED OPEN ISSUES (none owns these four fixture steps — the replay reports owned_by = [] for all four): 20261124T184940Z-service-quotas-default-quota-catalog-group-b-listawsdefaultservicequotas.md, 20261127T111841Z-service-quotas-default-quota-catalog-group-d-acm.md, 20261128T203019Z-service-quotas-default-quota-catalog-group-e-cognito.md, 20261129T040749Z-service-quotas-default-quota-catalog-residual-gaps-aoss.md, 20261130T225151Z-service-quotas-listawsdefaultservicequotas-returns-empty-quotas-for-codeguru-profiler-dataexchange.md, 20261201T050222Z-service-quotas-default-quota-catalog-group-f-dynamodb.md, 20261201T150258Z-service-quotas-default-quota-catalog-group-g-cassandra.md. They describe the same mechanism for OTHER ServiceCodes and do not cover awscloudmap, cloudshell, scheduler or secretsmanager.

## Evidence
All four steps: request ListAWSDefaultServiceQuotas{"ServiceCode": <code>}; expected HTTP 200, actual HTTP 200 (verdict: mismatch) — only the $.Quotas body diverges.

Cause 1 — fixture service-quotas-catalog-list-aws-default-service-quotas-awscloudmap, step task#1 (ServiceCode awscloudmap):
  $.Quotas[QuotaCode="L-D95E8A57"].Description: missing (expected 'The maximum number of service instances that you can register using the same namespace.', got None)

Cause 2 — fixture service-quotas-catalog-list-aws-default-service-quotas-cloudshell, step task#1 (ServiceCode cloudshell):
  $.Quotas[QuotaCode="L-C2A56602"].Description: missing (expected 'The maximum number of concurrent shells that you can run at the same time in this account in the current Region.', got None)
  $.Quotas[QuotaCode="L-AFB6CE78"].Description: missing (expected 'The number of days that the data in the home directory will be retained after a shell was last accessed.', got None)

Cause 3 — fixture service-quotas-catalog-list-aws-default-service-quotas-scheduler, step task#1 (ServiceCode scheduler), 4 QuotaCodes absent:
  $.Quotas[QuotaCode="L-21ED5C4A"]: missing (expected {'Adjustable': True, 'Description': 'Maximum CreateScheduleGroup requests per second. When you reach this quota, EventBridge Scheduler rejects requests for this operation for the remainder of the interval.', 'GlobalQuota': False, 'QuotaArn': 'arn:aws:servicequotas:us-west-2::scheduler/L-21ED5C4A', 'QuotaCode': 'L-21ED5C4A', 'QuotaName': 'CreateScheduleGroup request rate', 'ServiceCode': 'scheduler', 'ServiceName': 'Amazon EventBridge Scheduler', 'Unit': 'None', 'Value': 10.0}, got None)
  $.Quotas[QuotaCode="L-4F80D7BE"]: missing (expected the 'DeleteScheduleGroup request rate' row, Value 10.0, got None)
  $.Quotas[QuotaCode="L-E7A3E659"]: missing (expected the 'TagResource request rate' row, Value 1.0, got None)
  $.Quotas[QuotaCode="L-44A0C1A0"]: missing (expected the 'UntagResource request rate' row, Value 1.0, got None)

Cause 4 — fixture service-quotas-catalog-list-aws-default-service-quotas-secretsmanager, step task#1 (ServiceCode secretsmanager), 6 QuotaCodes absent (L-06876EE2, L-7823223D, L-7AA14F8F, L-7DA53705, L-7E29BE3F, L-8D63BBB6):
  $.Quotas[QuotaCode="L-7AA14F8F"]: missing (expected {'Adjustable': False, 'Description': 'The maximum number of characters in a resource-based permissions policy attached to a secret.', 'GlobalQuota': False, 'QuotaArn': 'arn:aws:servicequotas:us-west-2::secretsmanager/L-7AA14F8F', 'QuotaCode': 'L-7AA14F8F', 'QuotaName': 'Resource-based policy length', 'ServiceCode': 'secretsmanager', 'ServiceName': 'AWS Secrets Manager', 'Unit': 'None', 'Value': 20480.0}, got None)
  $.Quotas[QuotaCode="L-06876EE2"]: missing (expected 'Staging labels attached across all versions of a secret', Value 20.0, got None)
  $.Quotas[QuotaCode="L-8D63BBB6"]: missing (expected the combined PutSecretValue/RemoveRegionsFromReplication/ReplicateSecretToRegion/StopReplicationToReplica/UpdateSecret/UpdateSecretVersionStage rate row, Value 50.0, Period {'PeriodUnit': 'SECOND', 'PeriodValue': 1}, got None)
  $.Quotas[QuotaCode="L-7DA53705"]: missing (expected the ListSecretVersionIds per-second rate row, got None)

No host, port, request id, timestamp or generated id is relied on: every quoted value is published AWS default-quota reference data, and QuotaArn (the one region-shaped field) already matches for the rows that are present. Region in the quoted ARNs is the recording's region and is a template slot, not a requirement.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture service-quotas-catalog-list-aws-default-service-quotas-awscloudmap, step task#1 — POST ListAWSDefaultServiceQuotas with {"ServiceCode": "awscloudmap"} and check that the L-D95E8A57 row carries its Description.
3. Cause 2: replay fixture service-quotas-catalog-list-aws-default-service-quotas-cloudshell, step task#1 — {"ServiceCode": "cloudshell"}; check Description is present on L-C2A56602 and L-AFB6CE78.
4. Cause 3: replay fixture service-quotas-catalog-list-aws-default-service-quotas-scheduler, step task#1 — {"ServiceCode": "scheduler"}; check $.Quotas contains L-21ED5C4A, L-4F80D7BE, L-E7A3E659 and L-44A0C1A0 with their QuotaName/Value.
5. Cause 4: replay fixture service-quotas-catalog-list-aws-default-service-quotas-secretsmanager, step task#1 — {"ServiceCode": "secretsmanager"}; check $.Quotas contains L-7AA14F8F (20480.0), L-06876EE2 (20.0), L-8D63BBB6 (50.0, with Period), L-7DA53705, L-7823223D and L-7E29BE3F.
6. All four steps must come back with an empty divergence set; each already returns HTTP 200, so the assertion is on the Quotas body only, compared keyed by QuotaCode.
