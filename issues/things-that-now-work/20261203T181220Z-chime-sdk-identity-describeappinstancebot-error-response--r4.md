Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 2615ce6b7275b5b5cf9a6d367316d5148ad22adc

# DescribeAppInstanceBot never serves the NotFoundException its model declares for an absent bot

_Filed: 2026-12-03T18:12:20Z_
_Operation: DescribeAppInstanceBot | Class: error-response_

> _Note: this issue was identified against the code base at commit `2615ce6b7275b5b5cf9a6d367316d5148ad22adc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DescribeAppInstanceBot` is the ONLY operation of this 30-operation service whose model declares `NotFoundException` (HTTP 404), whose documented trigger is exactly "one or more of the resources in the request does not exist". The handler never constructs that shape: for every `AppInstanceBotArn` the store holds no bot under — including a bot id that was simply never minted under a LIVE parent instance, which is an absence and nothing else — it answers the modelled `ForbiddenException` (403) with `Code` `Forbidden` and the fixed forbidden sentence, and its own comment states that it "never reports absence, neither through the 404 its model declares nor through the `BadRequestException`/`NotFound` sentence".

Two sibling handlers in the same crate contradict that. `DeleteAppInstanceBot` and `UpdateAppInstanceBot` resolve the same kind of ARN through the crate's one unresolved-ARN rule and report the absence as `BadRequestException` + `Code` `NotFound` + "AppInstanceBot <arn> does not exist" — and each explains that choice by asserting that this operation DOES report the absence through its 404 shape. So within one crate: the two writes report an absent bot, each claiming the read reports it through the modelled 404, while the read reports no absence at all and serves 403. A client branching on the error shape is told "you may not make this request" by the read and "this bot does not exist" by the two writes for the identical ARN, and the one error shape the model added for this operation alone is dead code.

## Evidence

Smithy model (`smithy_query(query="operation",operation="DescribeAppInstanceBot")`) — the only operation of this service declaring it:
  `{"shape": "NotFoundException", "errorKind": "client", "httpError": 404}`
and `smithy_query(query="doc",shape="NotFoundException")`:
  "<p>One or more of the resources in the request does not exist in the system.</p>"
Also in the crate's own denormalised model, services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/OPERATIONS.md:108:
  "- **Errors:** `BadRequestException (HTTP 400)`, `ForbiddenException (HTTP 403)`, `NotFoundException (HTTP 404)`, ..."

The handler does the opposite — src/ops/describe_app_instance_bot.rs:168-182:
  "// This read therefore never reports absence, neither through the 404 its model
   // declares nor through the `BadRequestException`/`NotFound` sentence the
   // operations of this service that resolve an ARN through
   // [`crate::state::unresolved_arn_refusal`] serve: declaring an error shape is
   // permission to serve it, not a requirement, and this operation's refusal of an
   // unresolvable bot ARN is the permanent one.
   let Some(record) = state.bot(&input.app_instance_bot_arn) else {
       return Err(
           DescribeAppInstanceBotErrorModeled::ForbiddenException(ForbiddenException {
               code: Some(crate::state::FORBIDDEN_CODE.to_string()),
               message: Some(crate::state::FORBIDDEN_REQUEST_MESSAGE.to_string()),
           })"
`NotFoundException` is never named anywhere in this handler; `grep` over src/ops/describe_app_instance_bot.rs shows the shape only in the generated `DescribeAppInstanceBotErrorModeled` enum.

The two sibling bot-keyed handlers assert the opposite of what the read does:
- src/ops/delete_app_instance_bot.rs:205-214 — "// Which class an ARN this service holds no resource under earns ... is the crate's ONE unresolved-ARN rule ([`crate::state::unresolved_arn_refusal`]); all this handler adds is the variant of its OWN error enum for each class, **this operation modelling no 404 shape for the absence `crate::ops::describe_app_instance_bot` reports through the 404 shape its own model declares.**" followed by `crate::state::unresolved_arn_refusal(&state, crate::state::AddressedResource::AppInstanceBot, &input.app_instance_bot_arn)`.
- src/ops/update_app_instance_bot.rs:178-186 — "// of its OWN error enum for each class, **this operation modelling no 404 shape for the absence `crate::ops::describe_app_instance_bot` reports through the 404 shape its own model declares.**" followed by the same `unresolved_refusal(..., AddressedResource::AppInstanceBot, ...)` call.
The absence sentence those two serve comes from src/state/unresolved_arn.rs:116-118 (`format!("{} {arn} does not exist", addressed.shape_name())`) with `AddressedResource::AppInstanceBot` -> "AppInstanceBot" (src/state/unresolved_arn.rs:86-88, src/state.rs:895-900) — a variant the crate maintains specifically to name an absent bot.

Test coverage: the current 403 is pinned by tests/all/app_instance_bot_description.rs:7-14 ("every `AppInstanceBotArn` this service holds no live bot under is REFUSED the read itself, with the one modelled permanent refusal — 403 `ForbiddenException`, `Code` `Forbidden` ... so this read reports no absence") and its `expected_answer` helper at tests/all/app_instance_bot_description.rs:67-87, whose `UnresolvedAnswer::Absence { status, shape }` arm already exists and is used for the two writes. The stated reason there is the handler's own ("declaring an error shape is permission to serve it, not a requirement"), which is exactly what the quoted model text contradicts: the model binds this shape to this one operation and documents its trigger as the resource not existing.

## Steps to Reproduce

1. Create an AppInstance: `POST /app-instances` with `{"Name":"demo","ClientRequestToken":"tok-1"}` -> 201, note `AppInstanceArn`.
2. Create a bot under it: `POST /app-instance-bots` with that `AppInstanceArn`, a `Configuration` and `ClientRequestToken` -> 201, note `AppInstanceBotArn`.
3. Address a bot id the LIVE parent never minted: `GET /app-instance-bots/<AppInstanceArn>%2Fbot%2F00000000-0000-4000-8000-000000000000`.
4. Observe 403 `ForbiddenException`, `Code` `Forbidden`, `Message` "You are not allowed to make this request." — the modelled `NotFoundException` (404, documented trigger "One or more of the resources in the request does not exist in the system") is never served by this operation.
5. Send the same ARN to the two sibling bot operations — `DELETE /app-instance-bots/<same arn>` and `PUT /app-instance-bots/<same arn>` with `{"Name":"x","Metadata":""}` — and observe 400 `BadRequestException`, `Code` `NotFound`, `Message` "AppInstanceBot <arn> does not exist": the three bot-keyed operations disagree about the same absent ARN, and the two writes' own comments claim the read answers it with its 404 shape.
