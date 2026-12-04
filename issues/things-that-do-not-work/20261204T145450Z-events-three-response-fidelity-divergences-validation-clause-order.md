Issue-Source: trace-sweep-divergence
Issue-Trace: events-partner-event-source-invalid-inputs
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: events-partner-event-source-invalid-inputs events-poller-schedule-rule-target-introspection events-put-permission-action-length-bound events-put-permission-event-bus-name-length-bounds
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events|CreatePartnerEventSource|4xx->4xx|$.message
Issue-Key: events|DescribeRule|4xx->4xx|$.message
Issue-Key: events|DescribeEventBus|2xx->2xx|$.Policy
Issue-Commit: 77dc43250a956b7be2382e4ebe3b53742bd3a239

# events: three response-fidelity divergences — validation clause order and PutPermission principal rendering

> _Note: this issue was identified against the code base at commit `77dc43250a956b7be2382e4ebe3b53742bd3a239`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePartnerEventSource, DescribeRule, DescribeEventBus

## Description
Three net-new causes on the EventBridge (`events`) surface. Causes 1 and 2 are the same aggregation defect in the multi-clause ValidationException message; cause 3 is the rendering of an account-id principal in the event-bus resource policy. All three return the status AWS returns — only the response text diverges.

=== Cause 1 of 3: CreatePartnerEventSource — the two constraint clauses for `Account` are emitted pattern-before-length ===

AWS: Smithy (services/service-com-amazonaws-eventbridge-awsevents/smithy-model/com-amazonaws-eventbridge-awsevents.json) — CreatePartnerEventSource.Account is @required, targets `AccountId` with @length(min 12, max 12) and @pattern `^\d{12}$`. A value that violates both constraints is refused 400 with the standard aggregate validation message. Its fixed text is: `"<n> validation errors detected: "` followed by one clause per violated constraint joined with `"; "`, each clause of the form `Value '<value>' at '<member path>' failed to satisfy constraint: Member must have length less than or equal to <max>` / `Member must satisfy regular expression pattern: <pattern>`. The variable parts are the rejected value and member path (from the request) and the max/pattern (from the model). The recorded AWS response emits the LENGTH clause first and the PATTERN clause second for the same member.

Emulator: identical status (400) and `__type`, but the clauses are emitted in the opposite order — the pattern clause first, the length clause second. Replay (expected vs actual, with the per-request value elided): expected `2 validation errors detected: Value '<value>' at 'account' failed to satisfy constraint: Member must have length less than or equal to 12; Value '<value>' at 'account' failed to satisfy constraint: Member must satisfy regular expression pattern: \d{12}`; actual the same two clauses with pattern first and length second.

Why: the aggregate message is the only machine-readable statement of WHICH constraint a value violated. A client that reports, logs or asserts on the first clause (the common pattern for surfacing "the" validation failure to an end user) attributes the rejection to the wrong constraint — it tells the caller the account id has the wrong shape when AWS tells it the value is too long, and golden-message assertions over this operation fail against the emulator.

Fix: the input-validation layer that aggregates constraint violations into the ValidationException message for this service — the clause-ordering rule, not the per-operation handler. For a single member, length/range clauses must be appended before pattern clauses, matching AWS's trait evaluation order.

Traces: events-partner-event-source-invalid-inputs#task#2.

=== Cause 2 of 3: DescribeRule — same clause inversion for `Name` ===

AWS: Smithy, same model — DescribeRule.Name is @required, targets `RuleName` with @length(min 1, max 64) and @pattern `^[\.\-_A-Za-z0-9]+$`. Passing a rule ARN where a rule name is expected violates both (too long, and the ARN's `:` and `/` are outside the charset), so AWS answers 400 with the two-clause aggregate message described in cause 1 — LENGTH clause (`Member must have length less than or equal to 64`) first, PATTERN clause (`Member must satisfy regular expression pattern: [\.\-_A-Za-z0-9]+`) second, at member path `'name'`. Fixed text as in cause 1; the rejected value is from the request and the bound/pattern from the model.

Emulator: 400 with the same two clauses in the reversed order (pattern first, length second). This is the same defect as cause 1 surfacing on a second operation, which is why it belongs in the shared aggregation layer rather than either handler.

Why: as cause 1 — the first-reported constraint is wrong, so a caller handed a rule ARN instead of a rule name is told the name's charset is bad rather than that it exceeds the 64-character bound.

Fix: same component as cause 1 (constraint-clause ordering in the shared validation-message builder). Fixing it there should close both causes; verify both replay steps.

Traces: events-poller-schedule-rule-target-introspection#task#6.

=== Cause 3 of 3: an account-id PutPermission grant is stored as a bare account id, so DescribeEventBus.Policy carries a principal AWS never returns ===

AWS: Smithy, same model — PutPermission.Principal targets `Principal` with @length(min 1, max 12) and @pattern `^(\d{12}|\*)$`, so the member can only carry a bare 12-digit account id or `*`. The grant becomes one statement of the event bus's resource policy, returned as the JSON document in DescribeEventBus.Policy (modeled as String). Recorded behavior: for an account-id grant the statement's principal comes back in IAM's canonical account-principal form, `{"AWS": "arn:aws:iam::<account-id>:root"}` — the `arn:aws:iam::` prefix and the `:root` suffix are fixed text, the account id is the value the request supplied in `Principal`. Both AWS and the emulator answer 200 with no error code, so this is purely a divergence in the policy document.

Emulator: the same statement comes back as `{"AWS": "<account-id>"}` — the bare account id, un-normalized. Replay (DescribeEventBus, status 200 on both sides, `$.Policy` mismatch): expected `..."Principal":{"AWS":"arn:aws:iam::<account-id>:root"}...`, actual `..."Principal":{"AWS":"<account-id>"}...`; every other element of the statement (Version, Sid, Effect, Action, Resource) matches.

Note on an existing issue: open issue 20261203T063420Z-events-putpermission-stores-an-account-id-principal-as.md ("events PutPermission stores an account-id Principal as arn:aws:iam::<account>:root") asserts the OPPOSITE requirement — that the bare account id is correct. The recorded wire fixtures replayed here show AWS returning the IAM root-ARN form, so that issue's stated requirement is inverted and the current bare-id behavior appears to follow from it. The replay reports no open issue owning this step. Hypothesis: the earlier behavioral check's expectation was taken from the request rather than from a recorded AWS response.

Why: a client that reads the bus policy back to decide whether an account is already granted compares `Statement[].Principal.AWS` against the IAM account-principal form that AWS and every IAM policy tool produce; against the emulator it never matches, so the reconciler re-grants in a loop or reports permanent drift. A policy document round-tripped out of the emulator also carries a principal form that is not IAM's canonical account principal.

Fix: the event-bus policy statement builder used by PutPermission's grant arm (the state-side statement construction, not the wire serializer) must normalize a 12-digit `Principal` into `arn:aws:iam::<account-id>:root` when building `Principal.AWS`; the `*` arm must keep storing the bare string `"*"`.

Traces: events-put-permission-action-length-bound#task#5 (and events-put-permission-event-bus-name-length-bounds#task#3 in the same cluster).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, 1488 steps, 65 mismatched). The three clusters below carry no `stub_path` and no `owned_by`, i.e. no filed issue covers them.

Cause 1 — fixture events-partner-event-source-invalid-inputs, step task#2, CreatePartnerEventSource, expected 400 / actual 400, key `$.message`:
  expected: "2 validation errors detected: Value 'not-an-account' at 'account' failed to satisfy constraint: Member must have length less than or equal to 12; Value 'not-an-account' at 'account' failed to satisfy constraint: Member must satisfy regular expression pattern: \\d{12}"
  actual:   "2 validation errors detected: Value 'not-an-account' at 'account' failed to satisfy constraint: Member must satisfy regular expression pattern: \\d{12}; Value 'not-an-account' at 'account' failed to satisfy constraint: Member must have length less than or equal to 12"
  (the string 'not-an-account' is this recording's request value; the requirement is the clause ORDER — length before pattern — with the value and member path taken from the request and the bound/pattern from the model.)

Cause 2 — fixture events-poller-schedule-rule-target-introspection, step task#6, DescribeRule, expected 400 / actual 400, key `$.message`:
  expected: "2 validation errors detected: Value '<rule arn>' at 'name' failed to satisfy constraint: Member must have length less than or equal to 64; Value '<rule arn>' at 'name' failed to satisfy constraint: Member must satisfy regular expression pattern: [\\.\\-_A-Za-z0-9]+"
  actual:   the same two clauses with the pattern clause first and the length clause second.
  (the recorded value was a rule ARN produced by that run; only the ordering is the requirement.)

Cause 3 — fixture events-put-permission-action-length-bound, step task#5, DescribeEventBus, expected 200 / actual 200, key `$.Policy`; also events-put-permission-event-bus-name-length-bounds#task#3:
  expected: {"Version":"2012-10-17","Statement":[{"Sid":"grant-own-account","Effect":"Allow","Principal":{"AWS":"arn:aws:iam::<account-id>:root"},"Action":"events:PutEvents","Resource":"arn:aws:events:<region>:<account-id>:event-bus/<bus>"}]}
  actual:   the same document with "Principal":{"AWS":"<account-id>"}
  (account id, region and bus name are per-run values; the requirement is the arn:aws:iam::<account-id>:root rendering of an account principal.)

## Steps to Reproduce
Cause 1:
1. Replay fixture events-partner-event-source-invalid-inputs, step task#2 — or call events:CreatePartnerEventSource with Name="aws.partner/example.com/x/y" and Account="not-an-account" (a value that is both longer than 12 characters and not 12 digits).
2. Read `message` from the 400 ValidationException body: the emulator lists the regular-expression clause before the length clause; AWS lists the length clause first.

Cause 2:
1. Replay fixture events-poller-schedule-rule-target-introspection, step task#6 — or call events:DescribeRule with Name set to a rule ARN (longer than 64 chars and containing ':' and '/').
2. Read `message` from the 400 body: same inversion at member path 'name'.

Cause 3:
1. Replay fixture events-put-permission-action-length-bound, step task#5 (also events-put-permission-event-bus-name-length-bounds#task#3) — or: events:CreateEventBus(Name=<bus>); events:PutPermission(EventBusName=<bus>, Action="events:PutEvents", Principal="<caller's 12-digit account id>", StatementId="grant-own-account").
2. events:DescribeEventBus(Name=<bus>) and JSON-parse `Policy`.
3. Inspect Statement[0].Principal: the emulator returns {"AWS": "<account-id>"}; AWS returns {"AWS": "arn:aws:iam::<account-id>:root"}.
