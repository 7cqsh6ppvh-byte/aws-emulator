Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.create-and-update-alias-qualifier-condition-needs-name-and-every-version stepfunctions.create-state-machine-request-tags-evaluated-as-resource-tag stepfunctions.create-with-tags-implicitly-requires-tagresource-permission stepfunctions.denied-states-action-names-resource-by-api-category stepfunctions.explicit-deny-blocks-every-states-api stepfunctions.iam-resource-prefix-on-activity-grants-activity-ops-and-matching-token stepfunctions.iam-resource-prefix-on-execution-grants-execution-ops-not-start stepfunctions.iam-resource-prefix-on-state-machine-scopes-sm-ops-not-executions stepfunctions.publish-state-machine-version-permission-denied-on-create-and-update stepfunctions.request-tag-and-tag-keys-conditions-deny-forbidden-tag-mutations stepfunctions.resource-tag-condition-denies-tagged-activity-state-machine-and-its-executions stepfunctions.sfn-create-activity-resource-policy-on-future-arn stepfunctions.sfn-create-state-machine-resource-policy-on-future-arn stepfunctions.sfn-create-state-machine-without-passrole-grant-is-denied stepfunctions.sfn-service-level-only-actions-succeed-resource-scoped-actions-denied stepfunctions.sfn-update-state-machine-with-an-unpassable-role-is-denied stepfunctions.statemachinequalifier-condition-restricts-qualifier-value-not-its-absence stepfunctions.stopexecution-implicit-vs-explicit-deny-message-suffix
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.create-and-update-alias-qualifier-condition-needs-name-and-every-version|run#16|AssertionError|assert message == (
Issue-Key: stepfunctions.create-state-machine-request-tags-evaluated-as-resource-tag|run#19|AssertionError|assert (code, message) == expected, (
Issue-Key: stepfunctions.create-with-tags-implicitly-requires-tagresource-permission|run#17|AssertionError|assert (code, message) == denied(bad_sm_arn, session_arn_a), (
Issue-Key: stepfunctions.denied-states-action-names-resource-by-api-category|expect#16|AssertionError|assert message == expected, f"{op}: message was {message!r}, expected {expected!r}"
Issue-Key: stepfunctions.explicit-deny-blocks-every-states-api|run#20|AssertionError|assert message == expected, f"{op}: message was {message!r}, expected {expected!r}"
Issue-Key: stepfunctions.iam-resource-prefix-on-activity-grants-activity-ops-and-matching-token|_access_denied#36|AssertionError|assert actual_message == expected, (
Issue-Key: stepfunctions.iam-resource-prefix-on-execution-grants-execution-ops-not-start|_access_denied#36|AssertionError|assert actual_message == expected, (
Issue-Key: stepfunctions.iam-resource-prefix-on-state-machine-scopes-sm-ops-not-executions|_access_denied#31|AssertionError|assert actual_message == expected, (
Issue-Key: stepfunctions.publish-state-machine-version-permission-denied-on-create-and-update|run#12|AssertionError|assert message == expected, f"create publish=true: unexpected message {message!r}"
Issue-Key: stepfunctions.request-tag-and-tag-keys-conditions-deny-forbidden-tag-mutations|run#17|AssertionError|assert (code, message) == denied("states:CreateStateMachine", bad_sm_arn), (
Issue-Key: stepfunctions.resource-tag-condition-denies-tagged-activity-state-machine-and-its-executions|run#18|AssertionError|assert (code, message) == denied("states:DescribeActivity", tagged_act_arn), (
Issue-Key: stepfunctions.sfn-create-activity-resource-policy-on-future-arn|_expect_denied_by_name#20|AssertionError|assert message == expected, f"expected message {expected!r}, got {message!r}"
Issue-Key: stepfunctions.sfn-create-state-machine-resource-policy-on-future-arn|_expect_denied_by_name#21|AssertionError|assert message == expected, f"expected message {expected!r}, got {message!r}"
Issue-Key: stepfunctions.sfn-create-state-machine-without-passrole-grant-is-denied|run#14|AssertionError|assert error.get("Message") == expected_message, (
Issue-Key: stepfunctions.sfn-service-level-only-actions-succeed-resource-scoped-actions-denied|run#29|AssertionError|assert message == expected, f"expected message {expected!r}, got {message!r}"
Issue-Key: stepfunctions.sfn-update-state-machine-with-an-unpassable-role-is-denied|run#17|AssertionError|assert error.get("Message") == expected_message, (
Issue-Key: stepfunctions.statemachinequalifier-condition-restricts-qualifier-value-not-its-absence|run#20|AssertionError|assert message == (
Issue-Key: stepfunctions.stopexecution-implicit-vs-explicit-deny-message-suffix|run#25|AssertionError|assert implicit_message == prefix_implicit + " because no identity-based policy allows the " \
Issue-Commit: b5c8d20057e313d13283a931d21138c231bdd42e

# stepfunctions: every identity-based AccessDeniedException appends an authorization-details console trailer AWS does not send (1 cause, 18 checks)

> _Note: this issue was identified against the code base at commit `b5c8d20057e313d13283a931d21138c231bdd42e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStateMachine

## Description
Cause 1 of 1: the Step Functions authorization layer appends a trailing "authorization details" sentence to every identity-based AccessDeniedException message it serves, for both the implicit-deny and the explicit-deny wording, and for the iam:PassRole denial that CreateStateMachine/UpdateStateMachine raise. AWS's message ends at the denial sentence.

AWS: recorded behavior only — the Step Functions Smithy model (services/service-com-amazonaws-sfn-awsstepfunctions) models no AccessDeniedException shape at all (smithy_query shape=AccessDeniedException -> "shape not found", only KmsAccessDeniedException exists), so the refusal is the service framework's standard IAM authorization refusal: HTTP 403, error code `AccessDeniedException`, and the standard IAM-denial message. That message has exactly two forms and NOTHING after them:
  - implicit deny: `User: <caller-arn> is not authorized to perform: <action> on resource: <resource-arn> because no identity-based policy allows the <action> action`
  - explicit deny: `User: <caller-arn> is not authorized to perform: <action> on resource: <resource-arn> with an explicit deny in an identity-based policy`
Fixed text is everything outside the angle brackets, including the terminal word `action` / `policy`; the variable parts are <caller-arn> (the signing principal: the assumed-role session ARN or IAM user ARN of the request), <action> (the `states:`-prefixed action the request maps to, or `iam:PassRole` when a passed roleArn is the thing denied) and <resource-arn> (the ARN the action is authorized against — the state machine, activity, execution, or, for PassRole, the role being passed). No sentence, URL or id follows.

Emulator: it serves the correct status, code, action and resource, then appends a second sentence: `. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authz-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authz-id>`. The trailer is appended uniformly — after the implicit-deny form (`...allows the states:ListStateMachines action. Go to https://...`), after the explicit-deny form (`...with an explicit deny in an identity-based policy. Go to https://...`), and on the iam:PassRole denial surfaced through CreateStateMachine/UpdateStateMachine. The `<authz-id>` is a freshly minted per-request token, so the message is not even stable across replays. Observed across states:CreateStateMachine, states:UpdateStateMachine, states:CreateStateMachineAlias, states:UpdateStateMachineAlias, states:PublishStateMachineVersion, states:CreateActivity, states:DescribeActivity, states:DescribeStateMachine, states:DescribeExecution, states:ListStateMachines, states:StartExecution, states:StopExecution, states:TagResource and iam:PassRole — i.e. one shared message builder, not per-operation handlers.

Why: the AccessDeniedException message is part of the contract. A client, CLI assertion, log scraper or policy-debugging tool that compares the denial message against AWS's wording sees a message that never matches; one that parses the message to tell an implicit deny (`because no identity-based policy allows ...`) from an explicit deny (`with an explicit deny in an identity-based policy`) now has to tolerate an unspecified trailing clause, and because the trailer embeds a per-request id the text changes on every call, breaking any equality or snapshot comparison. The trailer also advertises a `GetRequestAuthorizationDetails` API and a console authorization-details page that this emulator does not serve, so following the remediation hint leads nowhere.

Fix: the shared denial-message builder in the Step Functions service's IAM authorization/refusal path (the component that formats AccessDeniedException for states: actions and for the iam:PassRole check performed by CreateStateMachine/UpdateStateMachine) must terminate the message at the denial sentence and emit no authorization-details trailer; it must not mint or attach an authorization id. The status (403) and code (AccessDeniedException) are already correct and need no change.

Related already-open issues report the same trailer from other service buckets and do NOT cover these checks: 20261129T234638Z-iam-stepfunctions-every-states-accessdeniedexception-appends-the-authorization.md, 20261129T232148Z-events-lambda-s3-stepfunctions-the-states-accessdeniedexception-appends.md, 20261129T231503Z-lambda-sqs-stepfunctions-the-startexecution-accessdeniedexception-message-appends.md, 20261129T231503Z-events-lambda-sqs-stepfunctions-the-startexecution-accessdeniedexception-message.md, 20261126T120630Z-iam-the-identity-based-accessdenied-message-for-an.md and 20261126T141645Z-iam-2-net-new-causes-the-accessdenied-authorization.md. This issue carries the 18 `stepfunctions`-service checks none of them owns.

Traces: the 18 failing behavioral checks listed in trace_ids, all under the suite's `### stepfunctions` heading.

## Evidence
Representative diffs (expected = AWS, got = emulator); the only difference in every one is the appended trailer.

1) stepfunctions.denied-states-action-names-resource-by-api-category — states:ListStateMachines, implicit deny:
  expected: 'User: arn:aws:sts::<acct>:assumed-role/<role>/<session> is not authorized to perform: states:ListStateMachines on resource: arn:aws:states:<region>:<acct>:stateMachine:* because no identity-based policy allows the states:ListStateMachines action'
  got:      '...allows the states:ListStateMachines action. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authz-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authz-id>'

2) stepfunctions.explicit-deny-blocks-every-states-api — states:ListStateMachines, explicit deny:
  expected: '... on resource: arn:aws:states:<region>:<acct>:stateMachine:* with an explicit deny in an identity-based policy'
  got:      '... with an explicit deny in an identity-based policy. Go to https://<region>.console.aws.amazon.com/iam/home?...#/authorization-details/<authz-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authz-id>'

3) stepfunctions.sfn-create-state-machine-without-passrole-grant-is-denied — the denial is on iam:PassRole raised by CreateStateMachine:
  expected: 'User: <session-arn> is not authorized to perform: iam:PassRole on resource: arn:aws:iam::<acct>:role/<target-role> because no identity-based policy allows the iam:PassRole action'
  got:      same, plus '. Go to https://... GetRequestAuthorizationDetails API with the following authorization id: <authz-id>'

4) stepfunctions.sfn-update-state-machine-with-an-unpassable-role-is-denied — iam:PassRole, explicit-deny form, same trailer appended.

5) stepfunctions.create-state-machine-request-tags-evaluated-as-resource-tag / request-tag-and-tag-keys-conditions-deny-forbidden-tag-mutations / resource-tag-condition-denies-tagged-activity-state-machine-and-its-executions / create-with-tags-implicitly-requires-tagresource-permission — explicit-deny form on states:CreateStateMachine, states:TagResource and states:DescribeActivity, same trailer appended; the expected (code, message) tuple matches on code 'AccessDeniedException' and differs only by the trailer.

6) stepfunctions.create-and-update-alias-qualifier-condition-needs-name-and-every-version / statemachinequalifier-condition-restricts-qualifier-value-not-its-absence / publish-state-machine-version-permission-denied-on-create-and-update / stopexecution-implicit-vs-explicit-deny-message-suffix / sfn-service-level-only-actions-succeed-resource-scoped-actions-denied / sfn-create-activity-resource-policy-on-future-arn / sfn-create-state-machine-resource-policy-on-future-arn / iam-resource-prefix-on-activity-grants-activity-ops-and-matching-token / iam-resource-prefix-on-execution-grants-execution-ops-not-start / iam-resource-prefix-on-state-machine-scopes-sm-ops-not-executions — same single difference on states:CreateStateMachineAlias, states:UpdateStateMachineAlias, states:StartExecution, states:StopExecution, states:DescribeStateMachine, states:CreateActivity, states:DescribeActivity and states:DescribeExecution.

Note the <authz-id> differs on every call (e.g. one run produced 95kp923kyo6o3qr7iy5295orz for CreateStateMachineAlias and d62pi4179rr38vgo0qnh9txv3 for ListStateMachines), so the emulated message is not reproducible even against itself. The per-run ids and account/region/name values above are placeholders filled from the request; they are not part of the required message.

## Steps to Reproduce
1. Create an IAM role/user whose policy does not allow a states: action (implicit deny), assume it, and call that Step Functions operation — e.g. ListStateMachines, DescribeStateMachine, DescribeExecution, DescribeActivity, StartExecution, StopExecution, PublishStateMachineVersion, CreateStateMachineAlias.
2. Read ClientError.response['Error']['Message'].
   Expected: the message ends with '... because no identity-based policy allows the <action> action'.
   Actual: an extra sentence follows: '. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <id>'.
3. Repeat with a policy carrying an explicit Deny (or a Deny keyed on aws:RequestTag/aws:ResourceTag/states:StateMachineQualifier) for the same action.
   Expected: the message ends with '... with an explicit deny in an identity-based policy'.
   Actual: the same trailer is appended.
4. Call CreateStateMachine (or UpdateStateMachine) with a roleArn the caller is not granted iam:PassRole for.
   Expected: '... is not authorized to perform: iam:PassRole on resource: <role-arn> because no identity-based policy allows the iam:PassRole action' (or the explicit-deny form), with nothing after it.
   Actual: the same trailer is appended.
5. Repeat step 2 twice and compare the two messages: the embedded authorization id differs between calls, so the message is not stable.
