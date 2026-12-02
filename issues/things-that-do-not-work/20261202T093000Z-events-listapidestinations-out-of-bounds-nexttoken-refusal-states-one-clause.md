Issue-Source: trace-sweep-divergence
Issue-Trace: events-list-api-destinations-next-token-length
Issue-Step: task#9
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: events-list-api-destinations-next-token-length
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events|ListApiDestinations|4xx->4xx|$.message
Issue-Commit: c58e861a77590622b7934467f1e4fd295d9a58aa

# events: an out-of-bounds ListApiDestinations NextToken is refused with ONE constraint clause where AWS states TWO

> _Note: this issue carries the residual replay key of
> `20261127T145950Z-events-multi-constraint-validationexception-messages-order-the-length.md`
> (now resolved). That issue's Cause 1 — a member's `@pattern` clause stated after its
> `@length` clause — is FIXED, and its account of Cause 2 ("almost certainly the same
> clause-ordering defect") is contradicted by the recording: the divergence is a clause
> COUNT, not a clause order, so no ordering fix can close it. It is re-filed here, with
> what the replay could and could not establish, because the recorded text the fix needs is
> withheld by the replay report._

## Operation
ListApiDestinations

## Description
1 replayed divergence cluster (3 steps), 1 root cause.

Cause 1 of 1: a `NextToken` outside the bounds its shape declares is refused with a
`ValidationException` carrying ONE constraint clause, where the recorded AWS body carries TWO.

AWS: refuses an over-long pagination token with HTTP 400 and `__type` ValidationException
(EventBridge's model declares no ValidationException shape, so the class and the wording are
recorded behavior) in the counted envelope this API uses for every input-constraint refusal —
`2 validation errors detected: ` followed by two clauses joined with `; `, the first being
`Value '<the submitted token>' at 'nextToken' failed to satisfy constraint: …`. The
requirement half of the SECOND clause is not readable from the recording available here (see
"What is known" below).

Emulator: answers HTTP 400 ValidationException with
`1 validation error detected: Value '<the submitted token>' at 'nextToken' failed to satisfy
constraint: Member must have length less than or equal to 2048` — the one constraint the model
declares for the member, correctly worded, counted and echoed, but one clause short of the
recorded body.

Why: an HTTP status, an error code and an error message are requirements. A client, SDK
integration test or log-matching rule that parses the refusal of a paging token reads a
different sentence — and a consumer that counts the reported errors, or reads only the second
clause, is told a different thing from what AWS says.

Fix: whatever requirement EventBridge applies to a pagination token beside the member's
modelled bound has to be applied where this service's refusals are worded
(`services/service-com-amazonaws-eventbridge-awsevents/src/service.rs`, `constraint_clause` /
`constraint_envelope`, over `crate::state::constraint_clause` and
`crate::state::validation_envelope`), so the clause set of a refused token matches the
recording. It CANNOT be written from the model: the requirement is unmodelled, so this issue
needs the recorded message (or the fixture's recorded request and response) attached before a
fixer can word it. Do not guess the clause — a refusal sentence built from a constraint
nothing states is worse than the one-clause body above.

Traces: events-list-api-destinations-next-token-length#task#9 (the cluster also covers #task#10
and #task#11 of that fixture).

## What is known (established by replay, 2026-12-02)
1. The recorded clause COUNT is 2 and the emulator's is 1. Emitting any second clause makes
   both sides read `2 validation errors detected: Value 'BBBB…`, which is as far as the replay
   report renders either string: the first clause's value echo is 2049 characters, so the
   detail limit is reached inside it and NO part of the second clause is visible, while every
   other recorded value stays withheld.
2. The request violates exactly ONE constraint the model declares.
   `smithy_query(query="operation", operation="ListApiDestinations")` reports input
   `{NamePrefix -> ApiDestinationName @length 1..64 @pattern ^[\.\-_A-Za-z0-9]+$,
   ConnectionArn -> ConnectionArn @length 1..1600 @pattern …, NextToken -> NextToken
   @length 1..2048, Limit -> LimitMax100 @range 1..100}`, and
   `smithy_query(query="shape", shape="NextToken")` reports `@length 1..2048` and NO
   `@pattern`. Every one of those members is already validated at the boundary, and the
   emulator reports one clause, so the second recorded clause comes from a requirement the
   model does not declare.
3. Recorded behaviour of the same shape elsewhere rules out the obvious grammars: an in-bounds
   value that is no token of this service (`sim2real-not-a-token`) is answered
   `Parameter NextToken is not valid.` on ListEventBuses and ListTargetsByRule — a sentence
   with no constraint clause at all — and an over-long value of a member that DOES carry a
   pattern (the name members of describe-rule-name-length-bound and friends) is recorded with
   a single clause.
4. Three candidate second clauses are FALSIFIED by replay (each emitted, replayed, reverted):
   an unmodelled `.{1,2048}` expression clause stated before the bound clause; the violated
   bound clause stated twice; both declared bounds stated ceiling-first
   (`… less than or equal to 2048; … greater than or equal to 1`).

## Evidence
Replay detail (ListApiDestinations, fixture events-list-api-destinations-next-token-length,
step task#9, HTTP 400 both sides; the cluster also covers task#10 and task#11):

```
expected $.message = "2 validation errors detected: Value 'BBBBBBBB…(truncated at the
                      cluster's detail limit, inside the 2049-character echo)"
actual   $.message = "1 validation error detected: Value 'BBBBBBBB…(truncated likewise)"
divergence_key: service=events|ListApiDestinations|status=400->400|keys=$.message
```

The token value, the destination names and the account/region of this run are per-run values
and are not the requirement; the requirement is the clause set, its order and each clause's
wording.

## Steps to Reproduce
1. Create a connection and two API destinations sharing a name prefix, then
   `ListApiDestinations` with that prefix and `Limit=1` and follow the `NextToken` (the
   fixture's task#8, which passes).
2. Call `ListApiDestinations` with a `NextToken` of 2049 characters. Observe HTTP 400
   ValidationException with `1 validation error detected: …Member must have length less than or
   equal to 2048`, where the recording carries `2 validation errors detected: …`.
3. Repeat for the fixture's other two token steps (#task#10, #task#11), which diverge in the
   same cluster.
4. Re-replay fixture events-list-api-destinations-next-token-length after the fix.
