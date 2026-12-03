Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: chime-sdk-identity.describe-app-instance-bot-not-found-rejected
Issue-Shape-Id: com.amazonaws.chimesdkidentity#ChimeIdentityService
Issue-Key: chime-sdk-identity.describe-app-instance-bot-not-found-rejected|run#6|AssertionError|assert error["Code"] == "ForbiddenException", f"expected ForbiddenException, got {error!r}"
Issue-Commit: e7a0b9191a0da770aa5464ccc885850f13973895

# DescribeAppInstanceBot refuses a well-formed AppInstanceBotArn naming no bot with 404 NotFoundException instead of AWS's 403 ForbiddenException

> _Note: this issue was identified against the code base at commit `e7a0b9191a0da770aa5464ccc885850f13973895`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAppInstanceBot

## Description
REOPENS 20261125T110145Z-chime-sdk-identity-describeappinstancebot-answers-404-notfoundexception-for-a-well-formed.md: its fix left the call refused.

Cause 1 of 1: DescribeAppInstanceBot still refuses a syntactically valid AppInstanceBotArn that names no bot under a LIVE AppInstance, but with the wrong refusal class, status and message — it reports absence (404 NotFoundException, with the addressed ARN echoed back) where AWS refuses the read itself (403 ForbiddenException, naming nothing). Failing check: chime-sdk-identity.describe-app-instance-bot-not-found-rejected.

The handler currently carries the opposite rule from the one the recording pins, and does so deliberately: the comment at services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/ops/describe_app_instance_bot.rs:154-166 states that a bot this service does not hold "is reported as absent through that shape" because the operation's model attaches a 404, and reserves the 403 for an ARN under a DELETED AppInstance. That rule was adopted from the model-only reading filed as the now-fixed static issue 20261129T092141Z-chime-sdk-identity-describeappinstancebot-error-response--r3.md ("DescribeAppInstanceBot never serves the modelled NotFoundException it alone declares"). The model declares BOTH classes on this operation, so it cannot decide between them; the recording can and does, and it says 403 ForbiddenException for the live-parent/absent-bot case. The r3 reading is therefore the regression: serving the modelled 404 here is not required by the model and is contradicted by recorded behavior. Any fix must keep the NeverExisted arm refusing with ForbiddenException and update the test rows in services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/tests/all/app_instance_bot_description.rs that currently pin a 404 for a resolvable parent with an absent bot.

AWS: recorded behavior only for the choice between the two modelled classes. Smithy (model_path services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/smithy-model/com-amazonaws-chimesdkidentity-chimeidentityservice.json): DescribeAppInstanceBot = GET /app-instance-bots/{AppInstanceBotArn}, success 200, output AppInstanceBot; errors BadRequestException (client, 400), ForbiddenException (client, 403), NotFoundException (client, 404), UnauthorizedClientException (401), ThrottledClientException (429), ServiceFailureException (500), ServiceUnavailableException (503). Input member AppInstanceBotArn: target ChimeArn, @required, @httpLabel, @length 5..1600, @pattern ^arn:[a-z0-9-\.]{1,63}:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:[^/].{0,1023}$ — the ARN under test satisfies both, so no input validation is at issue and BadRequestException is correctly not served. The recording settles the class: for a well-formed AppInstanceBotArn under a live AppInstance that names no bot, Chime SDK Identity answers HTTP 403 with Code "ForbiddenException" and Message "You are not allowed to make this request." That whole sentence is FIXED text — it interpolates nothing from the request or from state and never names the addressed ARN. The refusal is per-resource, not a credential failure: in the same check DescribeAppInstance on the parent answers 200 and ListAppInstanceBots on the parent answers 200 with no such bot.

Emulator: HTTP 404 with Code "NotFoundException" and Message "AppInstanceBot <AppInstanceBotArn> does not exist" — fixed text "AppInstanceBot " + " does not exist" wrapped around one variable part, the AppInstanceBotArn copied verbatim out of the request path. (The account id, instance id and bot id inside the recorded ARN are per-run values, not part of the requirement.) The 403 is reached only when the parent AppInstance has been deleted.

Why: a client branching on the error class takes the opposite branch. 404/NotFoundException reads as "the call was permitted, the resource is absent", so a caller probing for a bot treats the answer as authoritative absence and proceeds into create/retry logic; against AWS the same call yields 403/ForbiddenException, which SDK error handling and IAM-aware retry and alarm logic classify as an authorization refusal and never as absence. It is also an information-disclosure divergence AWS avoids on purpose: the emulator confirms and echoes an ARN AWS says nothing about, so bot ARNs are enumerable against the emulator and not against AWS.

Fix: the absence arm of the DescribeAppInstanceBot handler's refusal selection — the UnresolvedArn::NeverExisted arm must refuse with the modelled ForbiddenException carrying the crate's existing forbidden-request message constant, identical to the sibling DeletedAppInstance arm, so an unresolvable bot ARN is refused the same way however it came to be unresolvable. The ARN-interpolating "AppInstanceBot ... does not exist" sentence must not be served by this operation at all, and the handler comment asserting the model-driven absence rule must change with it.

Traces: chime-sdk-identity.describe-app-instance-bot-not-found-rejected. Code citations: services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/ops/describe_app_instance_bot.rs lines 154-192 (the two-arm refusal on the bot-lookup miss, with the NeverExisted arm minting NotFoundException at lines 181-190), and the helper plus message constant in services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/state.rs (unresolved_arn, the UnresolvedArn enum, FORBIDDEN_REQUEST_MESSAGE).

## Evidence
Failing check: chime-sdk-identity.describe-app-instance-bot-not-found-rejected (verdict: mismatch; group "overly-permissive"; tags axis:rejection, cap:c1, concern:negative-classes, plane:control). This check is NOT marked ALREADY FILED and NOT marked OWNED by any open issue in the replay report.

Assertion that failed, from the replay output:
    assert error["Code"] == "ForbiddenException", f"expected ForbiddenException, got {error!r}"
    AssertionError: expected ForbiddenException, got {'Message': 'AppInstanceBot arn:aws:chime:us-east-1:<account>:app-instance/<instance-id>/bot/<bot-id> does not exist', 'Code': 'NotFoundException'}

Expected (AWS, as the check pins it): HTTP 403; Code "ForbiddenException"; Message "You are not allowed to make this request." — the entire sentence is fixed text, with no interpolation from the request or from state and no mention of the addressed ARN.

Actual (emulator): HTTP 404; Code "NotFoundException"; Message "AppInstanceBot <AppInstanceBotArn> does not exist" — fixed text "AppInstanceBot "/" does not exist" around one variable part taken verbatim from the request path.

The check's two controls both PASS, which localises the divergence to the refusal class/status/message alone: ListAppInstanceBots on the parent AppInstanceArn lists no bot with that ARN, and DescribeAppInstance on the parent AppInstanceArn answers 200 with that AppInstanceArn — the same credentials plainly can make requests against this instance, so AWS's 403 here is a per-resource refusal, not an auth failure.

Regression lineage: the fixed issue 20261125T110145Z-chime-sdk-identity-describeappinstancebot-answers-404-notfoundexception-for-a-well-formed.md carries this exact check as its replay key and required the 403; the later fixed static issue 20261129T092141Z-chime-sdk-identity-describeappinstancebot-error-response--r3.md argued from the model alone that the declared NotFoundException must be reachable, and the handler now serves that 404 again, re-breaking the check. Current source, services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/ops/describe_app_instance_bot.rs:167-191:
    let Some(record) = state.bot(&input.app_instance_bot_arn) else {
        return Err(match state.unresolved_arn(&input.app_instance_bot_arn) {
            crate::state::UnresolvedArn::DeletedAppInstance => ... ForbiddenException { code: Some("Forbidden"), message: Some(crate::state::FORBIDDEN_REQUEST_MESSAGE) } ...
            crate::state::UnresolvedArn::NeverExisted => ... NotFoundException { code: Some("NotFound"), message: Some(format!("AppInstanceBot {} does not exist", input.app_instance_bot_arn)) } ...
        });
    };
The correct text already exists in the crate as state.rs's FORBIDDEN_REQUEST_MESSAGE = "You are not allowed to make this request.", which the sibling arm uses.

## Steps to Reproduce
1. Address Chime SDK Identity's control plane in us-east-1. POST /app-instances with a Name, Metadata "" and a fresh ClientRequestToken; keep the returned AppInstanceArn.
2. Build a well-formed but non-existent bot ARN under that LIVE instance: <AppInstanceArn>/bot/<a fresh UUID>. Create no bot.
3. GET /app-instance-bots/<that ARN> (DescribeAppInstanceBot).
   Expected (AWS): HTTP 403, body Code "ForbiddenException", Message "You are not allowed to make this request." — the ARN is not mentioned.
   Actual (emulator): HTTP 404, body Code "NotFoundException", Message "AppInstanceBot <that ARN> does not exist".
4. Controls that already behave correctly and must keep doing so: GET /app-instances/<AppInstanceArn>/bots lists no bot with that ARN, and GET /app-instances/<AppInstanceArn> answers 200 with that AppInstanceArn.
5. Contrast with the arm that is already right: DELETE /app-instances/<AppInstanceArn>, then repeat step 3 — the emulator answers 403 ForbiddenException "You are not allowed to make this request." AWS answers that same 403 in BOTH cases.
6. Re-replay chime-sdk-identity.describe-app-instance-bot-not-found-rejected to confirm the fix; also update the 404-pinning rows for a live parent with an absent bot in services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/tests/all/app_instance_bot_description.rs.
