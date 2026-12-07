Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.propertygraph-statistics-on-burstable-instance-rejected neptunedata.sparql-statistics-on-burstable-instance-rejected
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata.propertygraph-statistics-on-burstable-instance-rejected|run#9|AssertionError|assert got == disabled, f"GetPropertygraphStatistics: expected {disabled!r}, got {got!r}"
Issue-Key: neptunedata.sparql-statistics-on-burstable-instance-rejected|run#4|AssertionError|assert code == "BadRequestException", (
Issue-Commit: 973925b793e140d687eb47771c58d3b162cfb59d

# neptunedata DFE statistics on a burstable (T4g) writer: wrong error class/message for propertygraph statistics, and ManageSparqlStatistics is still a 501 stub (2 root causes)

> _Note: this issue was identified against the code base at commit `973925b793e140d687eb47771c58d3b162cfb59d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPropertygraphStatistics

## Description
On a burstable Neptune instance class (db.t3.*/db.t4g.*) Neptune disables DFE statistics entirely, and every statistics route answers one specific refusal. The emulator has no notion of "statistics disabled on this instance" at all, and two independent defects follow. Both checks reached a cluster endpoint the emulator serves (their positive controls — an addV plus a count traversal, and an openCypher "RETURN 7 AS seven" — passed), so neither is a bootstrap gap.

Cause 1 of 2 — propertygraph statistics report "not available" where AWS reports "disabled".
AWS: Smithy: GetPropertygraphStatistics (GET /propertygraph/statistics) and ManagePropertygraphStatistics (POST /propertygraph/statistics) both model BadRequestException (HTTP 400, "Raised when a request is submitted that cannot be processed") and StatisticsNotAvailableException (HTTP 400) as separate errors. Recorded behavior only: on a burstable writer, where DFE statistics generation is turned off for the instance, BOTH the read and a mode="refresh" management call are refused with HTTP 400 BadRequestException and the message "Statistics is disabled: <route>" — fixed text "Statistics is disabled: " followed by the request's route path, i.e. "/propertygraph/statistics" for this family. The refusal is a property of the instance class, not of whether a generation run has happened: it is returned identically before and after the refused refresh, and the endpoint keeps serving graph reads and writes.
Emulator: the refusal is driven solely by whether the engine holds a statistics record. GetPropertygraphStatistics answers StatisticsNotAvailableException with "Statistics are not available." — a different error code and a different message from AWS's. There is no instance-class input to the decision, so no request can ever produce the "Statistics is disabled: /propertygraph/statistics" refusal.
Why: clients branch on the error code: StatisticsNotAvailableException means "nothing computed yet, trigger a refresh and retry", while BadRequestException "Statistics is disabled: ..." means "this cluster will never serve statistics — stop asking". A client driven by the emulator loops on a refresh that can never succeed, and operator tooling that reports why statistics are missing reports the wrong reason.
Fix: the GetPropertygraphStatistics and ManagePropertygraphStatistics handlers plus the statistics state they read (services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/get_propertygraph_statistics.rs lines 216-226 choose StatisticsNotAvailableException for an absent record) — the state needs to carry whether DFE statistics are disabled for the cluster's instance class and the handlers must emit BadRequestException with the route-naming message when they are, keeping StatisticsNotAvailableException for a statistics-capable cluster with no run yet.
Traces: neptunedata.propertygraph-statistics-on-burstable-instance-rejected.

Cause 2 of 2 — ManageSparqlStatistics is unimplemented and answers 501 NotImplemented.
AWS: Smithy: ManageSparqlStatistics (POST /sparql/statistics, mode one of disableAutoCompute|enableAutoCompute|refresh) models BadRequestException (HTTP 400) among its errors; GetSparqlStatistics (GET /sparql/statistics) models the same. Recorded behavior only: on a burstable writer every one of the three modes is refused with HTTP 400 BadRequestException and the message "Statistics is disabled: /sparql/statistics" (fixed text "Statistics is disabled: " plus the route), and a following GetSparqlStatistics is refused the same way, while the cluster keeps answering queries.
Emulator: the handler is still the generated scaffold — it returns HTTP 501 with error code NotImplemented and message "operation ManageSparqlStatistics is scaffolded but not implemented in this emulator" for every request, for every mode. (This failure was NOT marked ALREADY FILED or OWNED in the suite report, and no open issue names this operation.)
Why: a 501/NotImplemented is not a modelled error for this operation, so an SDK surfaces it as an unknown server failure rather than the 400 the client is written to handle; retry logic treats it as a server-side problem and the RDF statistics management surface is unusable.
Fix: implement services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/manage_sparql_statistics.rs (replace the Scaffolded::not_implemented return at line 191 and delete the SCAFFOLDED marker), sharing the statistics-disabled state from Cause 1 so the SPARQL route refuses with BadRequestException naming /sparql/statistics.
Traces: neptunedata.sparql-statistics-on-burstable-instance-rejected.

## Evidence
Cause 1 — check neptunedata.propertygraph-statistics-on-burstable-instance-rejected:
  AssertionError: GetPropertygraphStatistics: expected ('BadRequestException', 'Statistics is disabled: /propertygraph/statistics'), got ('StatisticsNotAvailableException', 'Statistics are not available.')
  (the same refusal is asserted for manage_propertygraph_statistics(mode='refresh') and for the read repeated after it)
  source: .../src/ops/get_propertygraph_statistics.rs lines 216-226 — StatisticsNotAvailableException whenever state.propertygraph_statistics is None; no instance-class/disabled notion anywhere in the decision.

Cause 2 — check neptunedata.sparql-statistics-on-burstable-instance-rejected:
  AssertionError: ManageSparqlStatistics mode='refresh': expected BadRequestException, got 'NotImplemented'
  (expected message for every mode: 'Statistics is disabled: /sparql/statistics'; emulator answers HTTP 501 'operation ManageSparqlStatistics is scaffolded but not implemented in this emulator')
  source: .../src/ops/manage_sparql_statistics.rs line 4 (SCAFFOLDED marker) and line 191 (Scaffolded::not_implemented).

## Steps to Reproduce
1. Create a Neptune cluster whose writer uses a burstable instance class (e.g. db.t4g.medium) and wait for it to serve traffic; point a botocore "neptunedata" client at its endpoint.
2. Positive control: execute_gremlin_query(gremlinQuery="g.addV('<label>')") and an openCypher "RETURN 7 AS seven" — both succeed, so the endpoint is live.
3. Cause 1: call get_propertygraph_statistics(). AWS: 400 BadRequestException "Statistics is disabled: /propertygraph/statistics". Emulator: 400 StatisticsNotAvailableException "Statistics are not available.". Then call manage_propertygraph_statistics(mode="refresh") and repeat the read — AWS returns the identical disabled refusal each time.
4. Cause 2: call manage_sparql_statistics(mode="refresh"), then "enableAutoCompute", then "disableAutoCompute". AWS: 400 BadRequestException "Statistics is disabled: /sparql/statistics" for each. Emulator: 501 NotImplemented for each. A following get_sparql_statistics() must also answer the 400 disabled refusal.
