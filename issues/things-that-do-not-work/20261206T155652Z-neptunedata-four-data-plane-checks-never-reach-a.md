Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected neptunedata.ml-model-transform-cancel-unknown-id-not-found neptunedata.opencypher-explain-update-query-refused-graph-unchanged neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Key: neptunedata.ml-model-transform-cancel-unknown-id-not-found|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Key: neptunedata.opencypher-explain-update-query-refused-graph-unchanged|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Key: neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected|_graph_client#1|AssertionError|raise AssertionError(f"the writer instance never became available; last status {state!r}")
Issue-Commit: c6d93adea890671dcf2c290f04374531262b2225

# neptunedata: four data-plane checks never reach a neptunedata call — the Neptune writer DB instance their shared setup creates is never observed 'available' (DescribeDBInstances still 'creating' / never polled)

> _Note: this issue was identified against the code base at commit `c6d93adea890671dcf2c290f04374531262b2225`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBInstances

## Description
THIS ISSUE HAS 1 CAUSE — it must be closed before submitting.

Cause 1 of 1: the Neptune control-plane setup that every one of these neptunedata data-plane checks performs (CreateSecurityGroup + AuthorizeSecurityGroupIngress on 8182, CreateDBSubnetGroup over the private subnets, CreateDBCluster Engine=neptune, CreateDBInstance DBInstanceClass=db.t4g.medium, then poll DescribeDBInstances until DBInstanceStatus == 'available') never yields an available writer instance inside the check's wait, so the check aborts in setup and not one neptunedata operation is ever exercised. Two observable forms of the same abort: (a) the poll's last read of DBInstanceStatus is still 'creating' when the wait ends, and (b) the wait window is already gone by the time the poll would start, so DescribeDBInstances is never called at all and the check reports the unset status (None). Failing check ids for this cause: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected, neptunedata.ml-model-transform-cancel-unknown-id-not-found, neptunedata.opencypher-explain-update-query-refused-graph-unchanged, neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected.

AWS: a DB instance created with CreateDBInstance is returned with DBInstanceStatus 'creating' and transitions to 'available' on its own; DescribeDBInstances is the documented way to observe that transition (Smithy, services/service-com-amazonaws-neptune-amazonrdsv19/smithy-model/com-amazonaws-neptune-amazonrdsv19.json: CreateDBInstance -> DBInstance, DescribeDBInstances -> DBInstanceMessage$DBInstances[].DBInstanceStatus, 'Specifies the current state of this database'; CreateDBInstanceMessage$DBClusterIdentifier/$DBInstanceClass/$Engine required, Engine valid value 'neptune'). Neptune's data plane has no other address: neptunedata is reached only at the owning cluster's DBCluster.Endpoint:DBCluster.Port, which a client reads only after its writer is available. The model states no provisioning duration — recorded behavior only for timing: on AWS the transition takes minutes and a client polls or uses a waiter; the requirement is only that an instance that was accepted eventually reports 'available' and does so soon enough that the documented create-then-connect sequence completes.

Emulator: in the replay, the same sequence does not complete. For neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected the poll ends with 'the writer instance never became available; last status \'creating\''. For the other three the status variable is still unset at the end of the window ('the cluster instance last reported status None'), i.e. DescribeDBInstances was never polled even once because the window the check reserved for provisioning had already elapsed during the preceding control-plane/EC2 setup calls. Hypothesis: the emulator intends this transition to be near-instant — services/service-com-amazonaws-neptune-amazonrdsv19/src/state.rs declares PROVISIONING_SPAN = 500 ms and State::settle() flips 'creating' -> 'available' on the next touch, and DescribeDBInstances does call settle() — so a poll that still reads 'creating' at its deadline, and three that never poll at all, point at the setup path itself consuming the whole wall-clock allowance (slow or serially-retried EC2/Neptune setup calls, or provisioning/teardown work carried over from earlier checks) rather than at the status machine refusing to advance. Either way, as served, the create-then-wait-then-connect sequence does not finish.

Why: a client doing exactly the documented thing — create the cluster and its writer, wait for DBInstanceStatus 'available', read DBCluster.Endpoint/Port, then call the graph API — never gets past the wait. Every neptunedata behaviour behind that gate (Gremlin query status lookup, openCypher explain of an update query, ML model-transform cancel and ListMLModelTransformJobs paging/maxItems validation) is unreachable and therefore ungraded, even though the data-plane front door itself is now served (see open issue 20261127T094259Z-neptunedata-ten-further-data-plane-checks-are-refused.md, whose transport half was fixed; that issue does not carry these four check ids and does not cover this abort, which happens before any neptunedata request is attempted).

Fix: the Neptune control plane's instance lifecycle and the cost of the setup path it shares with EC2 — the CreateDBInstance handler and the status settlement it depends on (services/service-com-amazonaws-neptune-amazonrdsv19/src/ops/create_db_instance.rs, src/ops/describe_db_instances.rs, src/state.rs State::settle/PROVISIONING_SPAN), plus whatever in the cluster/instance provisioning and teardown path spends wall-clock time before the first DescribeDBInstances poll. An accepted CreateDBInstance must reach 'available' promptly on a subsequent DescribeDBInstances, and the create/describe/delete calls around it must answer without consuming the caller's provisioning window.

Traces: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected, neptunedata.ml-model-transform-cancel-unknown-id-not-found, neptunedata.opencypher-explain-update-query-refused-graph-unchanged (all three: 'the cluster instance last reported status None'), and neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected ('the writer instance never became available; last status \'creating\'').

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: Total 22/33 passed (66.7%); neptunedata 22/33 (67%), 11 failed (Mismatched 9, Errored 2, Skipped 0, Unloadable 0). Six of the eleven failures are marked OWNED by open issues and one is marked ALREADY FILED (ListMLModelTrainingJobs stub); the four below carry no marker.

All four die in the checks' shared _graph_client/_fresh_cluster setup, before any neptunedata client call:

  [mismatch] neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected
    File "check_neptunedata_list_ml_model_transform_jobs_max_items_above_limit_rejected.py", line 105, in _graph_client
      raise AssertionError(f"the writer instance never became available; last status {state!r}")
    AssertionError: the writer instance never became available; last status 'creating'

  [mismatch] neptunedata.gremlin-status-unknown-well-formed-query-id-rejected
  [mismatch] neptunedata.ml-model-transform-cancel-unknown-id-not-found
  [mismatch] neptunedata.opencypher-explain-update-query-refused-graph-unchanged
    assert state == "available", f"the cluster instance last reported status {state!r}"
    AssertionError: the cluster instance last reported status None

In the three 'None' cases the poll loop body never executed, so DescribeDBInstances was not called once: the window the check reserved for provisioning (bounded by its remaining time) was already exhausted by the preceding EC2/Neptune setup calls. In the 'creating' case DescribeDBInstances answered with DBInstanceStatus 'creating' and the wait then expired.

Expected: after CreateDBInstance is accepted, DescribeDBInstances(DBInstanceIdentifier=<writer>) reports DBInstanceStatus 'creating' only transiently and then 'available', and the setup sequence (CreateSecurityGroup, AuthorizeSecurityGroupIngress, CreateDBSubnetGroup, CreateDBCluster, CreateDBInstance, DescribeDBInstances, DescribeDBClusters) completes well inside a caller's wait, so each check goes on to be graded on its real neptunedata assertions: GetGremlinQueryStatus for a well-formed UUID naming no running query -> HTTP 400 InvalidParameterException, message "Supplied queryId <queryId> is invalid" (fixed text "Supplied queryId " + " is invalid"; <queryId> is the value from the request); CancelMLModelTransformJob for an id no job has -> HTTP 404 MLResourceNotFoundException, message "Invalid ID provided. Please check whether a resource with the given ID exists." (fixed text, no variable part); ListMLModelTransformJobs(maxItems=1024) -> 200 with ids [], and maxItems=1025 -> InvalidParameterException "Max allowed value of maxItems is 1024" (fixed text "Max allowed value of maxItems is " + the modelled ceiling 1024).
Actual: no neptunedata request is issued in any of the four checks; each aborts asserting on DBInstanceStatus ('creating' or never read).

Per-run values that are NOT part of the requirement: the generated cluster/instance identifiers (sim2real-behav-*), the security-group and subnet-group ids, the published endpoint host and port, and the exact wall-clock budget of a run.

## Steps to Reproduce
1. Clone the repo, build and boot the emulator from this checkout, and replay the simparity-behavioral-aws-v1 behavioral suite.
2. Observe the four check ids in trace_ids failing in setup with 'the writer instance never became available; last status \'creating\'' / 'the cluster instance last reported status None', with no neptunedata request issued.
3. Reproduce by hand against the emulator: ec2 CreateSecurityGroup in the VPC + AuthorizeSecurityGroupIngress for TCP 8182 from the private CIDR; neptune CreateDBSubnetGroup over the private subnets; neptune CreateDBCluster with DBClusterIdentifier=<name>, Engine=neptune, DBSubnetGroupName=<sn>, VpcSecurityGroupIds=[<sg>], EnableIAMDatabaseAuthentication=true, StorageEncrypted=true, DeletionProtection=false.
4. neptune CreateDBInstance with DBInstanceIdentifier=<name>-w, DBClusterIdentifier=<name>, DBInstanceClass=db.t4g.medium, Engine=neptune, PubliclyAccessible=false. Note the response's DBInstanceStatus.
5. Poll neptune DescribeDBInstances(DBInstanceIdentifier=<name>-w) and time how long DBInstanceStatus takes to become 'available'. It must flip from 'creating' to 'available' promptly (state.rs declares a 500 ms provisioning span); today a caller that budgeted a bounded wait still reads 'creating'.
6. Time steps 3-4 as well: the create/authorize/describe calls must not themselves consume a caller's provisioning window — they should each answer in well under a second.
7. Once the writer reports 'available', read DBCluster.Endpoint and DBCluster.Port from DescribeDBClusters, build a neptunedata client on https://<Endpoint>:<Port> and confirm the gated assertions: GetGremlinQueryStatus(queryId=00000000-0000-4000-8000-000000000001) -> 400 InvalidParameterException "Supplied queryId 00000000-0000-4000-8000-000000000001 is invalid"; CancelMLModelTransformJob(id=<unknown>) -> 404 MLResourceNotFoundException "Invalid ID provided. Please check whether a resource with the given ID exists."; ListMLModelTransformJobs(maxItems=1024) -> 200 ids []; ListMLModelTransformJobs(maxItems=1025) -> InvalidParameterException "Max allowed value of maxItems is 1024".
8. Re-replay the four check ids in trace_ids; each must get past setup and be graded on its neptunedata assertions.
