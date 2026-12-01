Issue-Source: trace-sweep-divergence
Issue-Trace: lex-models-v2-bot-locale-export-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lex-models-v2-bot-locale-export-lifecycle lex-models-v2-bot-locale-slot-pipeline lex-models-v2-bot-resource-policy-lifecycle lex-models-v2-bot-version-alias-lifecycle
Issue-Shape-Id: com.amazonaws.lexmodelsv2#LexModelBuildingServiceV2
Issue-Key: lexv2-models|CreateBot|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateBotLocale|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateExport|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateExport|4xx->4xx|$headers.content-type
Issue-Key: lexv2-models|CreateSlotType|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateIntent|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateSlot|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateSlot|4xx->4xx|$headers.content-type
Issue-Key: lexv2-models|CreateBotLocale|4xx->4xx|$headers.content-type
Issue-Key: lexv2-models|CreateIntent|4xx->4xx|$headers.content-type
Issue-Commit: 31388c457b661f06e6575353cd00df09f1abed10

# lexv2-models: every response on the bot/locale/slot authoring path carries Content-Type application/json instead of application/x-amz-json-1.1

> _Note: this issue was identified against the code base at commit `31388c457b661f06e6575353cd00df09f1abed10`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateBot

## Description
This bundle carries 10 causes, all the same fault observed on a different lexv2-models authoring operation and a different response class: the emulator emits the WRONG response media type. The replayed status code and body matched on every one of these steps — only the Content-Type response header diverged — so this is a serializer/response-writer defect in the lexv2-models crate, not an operation-logic defect, and it is present on 2xx responses, on 4xx client errors and on 412 precondition refusals alike.

Shared shape of all 10 causes:
  AWS: recorded behavior only. The Smithy model (services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2, LexModelBuildingServiceV2 2020-08-07, sdkId "Lex Models V2", endpointPrefix models-v2-lex) declares protocol restJson1 and puts no mediaType trait on any of these outputs, so the model does not state the header; the recordings do. Every recorded Lex Models V2 response in the corpus — success and error — carries the response header `Content-Type: application/x-amz-json-1.1`. The fixed text of that header value is the whole value: it is a constant media type, with no part taken from the request or from emulator state. (Hypothesis: the Lex V2 model-building frontend is an AWS JSON 1.1 Coral service fronted by a REST facade, which is why a restJson1-modelled service announces the AWS JSON 1.1 media type rather than plain application/json.)
  Emulator: returns `Content-Type: application/json` on all of these responses.
  Why: a client that relies on AWS's behavior reads the media type to decide how to frame the payload. An SDK/middleware stack, a recording proxy, a gateway or a content-negotiating intermediary that distinguishes the AWS JSON 1.1 media type from generic application/json will route, log or validate the body down the wrong path; strict wire-conformance checks and any consumer keying on the x-amz-json-1.1 protocol marker see a non-AWS response even though the status and JSON body are correct. Because it is wrong on error responses too, error-handling middleware is affected as much as the success path.
  Fix: the lexv2-models response serializer / shared response-writer for that service crate — the component that sets the outgoing Content-Type for every lexv2-models operation, on both the success and the error branch. It must emit the service's recorded media type for all status codes rather than defaulting to the generic restJson1 application/json.

Cause 1 of 10: CreateBot, 202 success. Expected Content-Type application/x-amz-json-1.1, got application/json. Fixture lex-models-v2-bot-locale-export-lifecycle, step task#2 (cluster also covers lex-models-v2-bot-locale-slot-pipeline#task#2, lex-models-v2-bot-resource-policy-lifecycle#task#2, lex-models-v2-bot-version-alias-lifecycle#task#3).
Cause 2 of 10: CreateBotLocale, 202 success. Fixture lex-models-v2-bot-locale-export-lifecycle, step task#4 (also lex-models-v2-bot-locale-slot-pipeline#task#4, lex-models-v2-bot-version-alias-lifecycle#task#5).
Cause 3 of 10: CreateExport, 202 success. Fixture lex-models-v2-bot-locale-export-lifecycle, step task#6.
Cause 4 of 10: CreateExport, 412 refusal — the error response is served with the wrong media type too. Fixture lex-models-v2-bot-locale-export-lifecycle, step task#8.
Cause 5 of 10: CreateSlotType, 200 success. Fixture lex-models-v2-bot-locale-slot-pipeline, step task#6 (also lex-models-v2-bot-version-alias-lifecycle#task#7).
Cause 6 of 10: CreateIntent, 200 success. Fixture lex-models-v2-bot-locale-slot-pipeline, step task#7 (also lex-models-v2-bot-version-alias-lifecycle#task#8).
Cause 7 of 10: CreateSlot, 200 success. Fixture lex-models-v2-bot-locale-slot-pipeline, step task#8 (also lex-models-v2-bot-version-alias-lifecycle#task#9).
Cause 8 of 10: CreateSlot, 412 refusal. Fixture lex-models-v2-bot-locale-slot-pipeline, step task#10.
Cause 9 of 10: CreateBotLocale, 400 client error. Fixture lex-models-v2-bot-locale-slot-pipeline, step task#12.
Cause 10 of 10: CreateIntent, 400 client error. Fixture lex-models-v2-bot-locale-slot-pipeline, step task#13.

No open issue covers this. The open lexv2-models issues (20261127T130356Z-lexv2-models-describeslot-describeslottype-describeintent-still-serve-a, 20261129T002106Z-lexv2-models-describeimport-refuses-an-unknown-importid-with, 20261129T225513Z-lexv2-models-3-net-new-causes-listimports-answers) are all about operation semantics or error text and none of them carries this replay key or mentions the response media type, so fixing them would not close these steps. Companion bundle: the same fault on the version/alias and import path is filed separately because one issue takes at most ten causes.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator_up=true, 113 steps, 70 passed). All 10 clusters report verdict=mismatch with expected_status == actual_status and the single diverging key $headers.content-type:

  detail: "$headers.content-type: value_mismatch (expected 'application/x-amz-json-1.1', got 'application/json')"

Per cause (operation | expected status -> actual status | fixture#step):
  CreateBot        | 202 -> 202 | lex-models-v2-bot-locale-export-lifecycle#task#2
  CreateBotLocale  | 202 -> 202 | lex-models-v2-bot-locale-export-lifecycle#task#4
  CreateExport     | 202 -> 202 | lex-models-v2-bot-locale-export-lifecycle#task#6
  CreateExport     | 412 -> 412 | lex-models-v2-bot-locale-export-lifecycle#task#8
  CreateSlotType   | 200 -> 200 | lex-models-v2-bot-locale-slot-pipeline#task#6
  CreateIntent     | 200 -> 200 | lex-models-v2-bot-locale-slot-pipeline#task#7
  CreateSlot       | 200 -> 200 | lex-models-v2-bot-locale-slot-pipeline#task#8
  CreateSlot       | 412 -> 412 | lex-models-v2-bot-locale-slot-pipeline#task#10
  CreateBotLocale  | 400 -> 400 | lex-models-v2-bot-locale-slot-pipeline#task#12
  CreateIntent     | 400 -> 400 | lex-models-v2-bot-locale-slot-pipeline#task#13

Expected (AWS, as recorded on every Lex Models V2 response regardless of status): Content-Type: application/x-amz-json-1.1
Actual (emulator, on every one of these responses): Content-Type: application/json

Model evidence: smithy_query service_info on services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/smithy-model/com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2.json -> {"service": "LexModelBuildingServiceV2", "version": "2020-08-07", "protocols": ["restJson1"], "sdk_id": "Lex Models V2", "endpointPrefix": "models-v2-lex"}. No mediaType trait constrains these outputs, so the recorded header is the only statement of the requirement.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Representative: fixture lex-models-v2-bot-locale-export-lifecycle, step task#2 — a CreateBot call against the lexv2-models endpoint. The call succeeds with HTTP 202 and the expected JSON body.
3. Inspect the response headers: Content-Type is `application/json`; AWS's recording for the same step has `application/x-amz-json-1.1`.
4. Repeat with any of the other nine bundled steps to see the same header on a 200 success (CreateSlotType/CreateIntent/CreateSlot in lex-models-v2-bot-locale-slot-pipeline), on a 400 client error (lex-models-v2-bot-locale-slot-pipeline#task#12, #task#13) and on a 412 refusal (lex-models-v2-bot-locale-export-lifecycle#task#8, lex-models-v2-bot-locale-slot-pipeline#task#10) — confirming the media type is wrong on both the success and the error branch of the serializer.
5. After the fix, re-replay the representative step and every fixture#step listed in trace_ids; all ten must match on $headers.content-type.
