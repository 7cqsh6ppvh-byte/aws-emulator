Issue-Source: trace-sweep-divergence
Issue-Trace: lakeformation-data-cells-filter-lifecycle
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lakeformation-data-cells-filter-lifecycle
Issue-Shape-Id: com.amazonaws.lakeformation#AWSLakeFormation
Issue-Key: lakeformation|ListDataCellsFilter|4xx->2xx|$.Message
Issue-Key: lakeformation|ListDataCellsFilter|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lakeformation|ListDataCellsFilter|4xx->2xx|status
Issue-Commit: c9e73f253fe9650f156fa11403e003057494c3eb

# Lake Formation ListDataCellsFilter accepts an empty TableResource.CatalogId with HTTP 200 instead of 400 InvalidInputException

> _Note: this issue was identified against the code base at commit `c9e73f253fe9650f156fa11403e003057494c3eb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDataCellsFilter

## Description
This is ONE issue with ONE cause. A fixer must close that one cause before submitting.

Cause 1 of 1: ListDataCellsFilter does not reject a request whose Table.CatalogId is present but empty/blank — it answers a successful listing instead of the modeled client error.

AWS: Smithy com.amazonaws.lakeformation#AWSLakeFormation — ListDataCellsFilter is POST /ListDataCellsFilter, code 200, input ListDataCellsFilterRequest {Table: TableResource, NextToken, MaxResults (@range 1..1000)}, and it models InvalidInputException (errorKind client, httpError 400, member Message: MessageString, documented "The input provided was not valid."). Inside TableResource, CatalogId targets CatalogIdString with @length min 1 max 255 and is documented "The identifier for the Data Catalog. By default, it is the account ID of the caller." CatalogId is therefore optional — when it is absent the service defaults it to the caller's account — but when it IS supplied it must satisfy @length min 1, so a present-but-empty (or whitespace-only) CatalogId is invalid input and AWS answers HTTP 400 InvalidInputException with x-amzn-errortype set to InvalidInputException and body member Message. Per the recorded response, AWS words this error class for this member as "CatalogId should not be null or empty": that whole sentence is FIXED text and it names the offending member; the only variable part of the template is the member name ("CatalogId") taken from the request path that failed validation — no account id, catalog id, database name, table name or request id appears in it. Everything else about the recorded response (the 400 status, the InvalidInputException errortype header, the Message member) is model-stated.

Emulator: the same request is accepted. The replayed step returns HTTP 200 with a normal ListDataCellsFilter listing body — no x-amzn-errortype header at all and no $.Message member (replay detail: "status: expected 400, got 200; $.Message: missing (expected 'CatalogId should not be null or empty', got None); $headers.x-amzn-errortype: missing"). So the emulator never applies CatalogIdString's @length min 1 to TableResource.CatalogId on this operation and treats a blank catalog identifier as if the member had been omitted (i.e. as a default-to-caller-account request) rather than as invalid input.

Why: a client that relies on AWS's validation to catch a mis-resolved catalog identifier gets a silent false success. Code that builds Table={CatalogId: <resolved account id>, DatabaseName: ..., Name: ...} and whose account/catalog lookup returned an empty string sees HTTP 200 and a filter list that was actually computed against the caller's default catalog, not the (empty, wrong) one it asked for. Against real Lake Formation the same call raises InvalidInputException and the bug is found at the call site; against the emulator the error path is never exercised, so negative tests asserting 400/InvalidInputException/"CatalogId should not be null or empty" pass vacuously and cross-account/cross-catalog listing logic is validated against the wrong catalog. Note the separate open issue 20261128T185441Z-cloudformation-glue-lakeformation-... covers the OPPOSITE direction (an unfiltered call carrying NO Table being wrongly refused 400 with this same message); it does not cover this cause, which is a supplied-but-empty CatalogId that must be refused and is not. Both must hold: absent Table/CatalogId => 200 defaulting to the caller's account; present-but-empty CatalogId => 400 InvalidInputException.

Fix: the lakeformation ListDataCellsFilter handler's input validation — apply the TableResource member constraints (CatalogIdString @length min 1, and the same for DatabaseName/Name) to the Table filter before the listing is served, and on violation serialize InvalidInputException as HTTP 400 with the x-amzn-errortype header and a Message of the fixed text "CatalogId should not be null or empty" naming the failing member. Only a wholly absent CatalogId may fall through to the caller's-account default.

Traces: lakeformation-data-cells-filter-lifecycle#task#8

## Evidence
Replay of wire fixture corpus simparity-wire-aws-v1 (emulator up; /__admin/health 200).

Divergence cluster service=lakeformation|ListDataCellsFilter|status=400->200|keys=$.Message,$headers.x-amzn-errortype,status
  verdict: mismatch
  fixture_id: lakeformation-data-cells-filter-lifecycle
  step_key: task#8
  affected: lakeformation-data-cells-filter-lifecycle#task#8 (affected_count 1)

Expected (recorded AWS response):
  HTTP 400
  headers: x-amzn-errortype: InvalidInputException (shaped, value not asserted)
  body: {"Message": "CatalogId should not be null or empty"}

Actual (emulator):
  HTTP 200
  $.Message: missing (got None)
  $headers.x-amzn-errortype: missing (got None)
  body: a successful ListDataCellsFilter listing

Message anatomy: "CatalogId should not be null or empty" is entirely fixed text for this error class; its only template slot is the member name CatalogId, taken from the request member that failed validation. No per-run value (account id, request id, timestamp, generated filter name) appears in it, so it is reproducible verbatim.

Model backing (smithy_query on services/service-com-amazonaws-lakeformation-awslakeformation/smithy-model/com-amazonaws-lakeformation-awslakeformation.json):
  ListDataCellsFilter: http {POST /ListDataCellsFilter, code 200}; errors include InvalidInputException {errorKind client, httpError 400}
  TableResource.CatalogId -> CatalogIdString, length {min 1, max 255}, doc "The identifier for the Data Catalog. By default, it is the account ID of the caller."
  InvalidInputException: structure {Message: MessageString}, doc "The input provided was not valid."

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Call lakeformation ListDataCellsFilter with a Table filter whose CatalogId is present but empty, e.g. POST /ListDataCellsFilter with body {"Table": {"CatalogId": "", "DatabaseName": "<existing db>", "Name": "<existing table>"}} (equivalently `lf.list_data_cells_filter(Table={'CatalogId': '', 'DatabaseName': db, 'Name': tbl})`).
3. Expect: HTTP 400 with header x-amzn-errortype: InvalidInputException and body {"Message": "CatalogId should not be null or empty"}.
4. Observed: HTTP 200 with a ListDataCellsFilter listing body, no x-amzn-errortype header and no Message member.
5. Or replay fixture lakeformation-data-cells-filter-lifecycle, step task#8, from trace set simparity-wire-aws-v1.
6. Regression guard for the adjacent contract: a call with NO Table member at all must still answer HTTP 200 and default the catalog to the caller's account (see open issue 20261128T185441Z-cloudformation-glue-lakeformation-...).
