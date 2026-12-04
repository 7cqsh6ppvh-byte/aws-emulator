Issue-Source: trace-sweep-divergence
Issue-Trace: logs-create-delivery-record-field-length-bounds
Issue-Step: task#9
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: logs-create-delivery-record-field-length-bounds logs-create-delivery-suffix-path-length-bounds logs-create-delivery-tag-value-pattern logs-delivery-tag-value-length-bound logsqlang-describe-queries-query-language-filter
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs|GetDelivery|2xx->2xx|$.delivery.recordFields[*]
Issue-Key: logs|GetDelivery|2xx->2xx|$.delivery.s3DeliveryConfiguration.suffixPath
Issue-Key: logs|DescribeQueries|2xx->2xx|$.queries[*].queryLanguage
Issue-Commit: d2984a87a201b7836aef6ce7dde001992451cf52

# logs delivery reads and DescribeQueries return the wrong stored record set, suffix path and query language

> _Note: this issue was identified against the code base at commit `d2984a87a201b7836aef6ce7dde001992451cf52`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDelivery

## Description
FOUR net-new causes (Cause 1 of 4 .. Cause 4 of 4): all four are HTTP 200 responses whose BODY diverges — the emulator persists and projects a delivery's record-field set and S3 suffix path differently from CloudWatch Logs, and projects a query's language as a constant. A fixer must close all four; each has its own fixture and step listed under its Traces line.

=== Cause 1 of 4: a delivery retains a record-field name CloudWatch Logs does not store (fixture logs-create-delivery-record-field-length-bounds, step task#9) ===
AWS: Smithy: CreateDelivery.recordFields targets RecordFields (list, @length min 0 max 128); Delivery.recordFields is the same shape, and GetDelivery returns the stored Delivery. The model declares no per-element constraint and no allowed value set, so this is recorded behavior only: after a CreateDelivery whose recordFields include a long field name that is not one of the delivery's configuration-template allowedFields, the recording's GetDelivery answers 200 with a recordFields list that does NOT contain that name — every other element matches position-for-position, and the retained list is shorter than the list submitted. Hypothesis: CloudWatch Logs reconciles the submitted recordFields against the allowedFields of the configuration template for the (service, logType, resourceType, deliveryDestinationType) of the delivery, and silently drops names that are not in it, rather than storing the caller's list verbatim.
Emulator: 200, but the stored recordFields carry one EXTRA trailing element — the 64-character field name the request submitted (replay reports $.delivery.recordFields[29] as extra, expected absent). The emulator echoes the caller's list back unreconciled.
Why: a client reads GetDelivery to learn which fields will actually appear in delivered records; against the emulator it is told a field will be delivered that AWS never stores, so a downstream consumer built from that list expects a column that never arrives, and a round-trip equality check between what AWS stores and what the emulator stores fails.
Fix: the CreateDelivery handler's recordFields normalization before the delivery is written to state (the reconcile-against-template step), not GetDelivery's serializer — GetDelivery faithfully returns whatever was stored.
Traces: logs-create-delivery-record-field-length-bounds#task#9.

=== Cause 2 of 4: the default record-field set for a delivery omits 'source_region' (fixture logs-create-delivery-suffix-path-length-bounds, step task#7) ===
AWS: Smithy: Delivery.recordFields targets RecordFields (list, @length min 0 max 128); the default value for a delivery that does not specify recordFields comes from the configuration template's defaultDeliveryConfigValues.recordFields (see DescribeConfigurationTemplates). Recorded behavior only for the contents: the recording's GetDelivery answers 200 with a 29-element recordFields list whose element at index 28 is 'source_region'.
Emulator: 200 with the same list but only 28 elements — 'source_region' is absent (replay reports $.delivery.recordFields[28] missing, expected 'source_region'). The emulator's built-in default record-field set for this delivery's template is one field short; the cluster covers three separate fixtures, so it is the stored default and not one request's data.
Why: the default record-field set is what a caller gets when it does not enumerate fields itself, so every delivery created the easy way is described with a field set AWS does not use, and a consumer that positionally parses delivered records (plain/W3C output, where field order is the schema) is misaligned from index 28 onwards.
Fix: the seeded default record-field table the CreateDelivery handler copies into new delivery state (the same per-template defaultDeliveryConfigValues data DescribeConfigurationTemplates serves) — add the missing 'source_region' field in its recorded position.
Traces: logs-create-delivery-suffix-path-length-bounds#task#7 (cluster also covers logs-create-delivery-tag-value-pattern#task#7 and logs-delivery-tag-value-length-bound#task#7).

=== Cause 3 of 4: a delivery with no caller-supplied suffixPath is stored with an empty string instead of the template default (fixture logs-create-delivery-suffix-path-length-bounds, step task#11) ===
AWS: Smithy: S3DeliveryConfiguration.suffixPath targets DeliverySuffixPath with @length min 1 max 256 — an empty string is not a legal value of that member, so AWS cannot serve one. The default itself is recorded behavior: the recording's GetDelivery answers 200 with delivery.s3DeliveryConfiguration.suffixPath = '{region}/{yyyy}/{MM}/{dd}/{HH}/', i.e. the configuration template's defaultDeliveryConfigValues.s3DeliveryConfiguration.suffixPath, with the variable placeholders left unexpanded as literal text.
Emulator: 200 with suffixPath = '' — a value that violates the member's own @length min 1 — and, in the same response, the record-field gap from Cause 2.
Why: the suffix path determines the S3 object key layout; a client reading it back to compute where objects will land gets no layout at all, and a strict SDK that enforces modeled length constraints on responses rejects the body outright.
Fix: CreateDelivery's s3DeliveryConfiguration defaulting — when the request omits suffixPath, copy the template's default suffix path into delivery state instead of writing an empty string.
Traces: logs-create-delivery-suffix-path-length-bounds#task#11.

=== Cause 4 of 4: DescribeQueries reports every query's queryLanguage as CWLI (fixture logsqlang-describe-queries-query-language-filter, step task#6) ===
AWS: Smithy: DescribeQueries.queryLanguage is an input filter targeting the QueryLanguage enum, and each QueryInfo in the output carries its own queryLanguage. The on-disk model's QueryLanguage enum lists CWLI, SQL and PPL, so the recorded value is recorded behavior only: the recording answers 200 and the query's queryLanguage is 'KQL' — AWS accepts a query started in that language and echoes it back unchanged on the DescribeQueries record, so the value is a per-query property that must round-trip from the start-query request through to the describe projection.
Emulator: 200, but $.queries[0].queryLanguage is 'CWLI' — the constant default — for the query the recording reports as 'KQL'. The language the query was started with is not carried into the stored query record (or is overwritten in the projection), and as a consequence the queryLanguage input filter cannot select by it: the emulator returns a record whose language does not match the language asked for. Two replayed steps of this fixture show it.
Why: a caller that runs queries in more than one language uses queryLanguage both to filter DescribeQueries and to decide how to interpret or re-issue a listed query; against the emulator every query claims to be CWLI, so the filter is meaningless and a client re-issues a query under the wrong dialect.
Fix: the query state the StartQuery/scheduled-query path writes (persist the request's queryLanguage on the query record) and the DescribeQueries projection plus its queryLanguage filter, which must compare and emit the stored value rather than a constant.
Traces: logsqlang-describe-queries-query-language-filter#task#6 (cluster also covers #task#7).

Related but NOT covering: 20261130T113826Z-logs-describeconfigurationtemplates-serves-an-emulator-authored-template-catalog--r2.md owns the DescribeConfigurationTemplates clusters and is the upstream source of the default values Causes 2 and 3 copy, but it does not carry these clusters' replay keys and the deliveries' own stored defaults diverge independently; 20261128T021229Z-logs-metric-filter-log-group-and-transformer-reads.md is a different set of reads. All four clusters above are reported as owned by no issue.

## Evidence
Replayed expected (AWS recording) vs actual (emulator). All four steps answer HTTP 200 on both sides, as AWS does; the divergence is entirely in the response body.

1) logs-create-delivery-record-field-length-bounds#task#9 — GetDelivery
   expected: $.delivery.recordFields has no element at index 29 (the submitted 64-character field name is not retained)
   actual:   $.delivery.recordFields[29] present — the 64-character name the request supplied, echoed back verbatim

2) logs-create-delivery-suffix-path-length-bounds#task#7 — GetDelivery (cluster of 3 fixtures: also logs-create-delivery-tag-value-pattern#task#7, logs-delivery-tag-value-length-bound#task#7)
   expected: $.delivery.recordFields[28] == 'source_region'
   actual:   $.delivery.recordFields[28] missing (list is one element short)

3) logs-create-delivery-suffix-path-length-bounds#task#11 — GetDelivery
   expected: $.delivery.s3DeliveryConfiguration.suffixPath == '{region}/{yyyy}/{MM}/{dd}/{HH}/'  and  $.delivery.recordFields[28] == 'source_region'
   actual:   $.delivery.s3DeliveryConfiguration.suffixPath == ''  (violates DeliverySuffixPath @length min 1)  and  recordFields[28] missing

4) logsqlang-describe-queries-query-language-filter#task#6 (and #task#7) — DescribeQueries
   expected: $.queries[0].queryLanguage == 'KQL'
   actual:   $.queries[0].queryLanguage == 'CWLI'

None of the four is owned by an open issue and none is blocked by an unimplemented operation (stub_path empty throughout).

## Steps to Reproduce
Cause 1: call logs.CreateDelivery for a delivery source/destination pair whose configuration template declares a fixed allowedFields set, passing recordFields that include a long field name absent from that set; then call logs.GetDelivery with the returned id. Expect the unknown name to be absent from delivery.recordFields; the emulator returns it as an extra trailing element. (Fixture logs-create-delivery-record-field-length-bounds, step task#9.)

Cause 2: call logs.CreateDelivery for the same source/destination WITHOUT recordFields, then GetDelivery. Expect the template's default 29-element record-field list with 'source_region' at index 28; the emulator returns 28 elements with 'source_region' missing. (Fixture logs-create-delivery-suffix-path-length-bounds, step task#7.)

Cause 3: call logs.CreateDelivery against an S3 delivery destination with s3DeliveryConfiguration omitting suffixPath (or the whole structure omitted), then GetDelivery. Expect s3DeliveryConfiguration.suffixPath == '{region}/{yyyy}/{MM}/{dd}/{HH}/'; the emulator returns ''. (Same fixture, step task#11.)

Cause 4: start a query in a non-CWLI query language, then call logs.DescribeQueries (with and without the queryLanguage filter set to that language). Expect the listed query's queryLanguage to equal the language it was started with ('KQL' in the recording) and the filter to select on it; the emulator reports 'CWLI'. (Fixture logsqlang-describe-queries-query-language-filter, steps task#6 and task#7.)

After fixing, re-run replay_wire_corpus and confirm all four listed fixture#step keys pass.
