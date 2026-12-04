Issue-Source: trace-sweep-divergence
Issue-Trace: iot-wireless-wireless-gateway-lifecycle
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iot-wireless-wireless-gateway-lifecycle
Issue-Shape-Id: com.amazonaws.iotwireless#iotwireless
Issue-Key: iotwireless|CreateWirelessGateway|4xx->4xx|$.Message
Issue-Commit: 2de43053b9be35b482d7b0dfd8ade518c9d8770c

# iotwireless gatewayEui @pattern refusal drops the whole-value ^...$ anchors AWS quotes

> _Note: this issue was identified against the code base at commit `2de43053b9be35b482d7b0dfd8ade518c9d8770c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateWirelessGateway

## Description
One net-new wire divergence in an IMPLEMENTED iotwireless operation (the replay reached the front-door constraint validator and the handler's error channel, not a 501). 1 cause; it must be closed before submitting.

NOTE on related issues. 20261128T071353Z-iotwireless-constraint-violation-messages-and-read-responses-diverge.md is RESOLVED (it is in things-that-now-work), so it covers nothing here; it is the change that introduced the two-dialect pattern renderer this cause contradicts, and src/service/refusal_wording.rs's doc comment and unit test encode its rule. 20261202T003000Z-iotwireless-downlink-send-and-multicast-session-reads-diverge.md owns the SendDataToWirelessDevice WirelessMetadata gate and the GetMulticastGroupSession empty-LoRaWAN clusters of this same corpus (both are reported as owned in this replay and are NOT re-filed here); it says nothing about constraint-refusal message text. 20261129T134442Z-iotwireless-session-scheduling-startfuotatask-accepts-an-unreadable-firmware.md, 20261129T134442Z-iotwireless-getmulticastgroupsession-stub.md and 20261128T053754Z-iotwireless-associatewirelessdevicewiththing-stub.md concern other operations and do not cover this one.

Cause 1 of 1: the ValidationException for a loRaWAN.gatewayEui value outside its modeled @pattern quotes the expression with the whole-value anchors STRIPPED, where AWS quotes the expression exactly as the model writes it, anchors included.
AWS: Smithy (services/service-com-amazonaws-iotwireless-iotwireless/smithy-model/com-amazonaws-iotwireless-iotwireless.json) — CreateWirelessGateway is POST /wireless-gateways, success 201, input {Name (WirelessGatewayName @length 0..256), Description (@length 0..2048), LoRaWAN (LoRaWANGateway, @required), Tags (@length 0..200), ClientRequestToken (@idempotencyToken, @length 1..64, @pattern ^[a-zA-Z0-9-_]+$)}; errors AccessDeniedException 403, ConflictException 409, InternalServerException 500, ThrottlingException 429, ValidationException 400. LoRaWANGateway$GatewayEui targets GatewayEui, whose @pattern is ^(([0-9A-Fa-f]{2}-){7}|([0-9A-Fa-f]{2}:){7}|([0-9A-Fa-f]{2}\s){7}|([0-9A-Fa-f]{2}){7})([0-9A-Fa-f]{2})$. ValidationException carries Message (@length 0..2048) at httpError 400. A value outside that pattern is refused with HTTP 400, error code ValidationException, and the standard AWS constraint envelope. The message template is: "<N> validation error detected: Value at '<member path>' failed to satisfy constraint: Member must satisfy regular expression pattern: <the member's @pattern AS THE MODEL WRITES IT>". FIXED text: "validation error detected: ", "Value at '", "' failed to satisfy constraint: Member must satisfy regular expression pattern: ". VARIABLE parts, all taken from the request and the model and not from any one run: the clause count N, the dotted lowerCamel member path (here loRaWAN.gatewayEui), and the regular expression — which is the member's declared @pattern verbatim, INCLUDING the leading ^ and trailing $. This refusal withholds the submitted value ("Value at", not "Value '<v>' at"), and the recording shows the anchors present even so, so withholding the value does NOT imply stripping the anchors.
Emulator: HTTP 400 with the correct ValidationException code and the correct envelope, path and clause, but the regular expression is quoted with the whole-value ^ and $ removed: "...Member must satisfy regular expression pattern: (([0-9A-Fa-f]{2}-){7}|([0-9A-Fa-f]{2}:){7}|([0-9A-Fa-f]{2}\s){7}|([0-9A-Fa-f]{2}){7})([0-9A-Fa-f]{2})". The service's refusal-wording seam composes two dialects of one refusal and feeds the value-WITHHOLDING one through service_common::validation::unanchored, which drops a wrapping ^...$ pair; the value-QUOTING one keeps the model's text. Because this operation is served by the withholding front door, its pattern clause loses the anchors. Only the expression text diverges — the status, the error code, the clause count, the member path and every other word match.
Why: the regular expression in this message is the only machine-readable statement of the rule the caller broke, and it is documentation a client and a human both act on. Unanchored, the quoted expression means "contains a match" rather than "is a match", so it describes a LOOSER rule than the service enforces: a caller who reads the refusal, tests their value against the quoted expression, sees it pass, and resubmits is refused again with the same message. A test or a client-side pre-validator generated from the refusal text admits EUIs the service rejects, and any assertion on the exact AWS message text fails against the emulator.
Fix: this service's constraint-refusal wording layer — services/service-com-amazonaws-iotwireless-iotwireless/src/service/refusal_wording.rs lines 131-142, where wordings() passes service_common::validation::unanchored as the pattern renderer for the withholding wording. A @pattern requirement must be quoted as the model declares it, anchors included, on the front door that serves CreateWirelessGateway. The module doc at lines 28-34 and the unit test a_pattern_requirement_is_quoted_in_each_stacks_dialect at lines 289-334 assert the stripping rule and must be corrected with it; the CHECK itself is already correct (it always used the model's pattern as written), so only the quoting changes and no other clause class moves.
Traces: iot-wireless-wireless-gateway-lifecycle#task#6.

## Evidence
Cause 1 — CreateWirelessGateway with a loRaWAN.gatewayEui outside GatewayEui's @pattern (fixture iot-wireless-wireless-gateway-lifecycle, step task#6)
  request: POST /wireless-gateways with LoRaWAN.GatewayEui set to a value the GatewayEui @pattern does not admit
  status: 400 expected, 400 actual (MATCHES); error code ValidationException on both (MATCHES); x-amzn-errortype present on both
  expected (AWS) $.Message:
    "1 validation error detected: Value at 'loRaWAN.gatewayEui' failed to satisfy constraint: Member must satisfy regular expression pattern: ^(([0-9A-Fa-f]{2}-){7}|([0-9A-Fa-f]{2}:){7}|([0-9A-Fa-f]{2}\s){7}|([0-9A-Fa-f]{2}){7})([0-9A-Fa-f]{2})$"
  actual (emulator) $.Message:
    "1 validation error detected: Value at 'loRaWAN.gatewayEui' failed to satisfy constraint: Member must satisfy regular expression pattern: (([0-9A-Fa-f]{2}-){7}|([0-9A-Fa-f]{2}:){7}|([0-9A-Fa-f]{2}\s){7}|([0-9A-Fa-f]{2}){7})([0-9A-Fa-f]{2})"
  delta: the leading ^ and the trailing $ are absent from the emulator's quoted expression. Nothing else differs — same clause count, same "Value at" value-withholding form, same member path, same requirement wording.
  replay detail: "$.Message: value_mismatch (expected \"...pattern: ^(([0-9A-Fa-f]{2}-){7}|...)([0-9A-Fa-f]{2})$\", got \"...pattern: (([0-9A-Fa-f]{2}-){7}|...)([0-9A-Fa-f]{2})\")"
  divergence_key: service=iotwireless|CreateWirelessGateway|status=400->400|keys=$.Message

Which parts of the message are fixed and which are values:
  FIXED: "validation error detected: ", "Value at '", "' failed to satisfy constraint: Member must satisfy regular expression pattern: "
  FROM THE REQUEST/MODEL: the clause count (1 here, because one member was refused), the dotted lowerCamel member path loRaWAN.gatewayEui, and the expression — the member's declared @pattern verbatim with its ^ and $.
  NOT a requirement: the particular bad EUI the fixture submitted (it is withheld from this message entirely), the request id, and the minted gateway Id/ARN of the surrounding steps.

Model citations (smithy_query on services/service-com-amazonaws-iotwireless-iotwireless/smithy-model/com-amazonaws-iotwireless-iotwireless.json):
  CreateWirelessGateway -> POST /wireless-gateways, code 201, input {LoRaWAN @required, Name @length 0..256, Description @length 0..2048, Tags @length 0..200, ClientRequestToken @idempotencyToken @length 1..64 @pattern ^[a-zA-Z0-9-_]+$}, output {Arn, Id}, errors {AccessDenied 403, Conflict 409, InternalServer 500, Throttling 429, Validation 400}
  LoRaWANGateway$GatewayEui -> target com.amazonaws.iotwireless#GatewayEui, @pattern ^(([0-9A-Fa-f]{2}-){7}|([0-9A-Fa-f]{2}:){7}|([0-9A-Fa-f]{2}\s){7}|([0-9A-Fa-f]{2}){7})([0-9A-Fa-f]{2})$
  ValidationException -> client error, httpError 400, {Message @length 0..2048}

Code sites:
  src/service/refusal_wording.rs lines 107-154 (wordings(): the two dialects of one refusal), lines 137-142 (aws_validation_refusal_with(str::to_string) for the quoting stack vs aws_validation_refusal_withholding_with(service_common::validation::unanchored) for the withholding stack), lines 28-34 (module doc stating the anchor drop), lines 289-334 (the unit test asserting it).
  src/service.rs lines 153-173 (override_refusal wiring both wordings into the request walk).
  src/ops/create_wireless_gateway.rs lines 156-292 (handle(): the gatewayEui @pattern is enforced by the front-door validator before handle runs, so the handler is not the site).
  vendor/smithy-schema-server/src/constraints.rs lines 48-105 (Violation/path: the envelope, lowerCamel paths and clause wording that already match).

## Steps to Reproduce
Cause 1 (fixture iot-wireless-wireless-gateway-lifecycle#task#6):
1. POST /wireless-gateways (CreateWirelessGateway) with Name=<unique> and LoRaWAN={"GatewayEui": "<a value outside the GatewayEui @pattern>", "RfRegion": "US915"} — e.g. an EUI with the wrong number of hex pairs or a stray separator.
2. Observe the 400 response body's Message.
3. Emulator: "1 validation error detected: Value at 'loRaWAN.gatewayEui' failed to satisfy constraint: Member must satisfy regular expression pattern: (([0-9A-Fa-f]{2}-){7}|([0-9A-Fa-f]{2}:){7}|([0-9A-Fa-f]{2}\s){7}|([0-9A-Fa-f]{2}){7})([0-9A-Fa-f]{2})" — no ^ and no $.
4. AWS: the same sentence with the expression quoted exactly as GatewayEui's @pattern declares it, i.e. wrapped in ^ ... $.
5. Confirm the rule is about QUOTING and not about checking: the value in step 1 is refused by both, and a value that matches the pattern as a whole is accepted by both — only the expression printed back differs.
