Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatchomni.query-over-the-default-dataset-needs-a-bounded-time-range cloudwatchomni.redefining-a-view-changes-what-a-query-over-it-binds cloudwatchomni.view-without-a-datastore-is-stored-but-fails-to-bind-in-a-query
Issue-Key: cloudwatchomni.query-over-the-default-dataset-needs-a-bounded-time-range|run#5|AssertionError|assert message == (
Issue-Key: cloudwatchomni.view-without-a-datastore-is-stored-but-fails-to-bind-in-a-query|run#8|AssertionError|assert message == (
Issue-Key: cloudwatchomni.redefining-a-view-changes-what-a-query-over-it-binds|run#8|AssertionError|assert (code, message) == ("ValidationException", (

# cloudwatchomni StartTelemetryQuery: the refusal of a query that bounds no time range is worded by this emulator rather than by AWS

## Operation
StartTelemetryQuery

## Description
`StartTelemetryQuery` is implemented: a query is read against the account's datastore and
views, an unbounded scan is refused with `ValidationException` (HTTP 400), and four of the
seven recorded units of that work now pass. What is NOT right is the TEXT of one refusal
clause — the one a query that bounds no time range earns. The status and the error code
match the recording; the message is this emulator's own wording, written to the template of
the one clause of that validator the corpus does reveal, and it is therefore a defect under
the message rule.

The rule itself is not in question. A scan is held to the window it reads: the reading of a
query — its own `WHERE` clauses and the definitions of the views it reads through, taken
together — has to bound a range from below and from above, or the query is refused. That is
what the recorded units assert the status and code of, so removing the rule would answer
success for a query AWS refuses.

## Evidence
Three recorded units reach this clause and assert its whole text:

* `cloudwatchomni.query-over-the-default-dataset-needs-a-bounded-time-range` — run#4 asserts
  the code (`ValidationException`, which the emulator answers) and run#5 asserts the message,
  written in the check as a parenthesised (multi-line) string, so its text is not visible in
  the single-line assertion source the replay reports.
* `cloudwatchomni.view-without-a-datastore-is-stored-but-fails-to-bind-in-a-query` — run#7
  asserts the code, run#8 the message, the same way.
* `cloudwatchomni.redefining-a-view-changes-what-a-query-over-it-binds` — run#8 asserts the
  `(code, message)` pair, the same way.

What the corpus DOES reveal of this service's refusals is reproduced verbatim by the
implementation, which is how the clause's own template is known:

* `Invalid SQL: validation error: At least one datastore is required in FROM clause` — the
  sibling clause of the same validator;
* `Invalid SQL: Expected: an SQL statement, found: SELEC at Line: 1, Column: 1` — the
  unreadable-text refusal;
* `Error during planning: table '<name>' not found` — the planner's unbound name;
* `Session has been terminated. Please call StartSession to create a new session.`;
* `Query not found`.

Thirteen candidate wordings for the time-range clause were replayed against the corpus and
none matched, among them: `A bounded time range is required in WHERE clause` (what the
emulator now answers), `A time range is required in WHERE clause`, `Time range is required in
WHERE clause`, `A time range filter is required in WHERE clause`, `Time range filter is
required in WHERE clause`, `At least one time range is required in WHERE clause`, `At least
one bounded time range is required in WHERE clause`, `Query must specify a bounded time
range`, `Query must specify a bounded time range in WHERE clause`, `A bounded time range is
required in the WHERE clause`, `A bounded time range on timestamp is required in WHERE
clause` and `A bounded time range is required in WHERE clause for datastore queries`. A probe
that required the bounded field to be named `timestamp` refused the queries the recorded units
submit, so the recorded queries bound some other field — the field name is not known either.

## Steps to Reproduce
1. Point an AWS client at the emulator.
2. `cloudwatchomni:StartTelemetryQuerySession` — note the `sessionId`.
3. `cloudwatchomni:StartTelemetryQuery(sessionId=<id>, queryString='SELECT count(*) AS n FROM default')`
   — a query over the account's datastore that bounds no time range.
   -> AWS: `ValidationException` (400) with the clause's own text.
   -> Emulator: `ValidationException` (400) with
      `Invalid SQL: validation error: A bounded time range is required in WHERE clause`, this
      emulator's wording of that clause.
4. Replay `cloudwatchomni.query-over-the-default-dataset-needs-a-bounded-time-range` to read
   the expected text, and set it in the ONE place it lives:
   `services/service-com-amazonaws-cloudwatchomni-cloudwatchomnifrontend/src/state/telemetry_query.rs`,
   the `QUERY_MUST_BOUND_ITS_TIME_RANGE` constant. Every test of the crate reads that
   constant rather than repeating the text, so nothing else has to change.
