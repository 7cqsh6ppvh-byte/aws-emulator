Issue-Source: trace-sweep-divergence
Issue-Trace: glue-cflog-get-tables-paginated-and-filtered
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-cflog-get-tables-paginated-and-filtered glue-tsd-next-token-reused-across-databases glue-workflow-trigger-lifecycle
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|GetTables|2xx->2xx|$.NextToken
Issue-Key: glue|GetTables|2xx->2xx|$.TableList[*]
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Edges[*].DestinationId
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Edges[*].SourceId
Issue-Key: glue|GetWorkflow|2xx->2xx|$.Workflow.Graph.Nodes[*].UniqueId
Issue-Commit: f9400cd494430d5d508a942065ec2159c4da97a1

# glue GetTables paging and GetWorkflow graph ids diverge (3 causes)

> _Note: this issue was identified against the code base at commit `f9400cd494430d5d508a942065ec2159c4da97a1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetTables, GetWorkflow

## Description
This bundle carries 3 net-new divergence clusters, each its own cause, all in glue and all sharing one fault: an opaque value the service is supposed to mint - a pagination continuation token, a page boundary, a workflow graph node id - is synthesized by the emulator in a form and with a meaning that are not the service's. A fixer must close ALL THREE causes before submitting.

Cause 1 of 3: the GetTables NextToken is a base64-encoded internal-state document rather than a token of the service's form (fixture glue-cflog-get-tables-paginated-and-filtered, step task#6; same cluster also at glue-tsd-next-token-reused-across-databases#task#8).
AWS: Smithy (services/service-com-amazonaws-glue-awsglue) GetTables is @paginated (inputToken NextToken, outputToken NextToken, pageSize MaxResults, glue#CatalogGetterPageSize @range 1..100) and NextToken targets glue#Token, a plain string with no documented structure. Its form is therefore recorded behavior only: the recording's continuation tokens are short opaque tokens of one shape class, and the replay asserts that shape rather than the literal value ('<shaped-not-asserted>'). The literal token bytes are a per-run value and are NOT the requirement; its form class is.
Emulator: answers 200 with a NextToken that is base64 of a JSON document carrying its own internal cursor state - it decodes to {"expiration":{"seconds":<epoch>,"nanos":<n>},"position":"<base64 cursor blob>"} - which the shape check classifies as a different kind of value than the token AWS returns (a long structured payload embedding a wall-clock expiry, against a short opaque token).
Why: a client treats NextToken as an opaque handle but its form is still part of the wire contract - tooling, proxies and recorded-request comparisons that validate or bound the token (glue#Token values are carried in query/body positions with length limits; ListConnectionTypes' own NextToken is even modelled @length 1..2048 @pattern ^[-a-zA-Z0-9+=/:_]*$) see a value of the wrong class, and a token embedding a clock expiry makes paging fail by elapsed time rather than by cursor validity, which AWS's recorded token does not do. It also leaks the emulator's internal cursor to callers.
Fix: the pagination-token encoder behind the GetTables handler in the glue service crate (shared by the catalog getters) - mint an opaque token of the service's form and keep the cursor and any expiry in emulator state keyed by that token, instead of serializing the cursor document into the token.
Traces: glue-cflog-get-tables-paginated-and-filtered#task#6, glue-tsd-next-token-reused-across-databases#task#8.

Cause 2 of 3: with an Expression filter, GetTables packs its pages and terminates paging a page early, so the final page's contents and NextToken do not match AWS's (fixture glue-cflog-get-tables-paginated-and-filtered, step task#7).
AWS: GetTables takes Expression (glue#FilterString) plus MaxResults/NextToken and returns TableList + NextToken. The interaction of the filter with the page boundary is not modelled, so this is recorded behavior only: the recording shows AWS returning a page carrying ONE table and still carrying a NextToken at this step - i.e. a filtered page may contain fewer entries than the caller's MaxResults and still be followed by another page, and paging ends only when the service has no further position to hand back. Hypothesis: AWS pages over the catalog's table list and applies Expression within each page, so the filter removes entries from a page without pulling entries forward from the next one.
Emulator: answers 200 with TWO tables in that page ($.TableList[1] is extra: the 'elb_logs' table the recording does not return at this step) and NO NextToken ($.NextToken missing where the recording has one), i.e. it applies the filter first and then fills pages to capacity, finishing the enumeration one page earlier than the service does.
Why: a client that pages this API sees a different page boundary than AWS gives it - a caller that sizes buffers or asserts per-page counts from MaxResults gets more entries in a page than the service would return, and a caller that keys 'done' off the absence of NextToken stops at a different point than it would against AWS. Any consumer replaying a recorded sequence of (NextToken, page) pairs diverges from the second page onwards. The table names and database name in the recording are that fixture's own values; the requirement is the page composition and the presence of the continuation token.
Fix: the GetTables handler's pagination/filter ordering in the glue service crate - apply Expression within the page the cursor selects and emit NextToken whenever a further position exists, rather than filtering the whole list and repacking pages.
Traces: glue-cflog-get-tables-paginated-and-filtered#task#7.

Cause 3 of 3: GetWorkflow derives graph node ids from the component's type and name instead of minting the service's node id (fixture glue-workflow-trigger-lifecycle, step task#7).
AWS: Smithy glue#Node.UniqueId targets NameString (@length 1..255) and is documented 'The unique Id assigned to the node within the workflow'; glue#Edge.SourceId / .DestinationId are 'The unique [id] of the node within the workflow where the edge starts/ends', and Node also carries Name ('The name of the Glue component represented by the node') and Type separately. The id's form is not modelled, so this is recorded behavior only: the recording's UniqueId/SourceId/DestinationId are opaque ids the service assigns, of a shape class the replay asserts ('<shaped-not-asserted>') and which is not the component name - the component's own name is already returned in Node.Name.
Emulator: answers 200 with ids it templates from the node type and the component name - UniqueId 'TRIGGER_<trigger name>' and 'JOB_<job name>', and the edge's SourceId/DestinationId the same strings - which the shape check classifies as a different kind of value than the assigned id AWS returns. The specific names in the recording come from the fixture's requests and are not the requirement; the id's form, and its independence from the component name, are.
Why: UniqueId is the handle a client uses to join Edges to Nodes and to address a node across workflow updates. Deriving it from the name makes the id change when a component is renamed and collide when the same component name appears twice in a graph, and it duplicates Node.Name instead of carrying the workflow-scoped identity - so a client that stores node ids, or that distinguishes a node's id from its name, is wrong against the real service.
Fix: the GetWorkflow graph builder / workflow state in the glue service crate - assign and persist a workflow-scoped node id per graph node and emit it in Node.UniqueId and in Edge.SourceId/DestinationId, leaving the component name to Node.Name.
Traces: glue-workflow-trigger-lifecycle#task#7.

Open issues that discuss this ground but do NOT own these clusters (the sweep reports all three unowned, so a fix closed against them would never re-run these steps): 20261130T033634Z-glue-3-net-new-causes-read-responses-carry.md names fixture glue-workflow-trigger-lifecycle in its replay pointer with NO step, so cause 3 is unbound from it; 20261206T015351Z-glue-publishdataqualityresultv2-mints-a-resultid-whose-form-is.md is the same class of fault (an emulator-minted id of the wrong form) on a different operation and owns only its own step.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, 1709 steps, 1593 passed, score 93.2%). All three clusters are verdict=mismatch, service=glue, stub_path empty, owned_by empty.

Cause 1 - glue-cflog-get-tables-paginated-and-filtered#task#6, GetTables, divergence key service=glue|GetTables|status=200->200|keys=$.NextToken, expected status 200 / actual 200, affected also glue-tsd-next-token-reused-across-databases#task#8:
  $.NextToken: value_mismatch - expected '<shaped-not-asserted>' (the recording's token form), got 'eyJleHBpcmF0aW9uIjp7InNlY29uZHMiOjE3OTY2ODk3MDYsIm5hbm9zIjo0MTk3NjIyN30sInBvc2l0aW9uIjoiKy9VY2NZcXYvNWJsazRUR21Uemdzb3JVaVlDUFp2TklZWEpSd3duNTQwOCtPR3R4WlliaTJDQW9CNDVKUDA2U2l4TGxJN1NCRzlHVFJYSlJjSTUrb21ZWGtZckUyVElkYzZWaXRnQWlKWHVwYmh5bUVrM1k3NVJ5VU01M0tzMzQ0VUVTdEk2Q3Vsa21XUk1OIn0=', which base64-decodes to {"expiration":{"seconds":1796689706,"nanos":41976227},"position":"+/UccYqv/5blk4TGmTzgsorUiYCPZvNIYXJRwwn5408+OGtxZYbi2CAoB45JP06SixLlI7SBG9GTRXJRcI5+omYXkYrE2TIdc6VitgAiJXupbhymEk3Y75RyUM53Ks344UEStI6CulkmWRMN"}. The digits in the expiration and the cursor bytes are per-run; the structured form is the divergence.

Cause 2 - glue-cflog-get-tables-paginated-and-filtered#task#7, GetTables, divergence key service=glue|GetTables|status=200->200|keys=$.NextToken,$.TableList[1], expected status 200 / actual 200:
  $.NextToken: missing - expected a continuation token ('<shaped-not-asserted>'), got None.
  $.TableList[1]: extra - expected None, got the 'elb_logs' table of database sim2real_probe_cflog_pg_<suffix> (TableType EXTERNAL_TABLE, Parameters {'EXTERNAL': 'TRUE', 'skip.header.line.count': '2'}).
  So AWS returned 1 table + NextToken at this step and the emulator returned 2 tables and ended paging.

Cause 3 - glue-workflow-trigger-lifecycle#task#7, GetWorkflow, divergence key service=glue|GetWorkflow|status=200->200 over 4 keys, expected status 200 / actual 200:
  $.Workflow.Graph.Nodes[0].UniqueId: value_mismatch - expected '<shaped-not-asserted>', got 'TRIGGER_sim2real-probe-glue-glue-trg-<suffix>'
  $.Workflow.Graph.Nodes[1].UniqueId: expected '<shaped-not-asserted>', got 'JOB_sim2real-probe-glue-glue-job-<suffix>'
  $.Workflow.Graph.Edges[0].SourceId: expected '<shaped-not-asserted>', got 'TRIGGER_sim2real-probe-glue-glue-trg-<suffix>'
  $.Workflow.Graph.Edges[0].DestinationId: expected '<shaped-not-asserted>', got 'JOB_sim2real-probe-glue-glue-job-<suffix>'
  The trigger/job names (and their fixture suffix) are the fixture's own request values; the divergence is that the id is the type-prefixed component name at all.

## Steps to Reproduce
1. Clone this checkout, boot the emulator from it, and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture glue-cflog-get-tables-paginated-and-filtered, step task#6 (and glue-tsd-next-token-reused-across-databases, step task#8) - call GetTables with MaxResults so a second page exists and base64-decode the returned NextToken: it is a JSON document carrying an 'expiration' {seconds,nanos} and a 'position' cursor blob instead of an opaque token of the service's form.
3. Cause 2: replay fixture glue-cflog-get-tables-paginated-and-filtered, step task#7 - continue that paged GetTables with the Expression filter in place: the emulator returns two tables in the page and omits NextToken, where the recording returns one table and a NextToken.
4. Cause 3: replay fixture glue-workflow-trigger-lifecycle, step task#7 - create a workflow with a trigger that starts a job, then call GetWorkflow with IncludeGraph=true: every Node.UniqueId and every Edge.SourceId/DestinationId is 'TRIGGER_<name>' / 'JOB_<name>' rather than an id assigned to the node.
