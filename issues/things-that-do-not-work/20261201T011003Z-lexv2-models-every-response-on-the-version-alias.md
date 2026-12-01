Issue-Source: trace-sweep-divergence
Issue-Trace: lex-models-v2-bot-version-alias-lifecycle
Issue-Step: task#10
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lex-models-v2-bot-version-alias-lifecycle lexv2-start-import-refusals
Issue-Shape-Id: com.amazonaws.lexmodelsv2#LexModelBuildingServiceV2
Issue-Key: lexv2-models|UpdateIntent|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|BuildBotLocale|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateBotVersion|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateBotAlias|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|CreateBotAlias|4xx->4xx|$headers.content-type
Issue-Key: lexv2-models|CreateUploadUrl|2xx->2xx|$headers.content-type
Issue-Key: lexv2-models|StartImport|4xx->4xx|$headers.content-type
Issue-Commit: 31388c457b661f06e6575353cd00df09f1abed10

# lexv2-models: every response on the version/alias and import path carries Content-Type application/json instead of application/x-amz-json-1.1

> _Note: this issue was identified against the code base at commit `31388c457b661f06e6575353cd00df09f1abed10`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateIntent

## Description
This bundle carries 7 causes, all the same fault observed on a different lexv2-models operation and response class: the emulator emits the WRONG response media type. The replayed status code and body matched on every one of these steps — only the Content-Type response header diverged — so this is a serializer/response-writer defect in the lexv2-models crate, not an operation-logic defect, and it is present on 2xx responses, on 400 client errors and on 412 precondition refusals alike. It is the same root cause as the companion bundle filed for the bot/locale/slot authoring path; they are split only because one issue takes at most ten causes.

Shared shape of all 7 causes:
  AWS: recorded behavior only. The Smithy model (services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2, LexModelBuildingServiceV2 2020-08-07, sdkId "Lex Models V2", endpointPrefix models-v2-lex) declares protocol restJson1 and puts no mediaType trait on any of these outputs, so the model does not state the header; the recordings do. Every recorded Lex Models V2 response in the corpus — success and error — carries the response header `Content-Type: application/x-amz-json-1.1`. That value is entirely fixed text: a constant media type with no part drawn from the request or from emulator state. (Hypothesis: the Lex V2 model-building frontend is an AWS JSON 1.1 Coral service behind a REST facade, which is why a restJson1-modelled service announces the AWS JSON 1.1 media type rather than plain application/json.)
  Emulator: returns `Content-Type: application/json` on all of these responses.
  Why: a client relying on AWS's behavior uses the media type to decide how to frame and dispatch the payload. SDK/middleware stacks, recording proxies, gateways and content-negotiating intermediaries that distinguish the AWS JSON 1.1 media type from generic application/json will validate, log or route the body down the wrong path, and strict wire-conformance checks see a non-AWS response even though the status and JSON body are right. Because the header is wrong on the error branch too, error-handling middleware is affected as much as the success path.
  Fix: the lexv2-models response serializer / shared response-writer for that service crate — the component that sets the outgoing Content-Type for every lexv2-models operation, on both the success and the error branch. It must emit the service's recorded media type for all status codes instead of defaulting to the generic restJson1 application/json.

Cause 1 of 7: UpdateIntent, 200 success. Expected Content-Type application/x-amz-json-1.1, got application/json. Fixture lex-models-v2-bot-version-alias-lifecycle, step task#10.
Cause 2 of 7: BuildBotLocale, 202 success. Fixture lex-models-v2-bot-version-alias-lifecycle, step task#11.
Cause 3 of 7: CreateBotVersion, 202 success. Fixture lex-models-v2-bot-version-alias-lifecycle, step task#13.
Cause 4 of 7: CreateBotAlias, 202 success. Fixture lex-models-v2-bot-version-alias-lifecycle, step task#15.
Cause 5 of 7: CreateBotAlias, 412 refusal — the error response is served with the wrong media type too. Fixture lex-models-v2-bot-version-alias-lifecycle, step task#17.
Cause 6 of 7: CreateUploadUrl, 200 success. Fixture lexv2-start-import-refusals, step task#1.
Cause 7 of 7: StartImport, 400 client error. Fixture lexv2-start-import-refusals, step task#2 (cluster also covers lexv2-start-import-refusals#task#3).

No open issue covers this. The open lexv2-models issues (20261127T130356Z-lexv2-models-describeslot-describeslottype-describeintent-still-serve-a, 20261129T002106Z-lexv2-models-describeimport-refuses-an-unknown-importid-with, 20261129T225513Z-lexv2-models-3-net-new-causes-listimports-answers) concern operation semantics and error text, carry none of these replay keys and never mention the response media type, so fixing them would not close these steps.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator_up=true, 113 steps, 70 passed). All 7 clusters report verdict=mismatch with expected_status == actual_status and the single diverging key $headers.content-type:

  detail: "$headers.content-type: value_mismatch (expected 'application/x-amz-json-1.1', got 'application/json')"

Per cause (operation | expected status -> actual status | fixture#step):
  UpdateIntent     | 200 -> 200 | lex-models-v2-bot-version-alias-lifecycle#task#10
  BuildBotLocale   | 202 -> 202 | lex-models-v2-bot-version-alias-lifecycle#task#11
  CreateBotVersion | 202 -> 202 | lex-models-v2-bot-version-alias-lifecycle#task#13
  CreateBotAlias   | 202 -> 202 | lex-models-v2-bot-version-alias-lifecycle#task#15
  CreateBotAlias   | 412 -> 412 | lex-models-v2-bot-version-alias-lifecycle#task#17
  CreateUploadUrl  | 200 -> 200 | lexv2-start-import-refusals#task#1
  StartImport      | 400 -> 400 | lexv2-start-import-refusals#task#2 (+ #task#3)

Expected (AWS, as recorded on every Lex Models V2 response regardless of status): Content-Type: application/x-amz-json-1.1
Actual (emulator, on every one of these responses): Content-Type: application/json

Model evidence: smithy_query service_info on services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/smithy-model/com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2.json -> {"service": "LexModelBuildingServiceV2", "version": "2020-08-07", "protocols": ["restJson1"], "sdk_id": "Lex Models V2", "endpointPrefix": "models-v2-lex"}. No mediaType trait constrains these outputs, so the recorded header is the only statement of the requirement.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Representative: fixture lex-models-v2-bot-version-alias-lifecycle, step task#10 — an UpdateIntent call against the lexv2-models endpoint. The call succeeds with HTTP 200 and the expected JSON body.
3. Inspect the response headers: Content-Type is `application/json`; AWS's recording for the same step has `application/x-amz-json-1.1`.
4. Repeat with the other six bundled steps to see the same header on 202 responses (BuildBotLocale task#11, CreateBotVersion task#13, CreateBotAlias task#15), on a 412 refusal (CreateBotAlias task#17), on a 200 CreateUploadUrl (lexv2-start-import-refusals#task#1) and on a 400 StartImport refusal (lexv2-start-import-refusals#task#2) — confirming the media type is wrong on both the success and the error branch of the serializer.
5. After the fix, re-replay the representative step and every fixture#step listed in trace_ids; all seven must match on $headers.content-type.
