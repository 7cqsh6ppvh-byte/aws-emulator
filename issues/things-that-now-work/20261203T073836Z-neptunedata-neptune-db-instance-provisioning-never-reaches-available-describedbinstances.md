Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected neptunedata.ml-model-transform-cancel-unknown-id-not-found neptunedata.opencypher-explain-update-query-refused-graph-unchanged neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Key: neptunedata.ml-model-transform-cancel-unknown-id-not-found|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Key: neptunedata.opencypher-explain-update-query-refused-graph-unchanged|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Key: neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected|_graph_client#1|AssertionError|raise AssertionError(f"the writer instance never became available; last status {state!r}")
Issue-Commit: ffecd61ce29fe7266586548a4b33dfb78fdbb74b

# Neptune DB instance provisioning never reaches "available": DescribeDBInstances reports DBInstanceStatus as null, or leaves it stuck at "creating" forever, blocking every data-plane check's setup

> _Note: this issue was identified against the code base at commit `ffecd61ce29fe7266586548a4b33dfb78fdbb74b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBInstances

## Description
Four behavioral checks listed under `### neptunedata` never reach a single neptunedata data-plane call. They fail in their fixture setup, while provisioning the Neptune cluster they query: after CreateDBCluster + CreateDBInstance, the checks poll DescribeDBInstances until the writer instance reports DBInstanceStatus == "available", and that never happens. This is a DISTINCT root cause from the two open issues 20261119T200025Z-neptunedata-is-still-unreachable-nothing-serves-the-cluster.md and 20261127T094259Z-neptunedata-ten-further-data-plane-checks-are-refused.md: those describe data-plane calls refused at connect on the published cluster endpoint, i.e. a client that got far enough to dial the endpoint. The four checks here never obtain an endpoint at all, because the control-plane instance they must wait on never becomes available. Two observable facets, filed together as one provisioning defect.

Cause 1 of 2: DescribeDBInstances returns a Neptune DB instance whose DBInstanceStatus carries no value.
  AWS:      Smithy (services/service-com-amazonaws-neptune-amazonrdsv19): DBInstance.DBInstanceStatus -> String, documented "Specifies the current state of this database." DescribeDBInstances returns DBInstanceMessage{DBInstances: [DBInstance]}. AWS always populates DBInstanceStatus on every returned DB instance; it is the member clients poll for lifecycle, and it is never empty for an instance that exists (DescribeDBInstances either returns the instance with a state, or refuses with DBInstanceNotFound). Immediately after CreateDBInstance the value is "creating", and it advances to "available" once the instance is provisioned.
  Emulator: DescribeDBInstances(DBInstanceIdentifier=<writer>) returns a DBInstances list with one element whose DBInstanceStatus has no value — the checks read `["DBInstances"][0]["DBInstanceStatus"]` and get None. The checks poll in a loop for up to ~1500 s and the value is still None at the deadline: `AssertionError: the cluster instance last reported status None`.
  Why:      A client cannot tell whether the instance is creating, available, failed, or deleting. Every waiter and every poll loop keyed on DBInstanceStatus (including botocore's DBInstanceAvailable waiter and the console-style "wait until available" pattern) either loops to its timeout or crashes on the missing state, so no caller can ever proceed from CreateDBInstance to using the cluster.
  Fix:      The Neptune DescribeDBInstances handler / its DBInstance serializer and the instance state record it reads — the instance's status field must always be serialized with the instance's current lifecycle state.
  Traces:   neptunedata.gremlin-status-unknown-well-formed-query-id-rejected, neptunedata.ml-model-transform-cancel-unknown-id-not-found, neptunedata.opencypher-explain-update-query-refused-graph-unchanged.

Cause 2 of 2: a created Neptune DB instance never transitions out of "creating".
  AWS:      recorded behavior only (the model states no lifecycle). CreateDBInstance returns the instance in state "creating"; AWS then provisions it and DescribeDBInstances subsequently reports "available" (several minutes for a real cluster). The recording shows the check succeeding against real AWS within its ~1500 s budget, so the transition to "available" does occur.
  Emulator: DescribeDBInstances keeps reporting DBInstanceStatus == "creating" for the whole polling window; the instance never advances to "available" and never reaches a terminal failure state either: `AssertionError: the writer instance never became available; last status 'creating'`.
  Why:      A client that follows the documented create-then-wait flow blocks forever. Because the writer instance never becomes available, the cluster's Endpoint/Port are never usable, so no neptunedata data-plane work can be attempted at all.
  Fix:      The Neptune CreateDBInstance handler and the instance lifecycle in the Neptune state store — the instance must advance from "creating" to "available" (and the same transition is needed for the cluster it joins) so describes observe the terminal state.
  Traces:   neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected.

Note on attribution: the suite lists all four checks under the `### neptunedata` heading, so this issue carries service `neptunedata`, but the diverging calls are the Neptune control-plane operations CreateDBInstance / DescribeDBInstances used by the neptunedata fixtures' setup.

## Evidence
Suite run: 0/33 passed for neptunedata; 4 mismatched, 29 errored (the 29 are OWNED by the two open unreachable-endpoint issues and are skipped here).

Cause 1 — expected vs actual:
  Expected: DescribeDBInstances(DBInstanceIdentifier=<writer>) -> DBInstances[0].DBInstanceStatus is a non-empty lifecycle string ("creating" then eventually "available").
  Actual:   DBInstances[0].DBInstanceStatus carries no value (None in botocore).
    check_neptunedata_gremlin_status_unknown_well_formed_query_id_rejected.py, line 85, in _graph_client
      assert state == "available", f"the cluster instance last reported status {state!r}"
    AssertionError: the cluster instance last reported status None
    (identical failure at line 91 of check_neptunedata_ml_model_transform_cancel_unknown_id_not_found.py and line 107 of check_neptunedata_opencypher_explain_update_query_refused_graph_unchanged.py)

Cause 2 — expected vs actual:
  Expected: after CreateDBInstance(DBInstanceClass="db.t4g.medium", Engine="neptune", DBClusterIdentifier=<cluster>), repeated DescribeDBInstances eventually reports DBInstanceStatus == "available".
  Actual:   DBInstanceStatus == "creating" for the entire polling window (bounded by min(1500 s, time_left-120)); never "available", never a terminal failure state.
    check_neptunedata_list_ml_model_transform_jobs_max_items_above_limit_rejected.py, line 105, in _graph_client
    AssertionError: the writer instance never became available; last status 'creating'

In both facets no neptunedata data-plane request is ever sent, so these failures say nothing about data-plane fidelity — they are control-plane provisioning divergences. Fixed text of the assertions above belongs to the checks, not to AWS; the requirement is the DBInstanceStatus value itself. Generated identifiers (sim2real-behav-grs-*, <name>-w), hosts and ports in the recordings are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Create the supporting network objects against the emulator: ec2.create_security_group + authorize_security_group_ingress on port 8182, then neptune.create_db_subnet_group with private subnet ids.
2. neptune.create_db_cluster(DBClusterIdentifier=<name>, Engine="neptune", DBSubnetGroupName=<name>, VpcSecurityGroupIds=[<sg>], EnableIAMDatabaseAuthentication=True, StorageEncrypted=True, DeletionProtection=False).
3. neptune.create_db_instance(DBInstanceIdentifier=<name>-w, DBClusterIdentifier=<name>, DBInstanceClass="db.t4g.medium", Engine="neptune", PubliclyAccessible=False).
4. Poll neptune.describe_db_instances(DBInstanceIdentifier=<name>-w)["DBInstances"][0]["DBInstanceStatus"] in a loop.
   -> Cause 1: the value has no content (None) and stays that way.
   -> Cause 2: the value is "creating" and never advances to "available" within ~1500 s.
5. Re-replay the four checks in trace_ids to confirm both facets; a fix must let setup obtain the cluster Endpoint/Port and proceed to the neptunedata calls.

## Resolution: both causes DECLINED — the state is always reported and the lifecycle converges

Closed without a behaviour change, with the rule both causes state pinned end to end by a new
suite, `core/router/tests/all/db_instance_status_is_reported_in_every_state.rs`.

Cause 1. Every answer that carries a `DBInstance` carries that instance's current lifecycle
state in `DBInstanceStatus`, with a non-empty value, through the one projection every handler
reports an instance through: `DbInstanceRecord::to_wire`
(`services/service-com-amazonaws-rds-amazonrdsv19/src/state/instances.rs`) reached through
`ComAmazonawsRdsAmazonrdsv19State::instance_to_wire`, and `state::instance_view` of
`services/service-com-amazonaws-neptune-amazonrdsv19`. The new suite asserts it on a graph
cluster's writer, a second graph member, an Aurora member and a standalone instance, through
six report shapes (by identifier, by ARN, the Region's whole report, and the `engine`,
`db-instance-id` and `db-cluster-id` filters) at four points of the lifecycle. The `None` the
three checks report is their own: their wait is `min(1500, ctx.time_left() - 400)`, `state` is
initialised to `None` before the loop, and under this environment's per-check budget the window
is negative, so `DescribeDBInstances` is never called once and no emulator response takes part
in the failure.

Cause 2. An accepted `CreateDBInstance` is answered in the transient `creating` status and
converges to `available` on the service's own clock, with no call of the caller's but a report:
`create_db_instance` stores the owed transition (`provisioning_to(DB_INSTANCE_STATUS_AVAILABLE,
…)`), `settle_due_transitions` materialises what the clock already owed at the top of every
handler, and `DbInstanceRecord::settle` applies it; a member waits for its cluster first. The
fourth check's single poll lands inside that span, milliseconds after the create returned (its
own deadline, `min(1500, ctx.time_left() - 120)`, is likewise exhausted), so only a ZERO
provisioning span would satisfy it — which is not AWS behaviour, and would remove the transient
window the sibling suites pin.

The data-plane facets these four checks would reach next are not this report's: they belong to
`20261127T094259Z-neptunedata-ten-further-data-plane-checks-are-refused.md`.
