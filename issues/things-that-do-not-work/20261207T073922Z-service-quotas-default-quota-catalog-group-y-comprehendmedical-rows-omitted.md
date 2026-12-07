Issue-Source: trace-sweep-divergence
Issue-Trace: service-quotas-catalog-list-aws-default-service-quotas-comprehendmedical
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: service-quotas-catalog-list-aws-default-service-quotas-comprehendmedical
Issue-Shape-Id: com.amazonaws.servicequotas#ServiceQuotasV20190624
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-067D6AC2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0F270C16"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-144CE345"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2E4FECDB"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2FF7DD8B"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-362B6CD2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-534E8C6D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-5C7158CA"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-65E555CE"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-697FACA2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-6D2451A2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-74A11988"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7D0DECFE"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-861CEBF7"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-898A29B5"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9160F74C"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-92538F24"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-94FD3525"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A02E8922"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A599138D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A7A39B63"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A7AB2FD9"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-BC0855C2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C66FE385"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CA412BC4"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D2B25B86"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D3E9A826"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-DA25DEBE"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-DCCE7022"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E2695FEA"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E5CDCBCE"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-ECD06837"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F142A440"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-FA0DC70B"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-FFBD9DE3"]
Issue-Commit: ac709d6f6b335fd5403d49e782b719bb2ef80a30

# Default-quota catalog group Y: comprehendmedical rows omitted from ListAWSDefaultServiceQuotas

> _Note: this issue was identified against the code base at commit `ac709d6f6b335fd5403d49e782b719bb2ef80a30`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAWSDefaultServiceQuotas

## Description
ListAWSDefaultServiceQuotas returns HTTP 200 with a Quotas list that does not contain the default-quota rows AWS publishes for ServiceCode `comprehendmedical`. This is one cause; it is NOT covered by the already-open group issues, which enumerate other service codes (group X, id 20261207T010029Z-service-quotas-default-quota-catalog-group-x-cognito, covers `comprehend` — a different ServiceCode — not `comprehendmedical`; groups M/P/Q/S/T/U/V/W and the two residual-row issues name other codes entirely). The replay report marks this cluster as unowned (`owned_by: []`).

Cause 1 of 1: ListAWSDefaultServiceQuotas(ServiceCode="comprehendmedical") omits the service code's whole default-quota catalog.

AWS: Smithy (com.amazonaws.servicequotas#ServiceQuotasV20190624) — ListAWSDefaultServiceQuotas takes a required ServiceCode (@length 1..63, @pattern ^[a-zA-Z][a-zA-Z0-9-]{1,63}$) and returns ListAWSDefaultServiceQuotasResponse with `Quotas: ServiceQuotaListDefinition` plus `NextToken`; modeled errors are AccessDeniedException(403), IllegalArgumentException(400), InvalidPaginationTokenException(400), NoSuchResourceException(404), ServiceException(500), TooManyRequestsException(429). Each `ServiceQuota` member is modeled: ServiceCode, ServiceName, QuotaArn, QuotaCode (@length 1..128), QuotaName, Value (QuotaValue, @range 0..1e10), Unit, Adjustable (@default false), GlobalQuota (@default false), UsageMetric (MetricInfo), Period (QuotaPeriod), Description (@length 0..350). The per-ServiceCode CONTENT of the default catalog is not in the model, so for the row set itself this is recorded behavior only: the recording returns 200 and a Quotas list that holds one fully-populated ServiceQuota per quota code AWS defines for `comprehendmedical`, every row carrying ServiceCode="comprehendmedical", ServiceName="Amazon Comprehend Medical", QuotaArn of the documented form arn:aws:servicequotas:<region>::<serviceCode>/<quotaCode>, and the row's own QuotaCode, QuotaName, Description, Unit, Value, Adjustable and GlobalQuota (and Period/UsageMetric where that quota is rate-based).

Emulator: for the same request the emulator answers 200 but its Quotas list diverges on 35 quota codes. The replay reports them as `missing` — the expected row is absent from the response (`got None`) — for L-067D6AC2, L-0F270C16, L-144CE345, L-2E4FECDB, L-2FF7DD8B, L-362B6CD2, L-534E8C6D, L-5C7158CA, L-65E555CE, L-697FACA2, L-6D2451A2, L-74A11988, L-7D0DECFE, L-861CEBF7, L-898A29B5, L-9160F74C, L-92538F24, L-94FD3525, L-A02E8922, L-A599138D, L-A7A39B63, L-A7AB2FD9, L-BC0855C2, L-C66FE385, L-CA412BC4, L-D2B25B86, L-D3E9A826, L-DA25DEBE, L-DCCE7022, L-E2695FEA, L-E5CDCBCE, L-ECD06837, L-F142A440, L-FA0DC70B and L-FFBD9DE3. In other words the emulator has no default-quota catalog entries bound to ServiceCode `comprehendmedical` at all (or binds them under a different service code, e.g. the neighbouring `comprehend`), so the whole row set for this service code is unserved. Status, error code and error message do not diverge here: the status is 200 on both sides and no error is involved — the divergence is entirely in the response body.

Why: a client that enumerates a service's default quotas — the AWS console's Service Quotas pages, `aws service-quotas list-aws-default-service-quotas --service-code comprehendmedical`, quota-governance and capacity tooling, or anything that paginates Quotas to find a QuotaCode before calling GetAWSDefaultServiceQuota / RequestServiceQuotaIncrease — sees an EMPTY (or materially short) catalog for Comprehend Medical and concludes the service defines no adjustable quotas. Because the call succeeds with 200 rather than failing, the gap is silent: the client cannot distinguish "this service has no quotas" from "the catalog was not served", so it skips the quota entirely, reports no limit where a hard limit exists (e.g. the per-operation document-size and TPS limits), and any lookup of a specific QuotaCode from this set resolves to nothing instead of the modeled row. Downstream identity also breaks: nothing in the response ever carries QuotaArn arn:aws:servicequotas:<region>::comprehendmedical/<quotaCode>, so ARN-keyed joins against these quotas find no match.

Fix: the service-quotas default-quota catalog seed/state behind ListAWSDefaultServiceQuotas — the per-ServiceCode quota table the operation's handler reads and the row projection that fills each ServiceQuota (ServiceCode, ServiceName, QuotaArn, QuotaCode, QuotaName, Description, Unit, Value, Adjustable, GlobalQuota, and Period/UsageMetric for rate quotas). The `comprehendmedical` service code needs its full row set present and keyed under its own ServiceCode, not folded into or shadowed by `comprehend`. The same seed path is what the open group M/P/Q/S/T/U/V/W/X issues touch for their own service codes, so the fix is additive data plus correct per-code keying rather than a change to the handler's wire shape.

Traces: service-quotas-catalog-list-aws-default-service-quotas-comprehendmedical#task#1 (expected 200, actual 200, verdict mismatch, 35 diverging $.Quotas[QuotaCode=...] rows).

## Evidence
Fixture service-quotas-catalog-list-aws-default-service-quotas-comprehendmedical, step task#1, operation ListAWSDefaultServiceQuotas, verdict mismatch, expected_status 200, actual_status 200, owned_by [] (net-new), stub_path empty.

Divergence key: service=service-quotas|ListAWSDefaultServiceQuotas|status=200->200|keys=$.Quotas[QuotaCode="L-067D6AC2"],$.Quotas[QuotaCode="L-0F270C16"],$.Quotas[QuotaCode="L-144CE345"],$.Quotas[QuotaCode="L-2E4FECDB"],$.Quotas[QuotaCode="L-2FF7DD8B"],$.Quotas[QuotaCode="L-362B6CD2"],$.Quotas[QuotaCode="L-534E8C6D"],$.Quotas[QuotaCode="L-5C7158CA"],$.Quotas[QuotaCode="L-65E555CE"],$.Quotas[QuotaCode="L-697FACA2"],$.Quotas[QuotaCode="L-6D2451A2"],$.Quotas[QuotaCode="L-74A11988"],$.Quotas[QuotaCode="L-7D0DECFE"],$.Quotas[QuotaCode="L-861CEBF7"],$.Quotas[QuotaCode="L-898A29B5"],$.Quotas[QuotaCode="L-9160F74C"],$.Quotas[QuotaCode="L-92538F24"],$.Quotas[QuotaCode="L-94FD3525"],$.Quotas[QuotaCode="L-A02E8922"],$.Quotas[QuotaCode="L-A599138D"],$.Quotas[QuotaCode="L-A7A39B63"],$.Quotas[QuotaCode="L-A7AB2FD9"],$.Quotas[QuotaCode="L-BC0855C2"],$.Quotas[QuotaCode="L-C66FE385"],$.Quotas[QuotaCode="L-CA412BC4"],$.Quotas[QuotaCode="L-D2B25B86"],$.Quotas[QuotaCode="L-D3E9A826"],$.Quotas[QuotaCode="L-DA25DEBE"],$.Quotas[QuotaCode="L-DCCE7022"],$.Quotas[QuotaCode="L-E2695FEA"],$.Quotas[QuotaCode="L-E5CDCBCE"],$.Quotas[QuotaCode="L-ECD06837"],$.Quotas[QuotaCode="L-F142A440"],$.Quotas[QuotaCode="L-FA0DC70B"],$.Quotas[QuotaCode="L-FFBD9DE3"]

Representative diffs reported by the replay (expected -> actual):
- $.Quotas[QuotaCode="L-534E8C6D"]: missing. Expected a ServiceQuota row {Adjustable: false, Description: "The maximum document size (UTF-8 characters) for the DetectEntities-v2 operation.", GlobalQuota: false, QuotaArn: "arn:aws:servicequotas:us-west-2::comprehendmedical/L-534E8C6D", QuotaCode: "L-534E8C6D", QuotaName: "Maximum document size (UTF-8 characters) for the DetectEntities-v2 operation", ServiceCode: "comprehendmedical", ServiceName: "Amazon Comprehend Medical", Unit: "Kilobytes", Value: 20.0}; got None.
- $.Quotas[QuotaCode="L-74A11988"]: missing. Expected {Adjustable: false, Description: "Ontology (ICD10, RxNNorm, SNOMEDCT) Linking maximum batch job size (sum total for all the files submitted in a batch job).", GlobalQuota: false, QuotaArn: "arn:aws:servicequotas:us-west-2::comprehendmedical/L-74A11988", QuotaCode: "L-74A11988", QuotaName: same text as Description, ServiceCode: "comprehendmedical", ServiceName: "Amazon Comprehend Medical", Unit: "Gigabytes", Value: 1.0}; got None.
- $.Quotas[QuotaCode="L-144CE345"]: missing. Expected {Adjustable: false, Description: "The maximum transactions per second (TPS) for the InferRxNorm operation.", GlobalQuota: false, QuotaArn: "arn:aws:servicequotas:us-west-2::comprehendmedical/L-144CE345", QuotaCode: "L-144CE345", QuotaName: "Transactions per second (TPS) for the InferRxNorm operation", ServiceCode: "comprehendmedical", ServiceName: "Amazon Comprehend Medical", Unit: "None", Value: 40.0}; got None.
- $.Quotas[QuotaCode="L-7D0DECFE"]: missing. Expected the "Maximum document size (UTF-8 characters) for the InferRxNorm operation" row; got None.
- ... 31 further QuotaCodes in the key list above, all reported the same way.

Note on values: the region segment of QuotaArn (us-west-2 in this recording) and the concrete numeric Value/Unit of each row come from the recording and the request's region; the REQUIREMENT is that a row exists for every QuotaCode AWS defines for ServiceCode comprehendmedical, keyed under ServiceCode "comprehendmedical" with ServiceName "Amazon Comprehend Medical", and that its QuotaArn follows arn:aws:servicequotas:<region>::comprehendmedical/<quotaCode>. No HTTP status or error-code divergence is claimed: both sides answered 200.

## Steps to Reproduce
1. Boot the emulator from this checkout (the data listener answered /__admin/health 200 during replay).
2. Call ListAWSDefaultServiceQuotas with ServiceCode="comprehendmedical" (AWS JSON 1.1, target ServiceQuotasV20190624.ListAWSDefaultServiceQuotas; equivalently `aws service-quotas list-aws-default-service-quotas --service-code comprehendmedical`), paginating with NextToken/MaxResults until NextToken is absent so the whole catalog is collected.
3. Index the collected Quotas list by QuotaCode and look for L-534E8C6D, L-74A11988, L-144CE345, L-7D0DECFE and the other 31 codes listed in the divergence key.
4. Observe the response is 200 but those rows are absent entirely, so no row carries ServiceCode "comprehendmedical" / ServiceName "Amazon Comprehend Medical" for them.
5. Equivalently, replay the wire corpus and inspect fixture service-quotas-catalog-list-aws-default-service-quotas-comprehendmedical step task#1: it reports verdict mismatch with 35 `$.Quotas[QuotaCode=...]: missing` diffs.
