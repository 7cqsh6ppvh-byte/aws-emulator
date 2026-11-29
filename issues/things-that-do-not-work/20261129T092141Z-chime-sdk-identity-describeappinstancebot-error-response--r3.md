Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 0ead0de7cab5d2fa7e5d9c13b0540f25edebc462

# DescribeAppInstanceBot never serves the modelled NotFoundException it alone declares

_Filed: 2026-11-29T09:21:41Z_
_Operation: DescribeAppInstanceBot | Class: error-response_

> _Note: this issue was identified against the code base at commit `0ead0de7cab5d2fa7e5d9c13b0540f25edebc462`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

DescribeAppInstanceBot is the ONLY operation in this model that declares `NotFoundException` (HTTP 404), whose documented trigger is "One or more of the resources in the request does not exist in the system." The handler never constructs it: every `AppInstanceBotArn` that resolves to no bot — including the plain case of a bot id the live parent `AppInstance` never minted — is answered with `ForbiddenException` (403, `Code` `Forbidden`), and the handler's own comment states the 404 case is deliberately collapsed into the 403. The generated error enum therefore carries a `NotFoundException` variant that no code path can ever produce, so the one shape the model attaches to this operation to report an absent bot is dead.

This also diverges from the rule the rest of this crate states for an absent resource. Ten sibling handlers carry the same comment — "This operation models no 404 shape, so an ARN that never named a user is refused with the modelled `BadRequestException` carrying the `NotFound` error code" — i.e. the crate's own rule is that the absence class is used, and the `BadRequestException`/`NotFound` substitute is chosen only *because* no 404 shape is modelled. For DescribeAppInstanceBot the premise of that rule is false (a 404 shape IS modelled), yet this handler neither serves the 404 nor the crate's `BadRequestException`/`NotFound` substitute: it serves 403 for both arms of `UnresolvedArn`, unlike every sibling describe/list/update in the crate. A client that branches on the error class cannot tell "this bot does not exist" from "you may not make this request" on the one operation whose model distinguishes them.

## Evidence

Model (smithy_query query="operation" operation="DescribeAppInstanceBot"): errors include `{"shape": "NotFoundException", "errorKind": "client", "httpError": 404}`; smithy_query query="shape" shape="NotFoundException" → doc: "<p>One or more of the resources in the request does not exist in the system.</p>". The same sentence is reproduced in the handler's own modelled-contract header, services/.../src/ops/describe_app_instance_bot.rs:61-62: "//! * `NotFoundException` (HTTP 404) — One or more of the resources in the request does not\n//!   exist in the system." and the variant exists at describe_app_instance_bot.rs:88: "    NotFoundException(NotFoundException),".

The handler never uses it — services/.../src/ops/describe_app_instance_bot.rs:165-177:
"        // The refusal therefore does NOT depend on\n        // [`crate::state::UnresolvedArn`](crate::state::UnresolvedArn): the arm for an\n        // ARN at or under a DELETED `AppInstance` and the arm for one that never named a\n        // bot mint the same answer, so neither is distinguished here.\n        let Some(record) = state.bot(&input.app_instance_bot_arn) else {\n            return Err(\n                DescribeAppInstanceBotErrorModeled::ForbiddenException(ForbiddenException {\n                    code: Some(\"Forbidden\".to_string()),\n                    message: Some(crate::state::FORBIDDEN_REQUEST_MESSAGE.to_string()),\n                })\n                .into(),\n            );\n        };"
`grep -r NotFoundException services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/ops` matches only the doc line 61 and the enum variant line 88 — no construction site.

The crate's own stated rule for an absent resource, which exists only because no 404 is modelled — services/.../src/ops/describe_app_instance_user.rs:164-166: "// This operation models no 404 shape, so an ARN that never named a user\n// is refused with the modelled `BadRequestException` carrying the\n// `NotFound` error code." (the identical comment appears in describe_app_instance.rs:165-167, list_app_instance_users.rs:173-175, list_app_instance_bots.rs:174-176, list_app_instance_admins.rs:184-186, update_app_instance.rs:175-178, put_app_instance_retention_settings.rs:173-175, get_app_instance_retention_settings.rs:173-175, delete_app_instance.rs:212-214, deregister_app_instance_user_endpoint.rs:193-195).

Test coverage: services/.../tests/all/app_instance_bot_description.rs pins the current 403 and names the 404 "the class this read must never serve" (line 1411) with a non-disclosure rationale (lines 10-13, 1434-1441) — that rationale is the crate's own choice, not anything the model says, and it is what the model's declaration of `NotFoundException` on this one operation contradicts. Fixing this requires updating that test's expectation for the resolvable-parent/absent-bot rows.

## Steps to Reproduce

1. CreateAppInstance (POST /app-instances) and keep the returned AppInstanceArn.
2. GET /app-instance-bots/<AppInstanceArn>%2Fbot%2Fnever-minted — an AppInstanceBotArn under a LIVE app instance that no bot was ever created under.
3. Observe 403 with x-amzn-errortype: ForbiddenException, Code "Forbidden", message "You are not allowed to make this request."
4. Expected per the model: the `NotFoundException` (HTTP 404) this operation alone declares, documented as "One or more of the resources in the request does not exist in the system."
5. Confirm the shape is unreachable: grep NotFoundException in src/ops/ — it appears only in the doc header and in the generated enum variant, never constructed.
