Issue-Source: trace-sweep-divergence
Issue-Trace: logs-catalog-describe-configuration-templates
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: logs-catalog-describe-configuration-templates
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs|DescribeConfigurationTemplates|2xx->2xx|$.configurationTemplates[*]
Issue-Commit: 702d618c477bb977c4cb91f3f2903fbc9e9ff1dd

# logs: the seeded DescribeConfigurationTemplates catalog diverges from AWS across ten service filters

> _Note: this issue was identified against the code base at commit `702d618c477bb977c4cb91f3f2903fbc9e9ff1dd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeConfigurationTemplates

## Description
This issue bundles 10 net-new causes, all of them the SAME defect in the one component: the static configuration-template catalog that CloudWatch Logs' DescribeConfigurationTemplates serves. Every cause is a different `service` filter whose returned template set is not the set AWS publishes for that service — templates AWS returns are absent, extra emulator-authored templates take their place, and where a template's identity (service/logType/resourceType/deliveryDestinationType) does match, its `allowedFields`, `defaultDeliveryConfigValues.recordFields`, `allowedFieldDelimiters`, `allowedSuffixPathFields` or `s3TablesIntegration` content still differs. All 10 must be closed; each is listed with its own fixture and step, and the nine beyond the representative are named in trace_ids.

General statement of the defect, applying to every cause below —
AWS: DescribeConfigurationTemplates is a read of a service-published reference catalog. Smithy: DescribeConfigurationTemplates (input members `service` @length 1..255 @pattern ^[\w_-]*$, `logTypes`/`resourceTypes` @length 1..10, `deliveryDestinationTypes` @length 1..4, `limit` @range 1..50; output `configurationTemplates: ConfigurationTemplates`, paginated on nextToken/configurationTemplates). Smithy: shape ConfigurationTemplate members service, logType, resourceType, deliveryDestinationType, defaultDeliveryConfigValues, allowedFields, allowedOutputFormats, allowedActionForAllowVendedLogsDeliveryForResource, allowedFieldDelimiters, allowedSuffixPathFields, deliverySourceConfiguration, s3TablesIntegration. The model fixes the SHAPE only; the catalog CONTENT (which templates exist per service, and each one's allowed/default fields) is recorded behavior only, and the fixtures record AWS's content for each filter. Status 200 in every case.
Emulator: answers 200 with a catalog whose membership and per-template content are emulator-authored, so the response body diverges while the status does not.
Why: this catalog is exactly what a client reads to decide what it may send to CreateDelivery / UpdateDeliveryConfiguration — `allowedFields` bounds the legal `recordFields`, `allowedFieldDelimiters` the legal `fieldDelimiter`, `allowedSuffixPathFields` the legal S3 suffix path variables, and `allowedOutputFormats` the legal output format. A client that discovers capability from this catalog then builds requests AWS would refuse (or refuses, on its own, deliveries AWS would accept), and a client that enumerates destination types never sees the XRAY/TRACES capability at all because those templates are missing. Deliveries configured against the emulator's catalog are not portable to AWS.
Fix: the seeded configuration-template catalog behind the DescribeConfigurationTemplates handler in the CloudWatch Logs service (service-com-amazonaws-cloudwatchlogs-logs-20140328) — the catalog data itself, not the filter/pagination code, which selects correctly from a wrong table. No open issue covers DescribeConfigurationTemplates; the nearest neighbours are 20261128T021229Z-logs-skips-ten-request-validation-refusals-answering-200.md (which owns this operation's MISSING 400 'Service is required when logTypes is provided' refusal, a separate defect) and 20261204T201031Z-logs-delivery-reads-and-describequeries-return-the-wrong.md (delivery READ records, not the template catalog).

Cause 1 of 10 — service filter `aidevops`. Fixture logs-catalog-describe-configuration-templates, step task#5 of the trace set is not this one; this cause is fixture logs-catalog-describe-configuration-templates step task#1 (cluster also covers task#6, task#13, task#17, task#21, task#24). AWS returns 6 templates for this service, each carrying allowedActionForAllowVendedLogsDeliveryForResource 'aidevops:AllowVendedLogDeliveryForResource', allowedFieldDelimiters ['\t',' ',','], allowedSuffixPathFields ['accountid','region','resource_id','yyyy','MM','dd','HH'], and an allowedFields list in which resource_arn and event_timestamp are mandatory and the optional_* fields (optional_account_id, optional_agent_space_id, optional_level, optional_association_id, optional_status, optional_webhook_id, optional_mcp_endpoint_url, optional_service_type, optional_service_endpoint_url, optional_service_id, optional_request_id, optional_operation, optional_task_type, optional_task_id, optional_reference, optional_error_type, optional_error_message, optional_details) are not. Emulator: all six entries ($.configurationTemplates[0]..[5]) are reported `missing` — none of AWS's six templates is present in the answer.

Cause 2 of 10 — service filter `autoloop`. Fixture logs-catalog-describe-configuration-templates, step task#3 (cluster also covers task#22). AWS returns 21 templates. Emulator: $.configurationTemplates[0]..[20] all diverge. The ERROR_LOGS/subscription/S3 template is a good example of the within-template divergence: AWS's record carries allowedSuffixPathFields ['accountid','region','yyyy','MM','dd','HH'] and allowedFields in which every member (timestamp, resource_arn, event_timestamp, log_timestamp, transformer_arn, object_identifier, event_identifier, trace_identifier, log_message) is non-mandatory, where the emulator's record for the same identity carries a different member set/metadata.

Cause 3 of 10 — service filter `bedrock`. Fixture logs-catalog-describe-configuration-templates, step task#4. AWS's catalog for bedrock includes TRACES templates whose deliveryDestinationType is XRAY (e.g. resourceType 'agentic-retrieve-stream': allowedOutputFormats [], defaultDeliveryConfigValues.recordFields ['trace'], allowedFields timestamp/resourceArn optional and `trace` mandatory). Emulator: it serves no XRAY/TRACES template for bedrock at all — $.configurationTemplates[6]..[16] diverge, with an APPLICATION_LOGS/knowledge-base/S3 record standing where the XRAY template belongs, so the whole tail of the list is wrong.

Cause 4 of 10 — service filter `bedrock-agentcore`. Fixture logs-catalog-describe-configuration-templates, step task#5. AWS returns 48 templates; $.configurationTemplates[0]..[47] all diverge. AWS's workload-identity APPLICATION_LOGS/S3 template carries allowedSuffixPathFields ['accountid','region','workload_identity_id','yyyy','MM','dd','HH'] and a recordFields default of resource_arn, event_timestamp, request_id, operation_name, operation_type, start_time, end_time, duration_ms, account_id, request, response, trace_id, span_id, resource, attributes, timeUnixNano, severityNumber, severityText, body, traceId, spanId — the emulator's record for that identity orders/populates those members differently.

Cause 5 of 10 — service filter `ecs`. Fixture logs-catalog-describe-configuration-templates, step task#9 (cluster also covers task#12, task#15, task#16, task#23, task#25, task#28, task#29). AWS returns 3 templates; all three diverge. For ACTION_LOGS/cluster/S3, AWS's record carries allowedFieldDelimiters ['\t',' ',','] and defaultDeliveryConfigValues.fieldDelimiter '' alongside recordFields [resourceArn, actionSourceId, logLevel, eventTimestamp, detail]; the emulator's record for the same identity omits allowedFieldDelimiters and the default fieldDelimiter, so a caller cannot learn which delimiters the log type accepts.

Cause 6 of 10 — service filter `eks`. Fixture logs-catalog-describe-configuration-templates, step task#10. AWS returns 33 templates; $.configurationTemplates[3]..[32] diverge. For EKS_CAPABILITY_ARGOCD_COMMITSERVER_LOGS/argocd/S3, AWS's defaultDeliveryConfigValues.recordFields are [resource_arn, event_timestamp, stream, level, message, error, version, component, duration] with the matching allowedFields (resource_arn and event_timestamp mandatory); the emulator serves a controller-runtime field set instead (err, controller, controllerGroup, controllerKind, reconcileID, worker-count, attempt, delay, totalItems), which is not a field set AWS offers for this log type.

Cause 7 of 10 — service filter `elasticloadbalancing`. Fixture logs-catalog-describe-configuration-templates, step task#11 (cluster also covers task#20). AWS returns 12 templates; all 12 diverge. For ALB_CONNECTION_LOGS/loadbalancer/S3 AWS's record carries s3TablesIntegration {datasourceName 'aws_alb', datasourceType 'connection'}, a suffixPath default of '{region}/{yyyy}/{MM}/{dd}/' (no {HH} segment), and an allowedFields list in which all 15 connection-log columns (time, client_ip, client_port, listener_port, tls_protocol, tls_cipher, tls_handshake_latency, leaf_client_cert_subject, leaf_client_cert_validity, leaf_client_cert_serial_number, tls_verify_status, conn_trace_id, tls_keyexchange, elb, ip_address) are mandatory; the emulator's record differs, and the modeled s3TablesIntegration member is not populated as AWS populates it.

Cause 8 of 10 — service filter `events`. Fixture logs-catalog-describe-configuration-templates, step task#14. AWS's events catalog includes TRACES templates with deliveryDestinationType XRAY for resourceType 'event-busv2' (allowedOutputFormats [], recordFields ['trace'], `trace` mandatory). Emulator: $.configurationTemplates[6]..[8] and [15]..[17] diverge — no XRAY/TRACES template is served for events, an INFO_LOGS/subscriber/S3 record occupies the position instead, so an EventBridge client cannot discover that trace delivery to X-Ray exists.

Cause 9 of 10 — service filter `mediatailor`. Fixture logs-catalog-describe-configuration-templates, step task#18 (cluster also covers task#19, task#27). AWS returns 9 templates; $.configurationTemplates[0]..[8] all diverge. AWS's record for the ad-decision log type enumerates ~40 allowedFields (originId, eventTimestamp and awsAccountId among them, with eventTimestamp and awsAccountId mandatory, plus customerId, eventType, sessionType, requestId, eventDescription, sessionId, vodVastResponseTimeOffset, adsRequestUrl, adMarkers, segmentationUpid, segmentationTypeId, originalTargetUrl, updatedTargetUrl, rawAdsRequest/Index, rawAdsResponse/Index, avail, vastResponse, vastAd, vodCreativeOffsets, requestHeaders, beaconInfo, adBreakCorrelationId, prefetchScheduleName, eventId, functionId, executionTimeMs, functionType, status, errorType, error, additionalInfo, cause …); the emulator's templates for mediatailor are not these records.

Cause 10 of 10 — service filter `workmail`. Fixture logs-catalog-describe-configuration-templates, step task#30. AWS returns 15 templates; all 15 diverge. For ACCESS_CONTROL_LOGS/organization/S3, AWS's defaultDeliveryConfigValues.recordFields are [organization_arn, event_timestamp, request_id, user_id, impersonator_id, protocol, source_ip, user_agent, scope, rule_id, access_granted] — organization_id is an allowed field but NOT a default record field — and AWS marks organization_arn, event_timestamp, request_id, user_id, protocol, source_ip, scope and access_granted mandatory while organization_id, timestamp, impersonator_id, user_agent and rule_id are optional. The emulator inserts organization_id into the default recordFields and carries different mandatory flags, so a delivery created from the emulator's defaults writes a column AWS would not write.

## Evidence
All ten causes are 200 vs 200 body mismatches from fixture `logs-catalog-describe-configuration-templates` (replay verdict: mismatch; service logs; operation DescribeConfigurationTemplates; owned_by empty for all ten, i.e. no open issue carries their replay key).

Cause 1 — step task#1 (+task#6, task#13, task#17, task#21, task#24): expected/actual status 200/200; detail `$.configurationTemplates[0]: missing (expected {... 'allowedActionForAllowVendedLogsDeliveryForResource': 'aidevops:AllowVendedLogDeliveryForResource' ...}, got None)` through `$.configurationTemplates[5]`.
Cause 2 — step task#3 (+task#22): `$.configurationTemplates[0]..[20]` diverge; expected the 'autoloop' ERROR_LOGS/subscription/S3 record with allowedSuffixPathFields ['accountid','region','yyyy','MM','dd','HH'].
Cause 3 — step task#4: `$.configurationTemplates[6]: missing (expected {... 'deliveryDestinationType': 'XRAY', 'logType': 'TRACES', 'resourceType': 'agentic-retrieve-stream', 'allowedOutputFormats': [], 'defaultDeliveryConfigValues': {'recordFields': ['trace']} ...}, got {'service': 'bedrock', 'logType': 'APPLICATION_LOGS', 'resourceType': 'knowledge-base', 'deliveryDestinationType': 'S3', ...})`, through `[16]`.
Cause 4 — step task#5: `$.configurationTemplates[0]..[47]` diverge; expected the 'bedrock-agentcore' workload-identity APPLICATION_LOGS/S3 record with allowedSuffixPathFields ['accountid','region','workload_identity_id','yyyy','MM','dd','HH'].
Cause 5 — step task#9 (+task#12, task#15, task#16, task#23, task#25, task#28, task#29): `$.configurationTemplates[0]..[2]` diverge; expected ECS ACTION_LOGS/cluster record includes `'allowedFieldDelimiters': ['\t',' ',',']` and `'defaultDeliveryConfigValues': {... 'fieldDelimiter': '' ...}`, actual record omits both.
Cause 6 — step task#10: `$.configurationTemplates[3]..[32]` diverge; expected EKS argocd commit-server recordFields [resource_arn, event_timestamp, stream, level, message, error, version, component, duration], actual [resource_arn, event_timestamp, level, stream, message, err, error, controller, controllerGroup, controllerKind, reconcileID, worker-count, attempt, delay, totalItems].
Cause 7 — step task#11 (+task#20): `$.configurationTemplates[0]..[11]` diverge; expected ALB_CONNECTION_LOGS record carries `'s3TablesIntegration': {'datasourceName': 'aws_alb', 'datasourceType': 'connection'}` and suffixPath '{region}/{yyyy}/{MM}/{dd}/'.
Cause 8 — step task#14: `$.configurationTemplates[6]: missing (expected {... 'deliveryDestinationType': 'XRAY', 'logType': 'TRACES', 'resourceType': 'event-busv2', 'recordFields': ['trace'] ...}, got {'service': 'events', 'logType': 'INFO_LOGS', 'resourceType': 'subscriber', 'deliveryDestinationType': 'S3', ...})`, plus `[7]`, `[8]`, `[15]`, `[16]`, `[17]`.
Cause 9 — step task#18 (+task#19, task#27): `$.configurationTemplates[0]..[8]` diverge; expected the mediatailor record with allowedActionForAllowVendedLogsDeliveryForResource 'mediatailor:AllowVendedLogDeliveryForResource' and the ~40-member allowedFields list.
Cause 10 — step task#30: `$.configurationTemplates[0]..[14]` diverge; expected workmail ACCESS_CONTROL_LOGS recordFields [organization_arn, event_timestamp, request_id, user_id, impersonator_id, protocol, source_ip, user_agent, scope, rule_id, access_granted], actual inserts 'organization_id' after 'organization_arn' and flags organization_arn/allowedFields mandatory differently.

No per-run value is asserted here: the divergences are in catalog membership and in the fixed field/flag content of each template, not in any host, id, timestamp or request id.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus) — all ten causes come from fixture `logs-catalog-describe-configuration-templates`.
2. Or by hand, per cause, call CloudWatch Logs DescribeConfigurationTemplates with the service filter named in the cause and compare the whole `configurationTemplates` list against the recorded AWS answer:
   - Cause 1: service=aidevops (fixture step task#1)
   - Cause 2: service=autoloop (task#3)
   - Cause 3: service=bedrock (task#4)
   - Cause 4: service=bedrock-agentcore (task#5)
   - Cause 5: service=ecs (task#9)
   - Cause 6: service=eks (task#10)
   - Cause 7: service=elasticloadbalancing (task#11)
   - Cause 8: service=events (task#14)
   - Cause 9: service=mediatailor (task#18)
   - Cause 10: service=workmail (task#30)
3. Each returns 200, so compare bodies: check that every template AWS returns is present with the same service/logType/resourceType/deliveryDestinationType identity, and that for each one allowedFields (names AND mandatory flags), defaultDeliveryConfigValues.recordFields (and their order), fieldDelimiter, allowedFieldDelimiters, allowedOutputFormats, allowedSuffixPathFields and s3TablesIntegration match. Causes 3 and 8 additionally need the XRAY/TRACES templates to exist at all — filter deliveryDestinationTypes=[XRAY] for bedrock and events and confirm a non-empty result.
4. Re-replay fixture `logs-catalog-describe-configuration-templates` and confirm steps task#1, task#3, task#4, task#5, task#9, task#10, task#11, task#14, task#18 and task#30 (and every other step in their clusters) all pass before closing.

## Resolution (what was fixed, and the residue that was not)

Everything this report states about AWS's published content is now what the catalogue
(`src/state/vended_log_templates.rs`) publishes, stated as RULES over the whole catalogue rather
than as rows fitted to the cited filters:

* the delimiters a caller may choose between (`allowedFieldDelimiters`) and the delimiter a
  delivery that names none is given (`defaultDeliveryConfigValues.fieldDelimiter`, the empty one)
  are published for EVERY template whose destination receives a RECORD — a delimiter belongs to the
  delivery configuration such a destination accepts, not to any one rendering of the record — so a
  log type on offer in a single rendering publishes the same set as one on offer in all of them
  (cause 5, and every other json-only log type);
* the log type a sender vends AS TRACES publishes a template for the X-Ray trace destination
  beside the three that receive records, and what THAT delivery carries is the trace itself: one
  mandatory `trace` field around the two the trace is attributed by, delivered alone by default,
  with no rendering of a record and no delimiter on offer. A kind of resource whose logs are vended
  as traces ALONE publishes that one template (causes 3 and 8; it is also what makes the AgentCore
  slice the recorded 48 templates rather than 42);
* a log type's record is its SENDER's published data: the AutoLoop subscription publishes every
  field of its record as optional, an EKS CAPABILITY publishes the capability's own structured line
  rather than the cluster controller's reconciliation dimensions, the Application Load Balancer's
  connection log publishes the 15 columns of the published connection-log entry format, and the
  WorkMail access-control log allows the bare organization id without delivering it when a delivery
  names no record fields (causes 2, 6, 7 and 10);
* a sender publishes its own resource's log types before the log types of its capabilities (the EKS
  slice).

Residue, still diverging on replay (the key
`logs|DescribeConfigurationTemplates|2xx->2xx|$.configurationTemplates[*]`): recorded catalogue
content that neither the model, nor this report, nor the replay states — the replay withholds every
recorded value of a 200/200 body mismatch — so no row, field name or ordering was invented to reach
it:

* the ROW COUNTS the report gives without naming the rows: the AutoLoop slice's 21 templates (the
  report names one of its seven published log types), the Bedrock slice's 17 (it names one of the
  agentic trace resources), and the kinds of resource behind the DevOps Agent slice's six;
* the record schemas the report gives only a prefix, a count or an example of: the tail of the
  MediaTailor ad-insertion record and the records of its other two log types, the ELB access,
  health-check and NLB records, the AgentCore mandatory flags, and the EKS capability rows beyond
  the Argo CD commit-server one the report states.
