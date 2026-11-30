Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__stepfunctions.http-task-role-without-retrieve-connection-credentials-rejected events__stepfunctions.http-task-string-body-with-connection-body-parameters-rejected
Issue-Key: events__stepfunctions.http-task-role-without-retrieve-connection-credentials-rejected|run#19|AssertionError|assert (got["status"], got.get("error"), got.get("cause")) == (
Issue-Key: events__stepfunctions.http-task-string-body-with-connection-body-parameters-rejected|run#19|AssertionError|assert (got["status"], got.get("error"), got.get("cause")) == (
Issue-Commit: 8a5b7165277527b672d96996e3f1339e41bae480

# events__stepfunctions: 2 causes — the HTTP Task's connection-credential AccessDenied and body-merge States.Runtime failures carry emulator-authored cause text instead of AWS's fixed sentences

> _Note: this issue was identified against the code base at commit `8a5b7165277527b672d96996e3f1339e41bae480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TestState

## Description
This issue carries 2 net-new root causes; neither failing check was marked ALREADY FILED or OWNED, so no OPEN issue carries their replay keys. Prior art (RESOLVED, and a resolved issue never covers a failing check): 20261127T115057Z-events-stepfunctions-4-causes-http-task-definitions-missing.md named both checks — its Cause 4 (an unauthorized role was not refused at all) and its Cause 3 (connection body parameters were not merged). Both of those are now served: the role IS refused and the object body IS merged with the connection's body parameters. What remains in both checks is the `cause` text Step Functions reports, which is the emulator's own sentence rather than AWS's. Both checks' status and error values are already correct, so each is purely a message divergence.

Cause 1 of 2: the HTTP Task failure for a role that may not retrieve the connection's credentials reports an IAM-style authorization sentence instead of AWS's fixed cause.
AWS: recorded behavior only for the text — Smithy com.amazonaws.sfn TestState returns status (TestExecutionStatus), error (SensitiveError, @length 0..256) and cause (SensitiveCause, @length 0..32768), and the ASL error names and cause strings for arn:aws:states:::http:invoke are not modeled. Recorded behavior: when the role passed to the HTTP Task does not allow events:RetrieveConnectionCredentials on the connection named in Authentication.ConnectionArn, TestState answers status="FAILED", error="Events.ConnectionResource.AccessDenied" and cause exactly "No permissions to call RetrieveConnectionCredentials on the connection resource." — that sentence is entirely fixed text with no interpolated principal, action, resource or account, and the call never reaches the API. Granting the action makes the same role succeed.
Emulator: status FAILED and error 'Events.ConnectionResource.AccessDenied' are correct, but the cause is the generic IAM denial template: "User: arn:aws:sts::<account>:assumed-role/<role>/<session> is not authorized to perform: events:RetrieveConnectionCredentials on resource: <connection arn> because no identity-based policy allows the events:RetrieveConnectionCredentials action" (the ARNs, role name and session id are per-run values; the invented part is the whole sentence shape).
Why: the cause string is the only machine-readable explanation an HTTP Task failure carries. A consumer matching AWS's fixed sentence — a Catch/Retry branch keyed on the cause, a log scraper, an operator runbook — does not match here, and the emulator's variant additionally leaks the assumed-role session ARN into a field AWS keeps constant.
Fix: the sfn HTTP Task's connection-authorization failure rendering (the cause it attaches beside error Events.ConnectionResource.AccessDenied) — emit AWS's fixed sentence rather than routing the IAM authorizer's generic denial message into it.
Traces: events__stepfunctions.http-task-role-without-retrieve-connection-credentials-rejected.

Cause 2 of 2: the States.Runtime failure for a non-object RequestBody beside connection body parameters reports a long explanatory sentence instead of AWS's fixed cause.
AWS: recorded behavior only for the text (same modeled surface as above). Recorded behavior: when the connection's InvocationHttpParameters carry BodyParameters and the task's RequestBody resolves to a STRING rather than a JSON object, TestState answers status="FAILED", error="States.Runtime" and cause exactly "Cannot merge connection body authorization parameters with request body." — again wholly fixed text — and no request is made; the same state with an object RequestBody succeeds and the API receives the task body merged with the connection's body parameters, the connection winning on a shared key.
Emulator: status FAILED and error 'States.Runtime' are correct, but the cause is the emulator's own prose: "the connection this task authenticates with sends body parameters with every invocation through it, and this task's 'RequestBody' is not an object, so it has no members for them to be added to and no request was made for it".
Why: same as Cause 1 — the failure is correctly detected but described in a sentence no AWS-validated client recognises, so cause-keyed handling and operator documentation diverge between AWS and the emulator.
Fix: the sfn HTTP Task request-assembly failure rendering (the cause attached beside error States.Runtime when connection body parameters cannot be merged into a non-object RequestBody) — emit AWS's fixed sentence.
Traces: events__stepfunctions.http-task-string-body-with-connection-body-parameters-rejected.

## Evidence
Cause 1 — Expected (AWS): (status, error, cause) == ("FAILED", "Events.ConnectionResource.AccessDenied", "No permissions to call RetrieveConnectionCredentials on the connection resource."). Actual (emulator): AssertionError: a role without events:RetrieveConnectionCredentials should be refused the connection; TestState answered 'FAILED', error 'Events.ConnectionResource.AccessDenied', cause 'User: arn:aws:sts::000000000000:assumed-role/sim2real-xsvc-role-0026ce534e04/cbbccdd78b234d048112cea529ad5ba9 is not authorized to perform: events:RetrieveConnectionCredentials on resource: arn:aws:events:us-west-2:000000000000:connection/sim2real-xsvc-conn-80b9f80235ec/18ecee7a-c521-9565-0000-000000000001 because no identity-based policy allows the events:RetrieveConnectionCredentials action'. (The account, role name, session id, connection name and uuid in that line are this run's values; the divergence is the sentence itself — AWS's cause interpolates nothing.) The preceding positive control, the no-leak check and the post-grant success all passed, so only the cause text diverges.

Cause 2 — Expected (AWS): (status, error, cause) == ("FAILED", "States.Runtime", "Cannot merge connection body authorization parameters with request body."). Actual (emulator): AssertionError: a string RequestBody beside connection body parameters should fail States.Runtime; TestState answered 'FAILED', error 'States.Runtime', cause "the connection this task authenticates with sends body parameters with every invocation through it, and this task's 'RequestBody' is not an object, so it has no members for them to be added to and no request was made for it". The object-body control (merged body with the connection's 'mode' winning, the API key seen once) passed before this assertion.

## Steps to Reproduce
Shared setup: lambda-backed REST API behind an API key that records the body and whether the key matched; events.CreateConnection(AuthorizationType=API_KEY) — for Cause 2 with InvocationHttpParameters.BodyParameters=[{Key:'mode',Value:<v1>},{Key:'origin',Value:<v2>}]; an HTTP Task state {Type:Task, Resource:'arn:aws:states:::http:invoke', Parameters:{ApiEndpoint:<url>, Method:'POST', Authentication:{ConnectionArn:<conn>}, RequestBody.$:'$' or '$.body'}}.

Cause 1:
1. iam.CreateRole trusted by states.amazonaws.com allowing states:InvokeHTTPEndpoint and secretsmanager:GetSecretValue/DescribeSecret on events!connection/<conn>/* but NOT events:RetrieveConnectionCredentials.
2. sfn.TestState(definition=<the state>, roleArn=<that role>, input={"ref":<nonce>}) — AWS: FAILED / Events.ConnectionResource.AccessDenied / "No permissions to call RetrieveConnectionCredentials on the connection resource."; emulator: the IAM-style sentence above.
3. iam.PutRolePolicy adding events:RetrieveConnectionCredentials on the connection and TestState again — succeeds in both, confirming only the cause text diverges.

Cause 2:
1. Role allowing states:InvokeHTTPEndpoint, events:RetrieveConnectionCredentials on the connection and the secret reads.
2. sfn.TestState with input {"body": {"mode":"from-task", "order":{...}}} — SUCCEEDED, the API receives the task body merged with the connection's BodyParameters (connection's 'mode' winning).
3. sfn.TestState with input {"body": "ref=<nonce>"} (a STRING body) — AWS: FAILED / States.Runtime / "Cannot merge connection body authorization parameters with request body." and nothing reaches the API; emulator: the same status and error with the emulator-authored cause above.
