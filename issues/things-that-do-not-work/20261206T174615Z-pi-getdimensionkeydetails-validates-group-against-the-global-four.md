Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pi.instance-metric-and-dimension-vocabulary-rejected
Issue-Shape-Id: com.amazonaws.pi#PerformanceInsightsv20180227
Issue-Key: pi.instance-metric-and-dimension-vocabulary-rejected|run#16|AssertionError|assert got == group_refused, f"expected db.wait_event to be refused as a group, got {got!r}"
Issue-Commit: 943d7e46064b32ea01cbb44aeeb765d92d4f156f

# pi GetDimensionKeyDetails validates Group against the global four-group vocabulary instead of the data source's engine, so a group the engine does not support earns the wrong refusal sentence (and a DocumentDB-only group is accepted on an RDS MySQL instance)

> _Note: this issue was identified against the code base at commit `943d7e46064b32ea01cbb44aeeb765d92d4f156f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDimensionKeyDetails

## Description
Cause 1 of 1: GetDimensionKeyDetails refuses an unsupported Group with a generic "unknown value" sentence derived from the model's flat list of group names, never from the engine behind the data source the Identifier names. Failing check: pi.instance-metric-and-dimension-vocabulary-rejected.

AWS: Smithy: GetDimensionKeyDetails.Group (RequestString, len 0..256, pattern \S, required); modeled error InvalidArgumentException (HTTP 400, client). The member's own documentation scopes every group name to the engines that publish it — "db.execution_plan (Amazon RDS and Aurora only)", "db.lock_snapshot (Aurora only)", "db.query (Amazon DocumentDB only)", "db.sql (Amazon RDS and Aurora only)" — so the admissible set is a function of the data source's engine, not a fixed four-name list. Recorded behavior: against an RDS MySQL (engine `mysql`) instance with Performance Insights enabled, Group="db.wait_event" and Group="db.query" are each refused 400 InvalidArgumentException with the engine-scoped sentence whose fixed text is "The specified group isn't supported. GetDimensionKeyDetails for engine <engine> supports only the <groups> dimension groups. Set Group to \"<group>\", and try again." — the variable parts are the data source's engine (here `mysql`, from the instance the Identifier resolves to) and the group name(s) that engine does support (here `db.sql`); everything else is fixed text. db.query is a legal group name in the model's list yet is refused on this engine, because it is DocumentDB-only.

Emulator: the same two calls are refused 400 InvalidArgumentException with the message "db.wait_event group is unknown. Valid values are: db.execution_plan, db.lock_snapshot, db.query, db.sql" — a different sentence, naming the global vocabulary rather than the engine and the group the engine admits. And by construction db.query, being in that global list, is not refused at all on an RDS MySQL source: the handler accepts it and proceeds to the key lookup. services/service-com-amazonaws-pi-performanceinsightsv20180227/src/ops/get_dimension_key_details.rs:222-224 looks the group up in the module-level DETAIL_GROUPS table (lines 425-458) via detail_group() and formats unknown_group_message() (lines 403-406); the handler's own doc comment at lines 18-22 and 419-422 states deliberately that the engine restrictions are "not re-decided here", which is the defect. The same engine-blindness sits on the RequestedDimensions arm (lines 233-253 / unknown_dimension_message at 376-383), which for db.sql on mysql would answer "db.sql.tokenized_id dimension is unknown. Valid values are: db.sql.statement, statement" where AWS answers the engine-scoped "The specified dimensions aren't supported. GetDimensionKeyDetails for engine <engine> supports only the [db.sql.statement] dimensions. Set RequestedDimensions to \"[statement]\" or \"[db.sql.statement]\", and try again." — the check does not reach that assertion, so that half is Hypothesis: it follows from the same table-only validation, not from replay output.

Why: a client that keys off the refusal text or off which groups an engine admits is misled twice. It cannot distinguish "this group does not exist" from "this engine does not publish this group", and it loses AWS's remediation clause that names the group to retry with; worse, asking a DocumentDB-only group (db.query) of an RDS MySQL source succeeds through validation here while AWS refuses it, so code that discovers supported groups by probing concludes the wrong capability set for the engine.

Fix: the Group (and RequestedDimensions) validation in the GetDimensionKeyDetails handler must resolve the data source's engine first — the same resolution the handler already performs later for the (ServiceType, Identifier) pair — and admit only the groups/dimensions that engine publishes, emitting the engine-scoped InvalidArgumentException sentence; the shared group/dimension vocabulary belongs beside the engine-to-group mapping that ListAvailableResourceDimensions reads, not in a flat per-operation table.

Traces: pi.instance-metric-and-dimension-vocabulary-rejected (the check's earlier ListAvailableResourceMetrics metric-type assertions pass; it fails on the first GetDimensionKeyDetails group refusal).

## Evidence
Check pi.instance-metric-and-dimension-vocabulary-rejected, assertion at check_pi_instance_metric_and_dimension_vocabulary_rejected.py:143:

Expected (code, message):
  ('InvalidArgumentException', 'The specified group isn\'t supported. GetDimensionKeyDetails for engine mysql supports only the db.sql dimension groups. Set Group to "db.sql", and try again.')
Actual (code, message):
  ('InvalidArgumentException', 'db.wait_event group is unknown. Valid values are: db.execution_plan, db.lock_snapshot, db.query, db.sql')

AssertionError: expected db.wait_event to be refused as a group, got ('InvalidArgumentException', 'db.wait_event group is unknown. Valid values are: db.execution_plan, db.lock_snapshot, db.query, db.sql')

Status and code agree (400 / InvalidArgumentException); the message diverges. Fixed text of the AWS sentence: "The specified group isn't supported. GetDimensionKeyDetails for engine ", " supports only the ", " dimension groups. Set Group to \"", "\", and try again." Variable parts: the engine of the data source the Identifier names (here mysql) and the group name(s) that engine supports (here db.sql) — both from the request/state, not literals of this run.

Source: services/service-com-amazonaws-pi-performanceinsightsv20180227/src/ops/get_dimension_key_details.rs lines 222-224 (detail_group lookup), 403-406 (unknown_group_message), 425-458 (DETAIL_GROUPS global table), 18-22 and 419-422 (comment stating engine restrictions are intentionally not applied here).

## Steps to Reproduce
1. Create an RDS MySQL DB instance (Engine=mysql) with EnablePerformanceInsights=True and wait for DBInstanceStatus=available; read its DbiResourceId (db-<ID>).
2. pi.get_dimension_key_details(ServiceType='RDS', Identifier=<DbiResourceId>, Group='db.wait_event', GroupIdentifier='io-wait').
   Expected: 400 InvalidArgumentException, message "The specified group isn't supported. GetDimensionKeyDetails for engine mysql supports only the db.sql dimension groups. Set Group to \"db.sql\", and try again."
   Actual: 400 InvalidArgumentException, message "db.wait_event group is unknown. Valid values are: db.execution_plan, db.lock_snapshot, db.query, db.sql".
3. Repeat with Group='db.query' (DocumentDB-only) on the same MySQL source: AWS refuses with the same engine-scoped sentence; the emulator does not refuse the group at all.
4. Replay check pi.instance-metric-and-dimension-vocabulary-rejected to confirm.
