Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lightsail.postgres-log-events-from-head-rejected
Issue-Shape-Id: com.amazonaws.lightsail#Lightsail_20161128
Issue-Key: lightsail.postgres-log-events-from-head-rejected|run#12|AssertionError|assert got == refusal, f"a read passing startFromHead={from_head} gave {got!r}"
Issue-Commit: af49cee22fc5c9aecc57ab4def3a3c2bd685c291

# Lightsail GetRelationalDatabaseLogEvents mis-handles startFromHead on a PostgreSQL database: wrong refusal message, and startFromHead=false is accepted instead of refused (2 causes)

> _Note: this issue was identified against the code base at commit `af49cee22fc5c9aecc57ab4def3a3c2bd685c291`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetRelationalDatabaseLogEvents

## Description
Two distinct root causes in the same handler's startFromHead rule for a PostgreSQL managed relational database. Both are reached by the single behavioral check lightsail.postgres-log-events-from-head-rejected, which drives one Postgres database and passes startFromHead=True and then startFromHead=False on an otherwise-valid read of its only log stream ("postgresql"). Related but NOT covering: open issue 20261028T134325Z-lightsail-getrelationaldatabaselogevents-validation.md concerns startTime/endTime coercion in this same operation, not startFromHead.

Cause 1 of 2: the InvalidInputException message for startFromHead on a Postgres engine is not AWS's sentence.
AWS: GetRelationalDatabaseLogEvents models startFromHead as an optional boolean and declares InvalidInputException (client, HTTP 400) — Smithy: GetRelationalDatabaseLogEvents.startFromHead target boolean; errors include InvalidInputException httpError 400, documented as "user input does not conform to the validation rules of an input field". The recorded behavior for a Postgres database is HTTP 400, code InvalidInputException, message "Sorry, the input startFromHead is not a valid option for Postgres." That whole sentence is FIXED text: it names neither the database, nor the engine string, nor the flag's value — there are no variable parts taken from the request or from state. (The AWS API reference note "for PostgreSQL, the default value of false is the only option available" is prose documentation of the rule, not the wire message.)
Emulator: answers InvalidInputException with a message it composes itself — replay observed ('InvalidInputException', 'startFromHead true is not available for a postgres database: for PostgreSQL, the default value of false is the only option available'). It interpolates the engine token and the flag value into the text, so the message is neither AWS's wording nor fixed.
Why: a client that branches on the refusal text (log-reader tooling, test fixtures, and the AWS-documented message surfaced to an operator) does not recognize the refusal. The message is a requirement of the error class, so a client matching AWS's sentence sees an unknown InvalidInputException and either retries an unretryable request or reports an unrecognized fault.
Fix: the refusal builder for this rule in the operation's handler — head_not_available() must return the service's fixed sentence with no interpolation.
Traces: lightsail.postgres-log-events-from-head-rejected (fails on the first iteration, startFromHead=True). Handler citation: services/service-com-amazonaws-lightsail-lightsail-20161128/src/ops/get_relational_database_log_events.rs:342-351 (head_not_available).

Cause 2 of 2: startFromHead=false is accepted on a Postgres database instead of refused.
AWS: recorded behavior only — a PostgreSQL database refuses ANY explicitly supplied startFromHead value, true or false, with HTTP 400 InvalidInputException and the same fixed sentence "Sorry, the input startFromHead is not a valid option for Postgres." The flag being absent is a different request: the same read with no startFromHead member succeeds with 200 and returns resourceLogEvents plus both tokens. So the rule is on the PRESENCE of the member for that engine, not on its value. Hypothesis: AWS rejects the parameter outright because the Postgres log reader has no head mode to select.
Emulator: gates the refusal on the value being true — the condition is `if start_from_head && is_postgres_engine(...)`, and start_from_head is first collapsed with `input.start_from_head.unwrap_or(false)`, which erases the difference between "absent" and "present and false". A read carrying startFromHead=false therefore returns HTTP 200 with a tail page where AWS returns 400 InvalidInputException.
Why: a client that sends the documented default explicitly gets a success from the emulator and a refusal from AWS. Code validated against the emulator ships a request AWS rejects, and a negative test for this rule passes against the emulator while the real service fails the same call.
Fix: the startFromHead validation in this operation's handler — distinguish an absent member from a supplied one (do not default it away before the engine check) and refuse any supplied value for a Postgres engine, with the Cause 1 sentence.
Traces: lightsail.postgres-log-events-from-head-rejected (second iteration, startFromHead=False). Handler citation: services/service-com-amazonaws-lightsail-lightsail-20161128/src/ops/get_relational_database_log_events.rs:263-281 (the unwrap_or(false) default and the `start_from_head && is_postgres_engine` guard).

## Evidence
Check: lightsail.postgres-log-events-from-head-rejected

Check assertion (verbatim from the replayed check):
    refusal = ("InvalidInputException",
               "Sorry, the input startFromHead is not a valid option for Postgres.")
    for from_head in (True, False):
        got = _rejected(lambda flag=from_head: ls.get_relational_database_log_events(
            relationalDatabaseName=name, logStreamName="postgresql", startFromHead=flag))
        assert got == refusal, f"a read passing startFromHead={from_head} gave {got!r}"

Replay failure:
    AssertionError: a read passing startFromHead=True gave ('InvalidInputException', 'startFromHead true is not available for a postgres database: for PostgreSQL, the default value of false is the only option available')

Cause 1 — expected vs actual on startFromHead=true:
  expected: HTTP 400, code InvalidInputException, message "Sorry, the input startFromHead is not a valid option for Postgres." (entire sentence fixed text; no request- or state-derived values)
  actual:   HTTP 400, code InvalidInputException, message "startFromHead true is not available for a <engine> database: for PostgreSQL, the default value of false is the only option available" — '<engine>' is the engine string taken from stored state and 'true' is the flag value taken from the request, neither of which appears in AWS's sentence.

Cause 2 — expected vs actual on startFromHead=false:
  expected: HTTP 400, code InvalidInputException, same fixed message as above.
  actual:   HTTP 200 with resourceLogEvents + nextForwardToken + nextBackwardToken (a tail page). The handler collapses the member with `input.start_from_head.unwrap_or(false)` (get_relational_database_log_events.rs:267) and then only refuses when the resulting value is true (`if start_from_head && crate::state::is_postgres_engine(database.blueprint.engine)`, line 279), so a supplied false is indistinguishable from an absent member and is served.

The same read without any startFromHead member succeeds against both AWS and the emulator (the check's tail reads before and after the refusals pass), so the divergence is confined to the supplied-flag path.

Model grounding (smithy_query, lightsail-20161128): GetRelationalDatabaseLogEvents input {relationalDatabaseName @required pattern ^\w[\w\-]*\w$, logStreamName @required, startTime, endTime, startFromHead: boolean, pageToken}; errors include InvalidInputException (client, httpError 400).

## Steps to Reproduce
1. CreateRelationalDatabase with a PostgreSQL blueprint (relationalDatabaseBlueprintId = the default postgres blueprint) and the cheapest single-node bundle; wait until GetRelationalDatabase reports state "available" and engine "postgres".
2. GetRelationalDatabaseLogStreams(relationalDatabaseName=<name>) -> ["postgresql"].
3. GetRelationalDatabaseLogEvents(relationalDatabaseName=<name>, logStreamName="postgresql") with NO startFromHead -> HTTP 200 with resourceLogEvents and both tokens (matches AWS).
4. Cause 1: GetRelationalDatabaseLogEvents(relationalDatabaseName=<name>, logStreamName="postgresql", startFromHead=true) -> emulator answers 400 InvalidInputException with message "startFromHead true is not available for a postgres database: for PostgreSQL, the default value of false is the only option available"; AWS answers 400 InvalidInputException with "Sorry, the input startFromHead is not a valid option for Postgres."
5. Cause 2: GetRelationalDatabaseLogEvents(relationalDatabaseName=<name>, logStreamName="postgresql", startFromHead=false) -> emulator answers HTTP 200 with a tail page; AWS answers 400 InvalidInputException with the same sentence as step 4.
6. DeleteRelationalDatabase(relationalDatabaseName=<name>, skipFinalSnapshot=true) to clean up.
