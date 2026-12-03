Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events.put-permission-same-statement-id-replaces-and-remove-all-clears-policy
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events.put-permission-same-statement-id-replaces-and-remove-all-clears-policy|run#12|AssertionError|assert acct["Principal"] == {"AWS": _SECOND_PRINCIPAL}, (
Issue-Commit: d8ecd10d30704d509013a9432e66d320a5428c3b

# events PutPermission stores an account-id Principal as arn:aws:iam::<account>:root, so DescribeEventBus reports a Principal AWS never put there

> _Note: this issue was identified against the code base at commit `d8ecd10d30704d509013a9432e66d320a5428c3b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutPermission

## Description
Cause 1 of 1: an account-id grant installed by PutPermission is rendered into the event bus resource policy as an IAM root-user ARN instead of the bare 12-digit account id the request carried.

AWS: Smithy (services/service-com-amazonaws-eventbridge-awsevents/smithy-model/com-amazonaws-eventbridge-awsevents.json) — PutPermission.Principal targets `Principal`, @length(min 1, max 12), @pattern `^(\d{12}|\*)$`, documented as "The 12-digit Amazon Web Services account ID that you are permitting to put events to your default event bus. Specify \"*\" to permit any account...". The length cap of 12 means the member can only ever hold a bare account id or `*` — no ARN form can be supplied. The grant becomes one statement of the bus's resource policy, which DescribeEventBus returns in `Policy`; the recorded behavior is that that statement's `Principal` is `{"AWS": "<the value the request supplied in Principal>"}` — the bare 12-digit account id, verbatim — while a `*` grant is stored as the bare string `"*"` (the `*` arm still matches in the emulator, so only the account-id arm diverges). The call itself succeeds (HTTP 200, no error code) in both AWS and the emulator, so this is purely a representation divergence in the stored/returned policy document.

Emulator: for the same request, DescribeEventBus(Name=<bus>)["Policy"] comes back with that statement's Principal as `{"AWS": "arn:aws:iam::<account id>:root"}` — the supplied account id expanded into a root-user ARN. Replay evidence: `AssertionError: the replaced statement must carry the second principal, got {'AWS': 'arn:aws:iam::444455556666:root'}` where the request's Principal member was the bare 12-digit id (`444455556666` here is only the documentation account id this one run used; the requirement is the account id from the request, whatever it is). Everything else in the same check passes — the StatementId replacement semantics, the `*` principal, the Condition block, Effect/Action/Resource, and RemoveAllPermissions — so the single diverging element is the Principal rendering.

Why: a client that reads back the bus policy to decide whether an account is already granted (idempotent grant management, policy diffing, drift detection, or a reconciler that compares `Statement[].Principal.AWS` with the account id it asked for) never finds the account id it supplied and concludes the grant is absent, so it re-grants in a loop or reports permanent drift. A client that re-posts a read-back statement through PutPermission's `Policy` form would also be posting a Principal shape AWS never produced for this operation.

Fix: the bus-policy statement builder used by PutPermission — `crate::state::permission_statement` (called from the grant arm of the handler) — must store the request's `Principal` member verbatim as `Principal.AWS` rather than interpolating it into an `arn:aws:iam::<id>:root` string; the `*` arm, which already stores the bare string, is correct and must stay as is. No change to the response status or error channel is needed.

Traces: events.put-permission-same-statement-id-replaces-and-remove-all-clears-policy (the handler is services/service-com-amazonaws-eventbridge-awsevents/src/ops/put_permission.rs, grant arm around lines 250-277).

## Evidence
Check events.put-permission-same-statement-id-replaces-and-remove-all-clears-policy, verdict mismatch.

Request sequence (abridged):
  CreateEventBus(Name=<bus>)
  PutPermission(EventBusName=<bus>, Action="events:PutEvents", Principal="*", StatementId="sim2real-any")
  PutPermission(..., Principal="*", StatementId="sim2real-org", Condition={Type:StringEquals, Key:aws:PrincipalOrgID, Value:<org id>})
  PutPermission(..., Principal="<account A (12 digits)>", StatementId="sim2real-acct")
  PutPermission(..., Principal="<account B (12 digits)>", StatementId="sim2real-acct")
  DescribeEventBus(Name=<bus>) -> json.loads(Policy)

Expected (AWS): the statement with Sid "sim2real-acct" carries Principal == {"AWS": "<account B>"} — the bare 12-digit id exactly as supplied in the Principal member.
Actual (emulator): Principal == {"AWS": "arn:aws:iam::<account B>:root"}

Replay output:
  File "check_events_put_permission_same_statement_id_replaces_and_remove_all_clears_policy.py", line 42, in run
    assert acct["Principal"] == {"AWS": _SECOND_PRINCIPAL}
  AssertionError: the replaced statement must carry the second principal, got {'AWS': 'arn:aws:iam::444455556666:root'}

(444455556666 is the AWS-reserved documentation account id this run used; the account id is a per-request value, not part of the requirement. HTTP status 200 and no error code on either side.)

## Steps to Reproduce
1. events.create_event_bus(Name="<bus>")
2. events.put_permission(EventBusName="<bus>", Action="events:PutEvents", Principal="111122223333", StatementId="s1")
3. events.describe_event_bus(Name="<bus>") and json-parse the Policy member.
4. Inspect Statement[0]["Principal"]: the emulator returns {"AWS": "arn:aws:iam::111122223333:root"}; AWS returns {"AWS": "111122223333"}.
5. Re-granting the same StatementId with a different 12-digit Principal reproduces the same expanded form for the replaced statement.
