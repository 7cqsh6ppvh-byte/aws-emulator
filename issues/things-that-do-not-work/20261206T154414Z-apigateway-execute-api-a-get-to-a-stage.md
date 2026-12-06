Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway.deleting-one-stage-leaves-a-sibling-stage-of-the-same-deployment-serving
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway.deleting-one-stage-leaves-a-sibling-stage-of-the-same-deployment-serving|run#33|AssertionError|assert (gone[0], _body(gone[2])) == (403, {"message": "Forbidden"}), (
Issue-Commit: bc3521674eadf630f96cd30b395a04feaa334b4d

# apigateway execute-api: a GET to a stage of a DELETED REST API answers 404 {"message":"Not Found"} instead of 403 {"message":"Forbidden"}

> _Note: this issue was identified against the code base at commit `bc3521674eadf630f96cd30b395a04feaa334b4d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteRestApi

## Description
One net-new root cause.

Cause 1 of 1: after DeleteRestApi, the deployed execute-api invoke URL of a stage that belonged to the deleted API answers HTTP 404 with the JSON body {"message":"Not Found"}; AWS answers HTTP 403 with {"message":"Forbidden"}. Failing check id: apigateway.deleting-one-stage-leaves-a-sibling-stage-of-the-same-deployment-serving.

AWS: recorded behavior only — the execute-api data plane is not described by the API Gateway control-plane Smithy model (smithy_query on the apigateway model covers DeleteRestApi/DeleteStage and their control-plane errors, not the invoke endpoint's gateway responses). The recording shows that once the REST API itself is gone, the execute-api front door no longer recognises the API id at all and refuses the request as a whole-endpoint refusal: status 403, body exactly {"message":"Forbidden"}. That body is entirely fixed text — the single member `message` with the literal value `Forbidden`; it carries no request- or state-derived values at all. This is the same refusal AWS already produces for a deleted STAGE of a still-existing API, and the emulator does produce 403/{"message":"Forbidden"} for that stage-level case in this very check (the earlier DeleteStage assertion passes), so only the deleted-API path diverges.

Emulator: the same URL answers status 404 with body {"message":"Not Found"} — the wrong status class (404 instead of 403) and the wrong fixed message text (`Not Found` instead of `Forbidden`). Replay output: `AssertionError: GET on the deleted API's stage: expected (403, {'message': 'Forbidden'}), got (404, '{"message":"Not Found"}')`.

Why: a client cannot distinguish "this API/stage is not yours to call" from "this path does not exist on an API that is live". AWS deliberately hides the existence of an unknown API id behind 403 Forbidden, and reserves 404 for other conditions; SDKs, CDN/WAF rules, retry and alarm logic, and tests that assert the documented Forbidden gateway response on a torn-down API all take the wrong branch. Teardown-then-verify flows (the common "the endpoint is really gone" assertion) fail against the emulator while passing against AWS.

Fix: the execute-api data-plane front door's API-id/stage resolution in the apigateway service crate — the routing step that maps an incoming invoke host/path to a deployed stage. When the API id resolves to no (or a deleted) REST API, it must emit the same gateway refusal already used for an unresolvable stage: 403 with body {"message":"Forbidden"} (and the matching x-amzn-ErrorType/Content-Type handling of that gateway response), rather than falling through to the generic 404 Not Found route-miss response.

Traces: apigateway.deleting-one-stage-leaves-a-sibling-stage-of-the-same-deployment-serving (final assertion, after DeleteRestApi).

## Evidence
Check: apigateway.deleting-one-stage-leaves-a-sibling-stage-of-the-same-deployment-serving (verdict: mismatch)

Replay error:
  File "check_apigateway_deleting_one_stage_leaves_a_sibling_stage_of_the_same_deployment_serving.py", line 247, in run
    assert (gone[0], _body(gone[2])) == (403, {"message": "Forbidden"})
  AssertionError: GET on the deleted API's stage: expected (403, {'message': 'Forbidden'}), got (404, '{"message":"Not Found"}')

Expected (AWS, as recorded): HTTP 403, body {"message": "Forbidden"} — fixed text, no variable parts.
Actual (emulator):          HTTP 404, body {"message": "Not Found"}.

Control-plane assertions in the same check all pass: GetRestApi after DeleteRestApi raises NotFoundException/404 with "Invalid API identifier specified <account>:<api-id>", GetStage raises NotFoundException/404 "Invalid stage identifier specified", GetStages lists only the surviving stage, and the stage-level refusal (403 {"message":"Forbidden"} after DeleteStage) is already correct. The divergence is isolated to the data-plane refusal for a deleted API id.

## Steps to Reproduce
1. CreateRestApi (REGIONAL), create a child resource `/status`, and wire a MOCK GET method with a 200 integration response.
2. CreateDeployment, then CreateStage twice on that one deployment (two sibling stage names).
3. GET https://{api-id}.execute-api.{region}.../{stage}/status on both stages and confirm 200.
4. DeleteStage on one stage; poll its invoke URL until it stops serving — observe 403 {"message":"Forbidden"} (this part matches AWS).
5. DeleteRestApi on the API.
6. Poll the SURVIVING stage's invoke URL until it stops serving.
   Expected: HTTP 403 with body {"message":"Forbidden"}.
   Actual:   HTTP 404 with body {"message":"Not Found"}.
