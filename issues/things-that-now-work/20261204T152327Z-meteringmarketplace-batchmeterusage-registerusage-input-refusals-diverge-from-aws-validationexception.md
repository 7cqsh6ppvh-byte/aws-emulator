Issue-Source: trace-sweep-divergence
Issue-Trace: marketplacemetering-batch-meter-usage-product-code-and-batch-size-refusals
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: marketplacemetering-batch-meter-usage-product-code-and-batch-size-refusals marketplacemetering-batch-meter-usage-refusals marketplacemetering-batch-meter-usage-request-validation meteringmarketplace-batch-meter-usage-license-record-refusals meteringmarketplace-batch-meter-usage-product-code-refusals meteringmarketplace-batch-meter-usage-record-identity-rejected meteringmarketplace-batch-meter-usage-unpublished-product-code-rejected marketplacemetering-meter-usage-and-register-usage-input-validation
Issue-Shape-Id: com.amazonaws.marketplacemetering#AWSMPMeteringService
Issue-Key: meteringmarketplace|BatchMeterUsage|4xx->4xx|$.message
Issue-Key: meteringmarketplace|BatchMeterUsage|4xx->4xx|$.__type
Issue-Key: meteringmarketplace|RegisterUsage|4xx->4xx|$.message
Issue-Commit: 76ede286695ea40fc8d2a7f8695a32c833240a83

# BatchMeterUsage/RegisterUsage input refusals diverge from AWS ValidationException wording and type

> _Note: this issue was identified against the code base at commit `76ede286695ea40fc8d2a7f8695a32c833240a83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchMeterUsage

## Description
Three distinct causes, all in AWS Marketplace Metering's input-refusal path: the emulator refuses the same requests AWS refuses, with the same HTTP status, but words the refusal differently and in one case throws a different error type. A client that reads the error code or parses the message therefore sees something AWS never emits. This bundle has THREE causes and all three must be closed (and all three re-replayed) before it is resolved.

Cause 1 of 4 does not exist; there are three. Numbered below.

Cause 1 of 3 — a constraint violation on a LIST member echoes an item count instead of the collection's contents.
AWS: Smithy: BatchMeterUsage input BatchMeterUsageRequest$UsageRecords targets UsageRecordList with @length(min 0, max 25) and @required; the record shape UsageRecord carries Timestamp/CustomerIdentifier/Dimension/Quantity/QuantityAsDecimal/UsageAllocations/CustomerAWSAccountId/LicenseArn. The model states the bound but not the message, so the message is recorded behavior only: AWS answers HTTP 400 with the framework ValidationException envelope whose rejected-value slot holds the OFFENDING COLLECTION ITSELF, rendered element by element in the AWS Java toString form — "N validation error(s) detected: Value '[UsageRecord(timestamp=<ts>, customerIdentifier=<id>, dimension=<dim>, quantity=<n>, quantityAsDecimal=<n|null>, usageAllocations=<list|null>, customerAWSAccountId=<id|null>, licenseArn=<arn|null>, resource=<r|null>), ...]' at '<memberPath>' failed to satisfy constraint: <requirement>". Fixed text: "validation error detected: Value '", "' at '", "' failed to satisfy constraint: ", and the requirement clause ("Member must have length less than or equal to 25" for the batch bound). Variable parts taken from the request: the violation count, the rendered list elements and every member value inside them (timestamps, customer identifiers, dimensions, quantities), and the member path. Nothing in the message is a per-run value, so no id/clock/request-id is involved.
Emulator: it renders the collection's display form as a bare item count, so the rejected-value slot reads "<N> items" (and "<N> entries" for a map) instead of the collection. The envelope, status 400 and error type are right; only the echoed value is wrong, which is why the replay reports exactly one differing key, $.message, with expected_status 400 and actual_status 400.
Why: a client that logs or surfaces the refusal to a seller gets no indication of WHICH usage records were refused — the whole point of AWS echoing the list. A client or test that asserts on the refusal text (SDK integration tests and metering-agent code generated against AWS's wording both do) sees a message AWS never produces, and any tooling that parses the echoed records out of the message finds nothing to parse.
Fix: the shared constraint-validation walk's rendering of a collection value for a collection-level @length violation (it must render the collection's elements, structure members included, not a count). This is framework-level, so it affects every service with a @length-bounded list — fix it there, not per-operation.
Traces: representative marketplacemetering-batch-meter-usage-product-code-and-batch-size-refusals#task#1. This cluster covers 10 steps whose $.message all diverge on BatchMeterUsage 400->400; ALL of them must be re-replayed, not just the representative: marketplacemetering-batch-meter-usage-product-code-and-batch-size-refusals#task#1 and #task#4, marketplacemetering-batch-meter-usage-refusals#task#2, marketplacemetering-batch-meter-usage-request-validation#task#2, #task#3 and #task#5, meteringmarketplace-batch-meter-usage-license-record-refusals#task#6, meteringmarketplace-batch-meter-usage-product-code-refusals#task#4, meteringmarketplace-batch-meter-usage-record-identity-rejected#task#2, meteringmarketplace-batch-meter-usage-unpublished-product-code-rejected#task#5. Code: vendor/smithy-schema-server/src/constraints.rs:1309 (`check_collection_length(schema, index, &format!("{index} items"))`) and :1353 (`format!("{entries} entries")`), with the message assembled in `Violation::requirement`/`Violation::message` at :138-170.

Cause 2 of 3 — a usage record that names no customer is thrown as a modeled InvalidCustomerIdentifierException instead of AWS's ValidationException.
AWS: Smithy: UsageRecord$CustomerIdentifier has a "" @addedDefault (so it identifies nobody when empty) and UsageRecord$CustomerAWSAccountId is optional; the model declares InvalidCustomerIdentifierException as "You have metered usage for a CustomerIdentifier that does not exist" — i.e. an identifier that is PRESENT but unknown. A record that supplies NEITHER identifier is a malformed request, not an unknown customer, and the recording shows AWS answering HTTP 400 with __type ValidationException and message "CustomerIdentifier or CustomerAWSAccountId is required in Usage record" (recorded behavior only; the message is entirely fixed text with no values interpolated from the request or state).
Emulator: HTTP 400 with __type InvalidCustomerIdentifierException and message "Each UsageRecord must identify its customer by CustomerIdentifier or CustomerAWSAccountId". Both the error code and the message text differ.
Why: the error code is the only thing a client can branch on. InvalidCustomerIdentifierException is modeled and retriable-in-principle by a caller that re-resolves the customer, so a seller's integration will chase a non-existent customer-resolution problem instead of fixing the record it failed to populate; a caller matching on ValidationException will not catch the error at all and will see an unmodeled failure.
Fix: this operation's request validation — the per-record identity check in the BatchMeterUsage handler must raise the service's framework validation refusal (the same channel RegisterUsage already uses for an empty required member) carrying AWS's fixed message, not the modeled InvalidCustomerIdentifierException, which must stay reserved for an identifier that is present but unknown.
Traces: representative marketplacemetering-batch-meter-usage-refusals#task#3; also meteringmarketplace-batch-meter-usage-license-record-refusals#task#2. Code: services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src/ops/batch_meter_usage.rs:351-363 (`record_customer(record).is_none()` -> `InvalidCustomerIdentifierException`), helper at :509-515; the validation channel it should use is visible at src/ops/register_usage.rs:227-232.

Cause 3 of 3 — a @pattern violation quotes the regex with its anchors stripped.
AWS: Smithy: RegisterUsageRequest$ProductCode is @required, targets ProductCode with @length(0,255) and @pattern "^[-a-zA-Z0-9/=:_.@]*$". AWS's ValidationException quotes the pattern EXACTLY as the model writes it, anchors included: "N validation error detected: Value '<value>' at '<memberPath>' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[-a-zA-Z0-9/=:_.@]*$". Fixed text: the envelope plus "Member must satisfy regular expression pattern: "; variable parts: the violation count, the rejected value and member path from the request, and the pattern from the model.
Emulator: HTTP 400, same envelope and same path, but the requirement clause reads "Member must satisfy regular expression pattern: [-a-zA-Z0-9/=:_.@]*" — the leading ^ and trailing $ are gone, so the quoted regex is not the model's pattern and is a strictly weaker expression than the one actually enforced.
Why: the message is a contract: a caller (or codegen/validation layer) that lifts the quoted regex out of the message to pre-validate input locally gets an unanchored pattern that accepts values the service will refuse, so client-side validation silently disagrees with the service. Any assertion on AWS's refusal text also fails.
Hypothesis: the pattern is anchor-stripped where the @pattern trait is captured from the model, plausibly because the matcher is documented as a find rather than an anchored match — but the ECHOED pattern must remain the model's literal source regardless of how matching is implemented. The shared walk's own tests echo anchors ("^[a-zA-Z0-9_.-]+$", "^[a-z]+$"), so the loss happens in the model-to-trait capture, not in the message assembly.
Fix: the constraint-trait capture in the Smithy codegen that builds the @pattern trait (it must carry the model's pattern verbatim), with the message assembly in the validation walk left quoting whatever it is handed.
Traces: marketplacemetering-meter-usage-and-register-usage-input-validation#task#6. Code: vendor/smithy-schema-server/src/constraints.rs:152 (`Member must satisfy regular expression pattern: {pattern}`) and the model at services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/smithy-model/com-amazonaws-marketplacemetering-awsmpmeteringservice.json (ProductCode @pattern).

## Evidence
Replay of trace set simparity-wire-aws-v1: 74 steps, 61 passed, 13 mismatched, score 82.4%. All 13 mismatches are this service; they cluster into the three causes below. No step errored or was blocked, and no cluster carries a stub_path or owned_by, so none of this is already filed.

Cause 1 (cluster: service=meteringmarketplace|BatchMeterUsage|status=400->400|keys=$.message, 10 steps).
  Expected status 400, actual status 400 — only $.message differs.
  Expected $.message (representative, truncated by the replay report): "1 validation error detected: Value '[UsageRecord(timestamp=Wed Jan 01 00:00:00 UTC 2020, customerIdentifier=customer-0, dimension=unpublished-dimension, quantity=1, quantityAsDecimal=null, usageAllocations=null, customerAWSAccountId=null, licenseArn=null, resource=null), UsageRecord(timestamp=Wed Jan 01 00:00:00 UTC 2020, customerIdentifier=customer-1, dimension=unpublished-dimension, ...), ... ]' at '<member>' failed to satisfy constraint: <requirement>" — the rejected-value slot holds the whole UsageRecords list, element by element, each element rendered with every member named.
  Actual $.message: the same envelope with the rejected-value slot rendered as an item COUNT, because the walk passes `format!("{index} items")` as the collection's display form (vendor/smithy-schema-server/src/constraints.rs:1309); maps get `format!("{entries} entries")` at :1353.
  Verdict: mismatch, value_mismatch on $.message.

Cause 2 (cluster: service=meteringmarketplace|BatchMeterUsage|status=400->400|keys=$.__type,$.message, 2 steps).
  Expected status 400, actual status 400.
  $.__type: expected 'ValidationException', got 'InvalidCustomerIdentifierException'.
  $.message: expected 'CustomerIdentifier or CustomerAWSAccountId is required in Usage record', got 'Each UsageRecord must identify its customer by CustomerIdentifier or CustomerAWSAccountId'.
  Source of the actual: batch_meter_usage.rs:351-363 returns BatchMeterUsageErrorModeled::InvalidCustomerIdentifierException with that literal message whenever record_customer(record) is None.

Cause 3 (cluster: service=meteringmarketplace|RegisterUsage|status=400->400|keys=$.message, 1 step).
  Expected status 400, actual status 400.
  Expected $.message: "1 validation error detected: Value 'product code!' at 'productCode' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[-a-zA-Z0-9/=:_.@]*$".
  Actual $.message:   "1 validation error detected: Value 'product code!' at 'productCode' failed to satisfy constraint: Member must satisfy regular expression pattern: [-a-zA-Z0-9/=:_.@]*".
  Difference: the quoted regex lost its ^ and $ anchors. Count, rejected value and member path all match; the Smithy model writes the pattern as ^[-a-zA-Z0-9/=:_.@]*$.

No open issue covers any of these: the only open issues mentioning metering are apigateway/cloudwatch metric-metering checks (20261025T014422Z-apigateway-lambda-..., 20261028T193546Z-cloudwatch-lambda-..., 20261127T115057Z-cloudwatch-events-...), unrelated to AWS Marketplace Metering.

## Steps to Reproduce
Prerequisite: clone the repo and boot the emulator built from it, then replay the trace set simparity-wire-aws-v1 (replay_wire_corpus). The three causes reproduce as follows.

Cause 1: replay fixture marketplacemetering-batch-meter-usage-product-code-and-batch-size-refusals, step task#1 — a BatchMeterUsage call whose UsageRecords list violates a constraint on the list member itself (the @length max 25 batch bound). Compare $.message: AWS echoes the list's elements in the rejected-value slot, the emulator echoes "<N> items". Then re-replay the other nine steps in the cluster: the same fixture's task#4, marketplacemetering-batch-meter-usage-refusals#task#2, marketplacemetering-batch-meter-usage-request-validation#task#2/#task#3/#task#5, meteringmarketplace-batch-meter-usage-license-record-refusals#task#6, meteringmarketplace-batch-meter-usage-product-code-refusals#task#4, meteringmarketplace-batch-meter-usage-record-identity-rejected#task#2, meteringmarketplace-batch-meter-usage-unpublished-product-code-rejected#task#5.

Cause 2: replay fixture marketplacemetering-batch-meter-usage-refusals, step task#3 — a BatchMeterUsage call carrying a UsageRecord with neither CustomerIdentifier (or an empty one) nor CustomerAWSAccountId. Read the JSON error body's __type and message: expect ValidationException / "CustomerIdentifier or CustomerAWSAccountId is required in Usage record"; the emulator answers InvalidCustomerIdentifierException with its own wording. Also re-replay meteringmarketplace-batch-meter-usage-license-record-refusals#task#2.

Cause 3: replay fixture marketplacemetering-meter-usage-and-register-usage-input-validation, step task#6 — a RegisterUsage call whose ProductCode is 'product code!' (contains spaces and '!', so it violates ProductCode's @pattern). Read $.message and compare the regex it quotes against the model's ^[-a-zA-Z0-9/=:_.@]*$; the emulator quotes it without anchors.
