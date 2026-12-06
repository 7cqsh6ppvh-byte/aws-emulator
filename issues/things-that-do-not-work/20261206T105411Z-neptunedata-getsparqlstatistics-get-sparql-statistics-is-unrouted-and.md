Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.rdf-graph-summary-without-statistics-rejected
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata.rdf-graph-summary-without-statistics-rejected|run#11|AssertionError|assert got == stats_off, f"GetSparqlStatistics: expected {stats_off!r}, got {got!r}"
Issue-Commit: d77066f62316dd461ed9fb5b230b90e1394b0ba4

# neptunedata GetSparqlStatistics (GET /sparql/statistics) is unrouted and answers 501 NotImplemented instead of the modelled 400 refusal

> _Note: this issue was identified against the code base at commit `d77066f62316dd461ed9fb5b230b90e1394b0ba4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetSparqlStatistics

## Description
Cause 1 of 1 — the GetSparqlStatistics route is not served at all, so the read half of the SPARQL/DFE statistics surface answers a non-modelled 501 where AWS answers a modelled 400.

AWS: Smithy (services/service-com-amazonaws-neptunedata-amazonneptunedataplane/smithy-model/com-amazonaws-neptunedata-amazonneptunedataplane.json): GetSparqlStatistics is bound to GET /sparql/statistics, is @readonly, takes no input, and returns {status: String (required), payload: Statistics (required)} on 200. Its modelled errors are AccessDeniedException (403), BadRequestException (400), ClientTimeoutException (408), ConstraintViolationException (400), IllegalArgumentException (400), InvalidArgumentException (400), InvalidParameterException (400), MissingParameterException (400), PreconditionsFailedException (400), ReadOnlyViolationException (400), StatisticsNotAvailableException (400), TooManyRequestsException (429) and UnsupportedOperationException (400). NotImplemented is not among them and 501 is not a status this operation can produce. Recorded behavior only for the particular refusal this check exercises: on a cluster whose writer uses a burstable instance class (db.t3.*/db.t4g.*), where Neptune turns DFE statistics off for the instance, the read is refused with HTTP 400, error code BadRequestException and the message "Statistics is disabled: /sparql/statistics" — fixed text "Statistics is disabled: " followed by the request's own route path ("/sparql/statistics" for this operation; the propertygraph family produces "/propertygraph/statistics" from the same template). The endpoint keeps serving graph traffic while refusing this read (the check's positive control — an execute_gremlin_query addV followed by a count traversal — passed against the same endpoint), and in the same run GetRDFGraphSummary in mode=basic and mode=detailed is already correctly refused with 400 BadRequestException, so this is not a bootstrap or connectivity gap: only this one route is missing.

Emulator: there is no handler for the operation. services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/ has get_propertygraph_statistics.rs but no get_sparql_statistics.rs, and src/ops/mod.rs builds the handler table purely by including the generated per-file module list, so the route falls through to the service's generic unrouted fallback. Every GET /sparql/statistics request is answered with HTTP 501, error code NotImplemented and the message "operation GET /sparql/statistics is not implemented in this emulator". Note the wording: this is the router's "is not implemented" fallback for an absent route, not the per-operation scaffold's "is scaffolded but not implemented" stub, and the suite report marked this failure neither ALREADY FILED nor OWNED. Two open issues touch the neighbourhood but cover neither this operation nor this check: 20261204T214204Z-neptunedata-dfe-statistics-on-a-burstable-t4g-writer.md covers GetPropertygraphStatistics and the POST ManageSparqlStatistics scaffold on the same route path, and 20261127T094259Z-neptunedata-ten-further-data-plane-checks-are-refused.md covers endpoint connect refusals.

Why: a client relying on AWS's behavior branches on the error code to decide what to do about missing statistics — BadRequestException "Statistics is disabled: ..." means this cluster will never serve statistics and the client should stop asking, while StatisticsNotAvailableException means nothing has been computed yet and a refresh plus retry is worthwhile. A 501 with an unmodelled NotImplemented code matches neither: SDKs surface it as an unknown server-side failure, retry layers treat it as transient and retry forever, and any code path that reads statistics to explain why a graph summary is unavailable cannot run at all. It also makes the SPARQL statistics read surface wholly unusable even on a statistics-capable cluster, where the operation must return 200 with status and payload.

Fix: the GetSparqlStatistics handler does not exist and must be added (a get_sparql_statistics.rs under services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/, alongside the existing get_propertygraph_statistics.rs, so the generated op table in src/ops/mod.rs routes GET /sparql/statistics), together with the statistics state it reads: it must serve 200 {status, payload} where the cluster has statistics, emit BadRequestException with the route-naming "Statistics is disabled: <route>" message where DFE statistics are disabled for the cluster's instance class, and keep StatisticsNotAvailableException for a statistics-capable cluster with no run yet. The statistics-disabled notion is the same state the propertygraph handler needs, so it belongs in the service's shared statistics state rather than in either handler.

Traces: neptunedata.rdf-graph-summary-without-statistics-rejected.

## Evidence
Check neptunedata.rdf-graph-summary-without-statistics-rejected [mismatch]:
  File "check_neptunedata_rdf_graph_summary_without_statistics_rejected.py", line 40, in run
    assert got == stats_off, f"GetSparqlStatistics: expected {stats_off!r}, got {got!r}"
  AssertionError: GetSparqlStatistics: expected (400, 'BadRequestException', 'Statistics is disabled: /sparql/statistics'), got (501, 'NotImplemented', 'operation GET /sparql/statistics is not implemented in this emulator')

Diverging values, quoted exactly:
  expected HTTP status 400, code BadRequestException, message "Statistics is disabled: /sparql/statistics"
  actual   HTTP status 501, code NotImplemented, message "operation GET /sparql/statistics is not implemented in this emulator"
Message anatomy: "Statistics is disabled: " is the fixed text; "/sparql/statistics" is the request's route path, i.e. a value taken from the request, not a literal to hard-code per run.

Earlier assertions in the same check passed against the same endpoint, which bounds the defect to this one route:
  - execute_gremlin_query(gremlinQuery="g.addV('<label>')") succeeded and a count traversal read back 1 vertex (positive control: the endpoint serves data-plane traffic).
  - get_rdf_graph_summary(mode="basic") and get_rdf_graph_summary(mode="detailed") were both refused with (400, 'BadRequestException', 'Statistics are disabled, thus summary is also disabled.') as expected.

Source:
  services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/get_sparql_statistics.rs — does not exist (read refused: "not a file under the checkout").
  services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/mod.rs line 4 — the op table is include!()d from the generated per-file module list, so an absent file means an absent route.
  services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/get_propertygraph_statistics.rs — the sibling route that does exist (252 lines), for comparison.

Smithy: GetSparqlStatistics http {method: GET, uri: /sparql/statistics, code: 200}; errors include BadRequestException (httpError 400) and StatisticsNotAvailableException (httpError 400); NotImplemented/501 is not modelled.

## Steps to Reproduce
1. Create a Neptune cluster in private subnets with a single writer instance on a burstable class (DBInstanceClass="db.t4g.medium", Engine="neptune", IAM database authentication enabled) and wait for the instance to report DBInstanceStatus "available"; read Endpoint and Port from describe_db_clusters.
2. Point a botocore "neptunedata" client at https://<Endpoint>:<Port>.
3. Positive control: execute_gremlin_query(gremlinQuery="g.addV('<label>')"), then execute_gremlin_query(gremlinQuery="g.V().hasLabel('<label>').count()") and confirm the count is 1 — the endpoint serves data-plane traffic.
4. Call get_rdf_graph_summary(mode="basic") and get_rdf_graph_summary(mode="detailed"): both are refused with HTTP 400 BadRequestException "Statistics are disabled, thus summary is also disabled." (these already match).
5. Call get_sparql_statistics() with no arguments.
   AWS: HTTP 400, Error.Code "BadRequestException", Error.Message "Statistics is disabled: /sparql/statistics" (fixed text plus the request's route path).
   Emulator: HTTP 501, Error.Code "NotImplemented", Error.Message "operation GET /sparql/statistics is not implemented in this emulator".
6. For the success side of the same route, repeat on a non-burstable writer class (e.g. db.r6g.large) once statistics exist: AWS answers HTTP 200 with the modelled {status, payload} Statistics body; the emulator answers the same 501 because the route is absent regardless of cluster shape.
