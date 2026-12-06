Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.gremlin-fail-step-rejected-and-rolls-back
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata.gremlin-fail-step-rejected-and-rolls-back|run#7|AssertionError|assert code == "FailureByQueryException", f"expected FailureByQueryException, got {code!r}"
Issue-Commit: 973925b793e140d687eb47771c58d3b162cfb59d

# neptunedata ExecuteGremlinQuery: a traversal reaching fail() answers 501 NotImplemented instead of FailureByQueryException carrying the step's message

> _Note: this issue was identified against the code base at commit `973925b793e140d687eb47771c58d3b162cfb59d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteGremlinQuery

## Description
Cause 1 of 1 — the Gremlin engine does not evaluate the fail() step, so it reports the traversal through the scaffold's 501 channel instead of the modelled query-failure error, and the write the traversal performed before the step is left unspecified.
AWS: Smithy: ExecuteGremlinQuery (POST /gremlin, gremlinQuery sent as the "gremlin" member) models FailureByQueryException (HTTP 500, "Raised when a request fails"). Recorded behavior only: a traversal that reaches fail('<reason>') is refused with error code FailureByQueryException whose Message is exactly the string passed to the step — the reason is a value taken from the submitted query, not fixed text — and the mutations the same traversal made before the step are NOT committed: a subsequent read sees only vertices written by previously committed traversals. In the recording an addV committed in an earlier request remains visible while the addV in the failing traversal does not.
Emulator: the traversal is classified as a step the engine does not evaluate (crate::state::TraversalRefusal::NotEvaluated), which the handler maps to the scaffold channel and answers as HTTP 501 with error code NotImplemented. The check never gets past the error code, so the rollback property (only the previously committed vertex carries the token) is not exercised either.
Why: FailureByQueryException is a modelled error an SDK deserialises and a client catches to report the user's own fail()/abort condition; 501 NotImplemented is not in the operation's error set, so the SDK surfaces an unknown server fault, retry policy misclassifies a deliberate application-level halt as an emulator outage, and any client that relies on fail() as a guard (validation traversals that abort on a bad precondition) cannot work against the emulator at all.
Fix: the Gremlin traversal evaluator and its refusal mapping — services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/execute_gremlin_query.rs fn refused() lines 347-356 routes NotEvaluated to Scaffolded::NotImplemented; the fail() step must be evaluated in crate::state::run_traversal/parse_gremlin_traversal and surfaced as QueryRefusal::Failure with the step's message, with the traversal's writes discarded so the store is unchanged.
Traces: neptunedata.gremlin-fail-step-rejected-and-rolls-back.

## Evidence
check neptunedata.gremlin-fail-step-rejected-and-rolls-back:
  request:  execute_gremlin_query(gremlinQuery="g.addV('Dropped').property('tok', '<token>').fail('<reason>')") after a committed execute_gremlin_query("g.addV('Kept').property('tok','<token>')") that answered status.code 200
  expected: ClientError with Error.Code == 'FailureByQueryException' and Error.Message == the fail() reason from the request; a following openCypher MATCH (n {tok: $tok}) RETURN labels(n) sees labels ['Kept'] only
  actual:   AssertionError: expected FailureByQueryException, got 'NotImplemented' (HTTP 501, scaffold channel)
  source:   .../src/ops/execute_gremlin_query.rs lines 347-354 (TraversalRefusal::NotEvaluated -> Scaffolded::NotImplemented) and line 393 ("step-not-evaluated")
  (the token and reason strings are per-run values; the requirement is the error code plus a Message equal to whatever reason the request's fail() step carries)

## Steps to Reproduce
1. Stand up a Neptune cluster and point a botocore "neptunedata" client at its endpoint (retries disabled).
2. execute_gremlin_query(gremlinQuery="g.addV('Kept').property('tok', '<token>')") — asserts status.code 200 and commits a vertex.
3. execute_gremlin_query(gremlinQuery="g.addV('Dropped').property('tok', '<token>').fail('traversal halted on purpose')"). AWS raises FailureByQueryException with Message == 'traversal halted on purpose'; the emulator answers HTTP 501 with code NotImplemented.
4. execute_open_cypher_query(openCypherQuery="MATCH (n {tok: $tok}) RETURN labels(n) AS names", parameters={"tok": "<token>"}) — only the 'Kept' label must come back, proving the failing traversal's addV was rolled back.
