Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync.js-resolver-util-http-restricted-response-header-rejected appsync.js-resolver-util-transform-builds-dynamodb-expressions appsync.resolver-util-unauthorized-denies-field-but-serves-sibling
Issue-Shape-Id: com.amazonaws.appsync#AWSDeepdishControlPlaneService
Issue-Key: appsync.js-resolver-util-http-restricted-response-header-rejected|run#28|AssertionError|assert got == want, f"the response's errors were {got!r}"
Issue-Key: appsync.js-resolver-util-transform-builds-dynamodb-expressions|run#25|AssertionError|assert flt == want_filter, f"toDynamoDBFilterExpression gave {flt!r}"
Issue-Key: appsync.resolver-util-unauthorized-denies-field-but-serves-sibling|run#30|AssertionError|assert err.get("message") == "Not Authorized to access secret on type String", (
Issue-Commit: 87d5d169e0766d612a8b1789fe9c358f10c95215

# appsync: 3 net-new causes — APPSYNC_JS util helper fidelity (restricted-response-header errorType/message, toDynamoDBFilterExpression `between` placeholders, util.unauthorized() denial message)

> _Note: this issue was identified against the code base at commit `87d5d169e0766d612a8b1789fe9c358f10c95215`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GraphQL data plane (POST <GRAPHQL uri>) — APPSYNC_JS resolver `util` helpers

## Description
Three independent defects in the emulator's APPSYNC_JS resolver runtime. All three resolvers now RUN (so this is not the "APPSYNC_JS sandbox has no `util`" cause already open as 20261114T140817Z-appsync-7-net-new-causes-the-graphql-data.md, nor any of the appsync__dynamodb resolver issues); what diverges is the value each helper produces and the error document the data plane serves for it. None of the open appsync issues carries any of these three checks.

Cause 1 of 3: util.http restricted-response-header denial is served with a non-AppSync errorType and AppSync's message is re-worded.
AWS: Not in the Smithy control-plane model — this is the GraphQL data plane; AWS documents it (util.http helpers: https://docs.aws.amazon.com/appsync/latest/devguide/http-helpers-in-utils-http-js.html) and the recording pins it. util.http.addResponseHeader/addResponseHeaders put custom headers on the HTTP answer (object values arrive as their JSON text, numbers as their decimal text). A header name under the reserved `x-amz-` prefix is WITHHELD — only the exact `x-amz-` prefix is reserved, a neighbour such as `x-amzsim-...` is served — and the field is answered inside HTTP 200 with exactly one GraphQL error whose `errorType` is `ResponseHeaderError` and whose `message` is `The header name <name> is restricted and cannot be included as a custom header.` The fixed text is `The header name ` … ` is restricted and cannot be included as a custom header.`; the only variable part is `<name>`, the rejected header name taken verbatim from the resolver's addResponseHeader call. `path` is the field path.
Emulator: status, header withholding and `path` are right, but the error document is `{path: ["stamp"], errorType: "Code", message: "The response header is restricted and cannot be set: <name>"}` — the classification token is `Code` (not an AppSync errorType at all; it reads like an error-envelope key leaking into the field error in place of the classification) and the message is the emulator's own wording rather than AWS's.
Why: clients and resolvers branch on `errorType`; `Code` matches nothing, so a restricted-header denial is indistinguishable from an unclassified failure, and anything matching the documented message text (tests, log pipelines, retry rules) never fires.
Fix: the GraphQL data-plane field-error serializer for APPSYNC_JS util.http denials — the errorType classification and the restricted-header message template.
Traces: appsync.js-resolver-util-http-restricted-response-header-rejected.

Cause 2 of 3: util.transform.toDynamoDBFilterExpression names the `between` value placeholders with a generic counter instead of the documented _start/_end suffixes.
AWS: Not in the Smithy model (data plane); AWS documents it (transformation helpers: https://docs.aws.amazon.com/appsync/latest/devguide/transformation-helpers-in-utils-transform-js.html) and the recording pins it. A `between: [low, high]` clause on attribute `<a>` renders as `(#<a> BETWEEN :<a>_between_start AND :<a>_between_end)` and contributes expressionValues keyed `:<a>_between_start` and `:<a>_between_end`. The clause text and the placeholder keys are derived from the attribute name in the request — the attribute names, the bound values and the number of clauses all come from the resolver's input, so only the suffix grammar (`_between_start` / `_between_end`) is the requirement.
Emulator: renders `(#<a> BETWEEN :<a>_between AND :<a>_between_1)` and keys the values `:<a>_between` / `:<a>_between_1` — a bare name plus an ordinal counter. The `eq` and `beginsWith` clauses, the AND-joining and expressionNames all match; only the `between` placeholder naming diverges (the condition-helper assertion in the same check is never reached, so nothing is claimed about it here).
Why: resolver code that merges or rewrites the helper's output by placeholder key (the documented pattern for adding extra bound values, or for stitching a generated filter into a hand-written expression) silently loses or mismatches the range bounds, and the resulting DynamoDB request is refused with ValidationException in real AWS while appearing to work against the emulator.
Fix: the util.transform expression builder in the APPSYNC_JS runtime — the `between` operator's placeholder-name derivation (expression text and expressionValues keys must agree on `_between_start`/`_between_end`).
Traces: appsync.js-resolver-util-transform-builds-dynamodb-expressions.

Cause 3 of 3: util.unauthorized()'s denial message names the parent type instead of the denied field's type.
AWS: Not in the Smithy model (data plane); recorded behavior. A resolver calling util.unauthorized() denies ONLY its field inside HTTP 200: the field is present and null, its response handler never runs, a sibling field in the same document still resolves, and exactly one error is returned with `errorType` `Unauthorized`, `path` the denied field, and `message` `Not Authorized to access <fieldName> on type <the denied field's GraphQL type>`. The fixed text is `Not Authorized to access ` … ` on type `; the two variable parts are the field's name and its declared type, both read from the API's schema (for `Query { secret: String }` that is `Not Authorized to access secret on type String`).
Emulator: the status, the nulled field, the suppressed response handler, the resolving sibling, the single error, its `errorType` and its `path` are all correct, but the message is built from the ENCLOSING type — `Not Authorized to access secret on type Query` — so the second variable part is taken from the wrong place in the schema.
Why: the message is the only part of an Unauthorized field error that says what was denied; clients that surface or match it report the wrong type, and any assertion on AWS's wording fails.
Fix: the APPSYNC_JS resolver denial path in the GraphQL data plane — the Unauthorized message builder must interpolate the denied field's declared type, not its parent type.
Traces: appsync.resolver-util-unauthorized-denies-field-but-serves-sibling.

## Evidence
Cause 1 — appsync.js-resolver-util-http-restricted-response-header-rejected:
  expected errors == [(["stamp"], "ResponseHeaderError", "The header name x-amz-sim-note is restricted and cannot be included as a custom header.")]
  got      errors == [(["stamp"], "Code", "The response header is restricted and cannot be set: x-amz-sim-note")]
  (tuple is (path, errorType, message); HTTP 200 and the withheld header were correct)

Cause 2 — appsync.js-resolver-util-transform-builds-dynamodb-expressions:
  expected filter == {"expression": "(#status = :status_eq) AND (#size BETWEEN :size_between_start AND :size_between_end) AND (begins_with(#title,:title_beginsWith))",
                      "expressionValues": {":status_eq": {"S": <status>}, ":size_between_start": {"N": <low>}, ":size_between_end": {"N": <high>}, ":title_beginsWith": {"S": <prefix>}}, ...}
  got      filter == {"expression": "(#status = :status_eq) AND (#size BETWEEN :size_between AND :size_between_1) AND (begins_with(#title,:title_beginsWith))",
                      "expressionValues": {":status_eq": {"S": ...}, ":size_between": {"N": 2}, ":size_between_1": {"N": 9}, ":title_beginsWith": {"S": "draft-"}}, "expressionNames": {"#status": "status", "#size": "size", "#title": "title"}}
  (expressionNames, eq and beginsWith clauses matched; only the between placeholders diverge)

Cause 3 — appsync.resolver-util-unauthorized-denies-field-but-serves-sibling:
  schema: type Query { secret: String, open: String }; Query.secret resolver calls util.unauthorized()
  expected message == "Not Authorized to access secret on type String"
  got      message == "Not Authorized to access secret on type Query"
  (HTTP 200, data.secret null, data.open served, single error, errorType "Unauthorized", path ["secret"] all matched)

## Steps to Reproduce
Re-replay the three behavioral checks listed in trace_ids. Each one, against the emulator:

Cause 1: CreateGraphqlApi (API_KEY) -> CreateApiKey -> StartSchemaCreation with `type Query { stamp(note: String!): String }` -> CreateDataSource type NONE -> CreateResolver on Query.stamp with runtime APPSYNC_JS 1.0.0 whose request() calls util.http.addResponseHeader('x-sim-note', ...), util.http.addResponseHeaders({'x-sim-count':7,'x-sim-meta':{kind:'probe'}}), util.http.addResponseHeader('x-amz-sim-note', ...) and util.http.addResponseHeader('x-amzsim-note', ...). POST the query with the x-api-key header: the response is 200 and withholds x-amz-sim-note, but body.errors[0].errorType is "Code" and the message is the emulator's wording instead of "The header name x-amz-sim-note is restricted and cannot be included as a custom header." with errorType "ResponseHeaderError".

Cause 2: same scaffolding with `type Query { expressions(status: String!, low: Int!, high: Int!, prefix: String!): String }` and an APPSYNC_JS resolver whose response() returns JSON.stringify({filter: util.transform.toDynamoDBFilterExpression({status:{eq:a.status}, size:{between:[a.low,a.high]}, title:{beginsWith:a.prefix}}), ...}). POST the query and json-decode data.expressions.filter: the BETWEEN clause and its expressionValues use :<attr>_between / :<attr>_between_1 instead of :<attr>_between_start / :<attr>_between_end.

Cause 3: same scaffolding with `type Query { secret: String, open: String }`, an APPSYNC_JS resolver on Query.secret whose request() calls util.unauthorized() (and whose response() returns 'leaked'), and a plain resolver on Query.open. POST `query { secret open }` with the x-api-key header: HTTP 200 with data.secret null, data.open served and one Unauthorized error on path ["secret"], but its message reads "... on type Query" instead of naming the field's declared type ("... on type String").
