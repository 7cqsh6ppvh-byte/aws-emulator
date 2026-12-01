Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected neptunedata.ml-model-transform-cancel-unknown-id-not-found neptunedata.opencypher-explain-update-query-refused-graph-unchanged
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Key: neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected|_graph_client#1|AssertionError|raise AssertionError(f"the writer instance never became available; last status {state!r}")
Issue-Key: neptunedata.ml-model-transform-cancel-unknown-id-not-found|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Key: neptunedata.opencypher-explain-update-query-refused-graph-unchanged|_graph_client#1|AssertionError|assert state == "available", f"the cluster instance last reported status {state!r}"
Issue-Commit: 28fbb7b38a19a22ca2ef0a1d21770b01be467390

# neptunedata: a Neptune writer DB instance never settles to DBInstanceStatus 'available' inside a bounded provisioning window, so four data-plane checks never reach the cluster endpoint

> _Note: this issue was identified against the code base at commit `28fbb7b38a19a22ca2ef0a1d21770b01be467390`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBInstances

## Description
THIS ISSUE HAS 1 CAUSE — it must be closed before submitting.

Cause 1 of 1: a Neptune DB cluster member created by CreateDBInstance does not settle to DBInstanceStatus 'available' inside a bounded, AWS-like provisioning window. A client that does the documented thing — CreateDBCluster, CreateDBInstance, then poll DescribeDBInstances until the member reports 'available', then read DBCluster.Endpoint/Port and connect — exhausts its wait budget while the member is still reported 'creating' (or never gets to poll at all, because the create sequence itself consumed the budget), and so never obtains a usable cluster. Failing check ids for this cause: neptunedata.gremlin-status-unknown-well-formed-query-id-rejected, neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected, neptunedata.ml-model-transform-cancel-unknown-id-not-found, neptunedata.opencypher-explain-update-query-refused-graph-unchanged. All four are [mismatch] verdicts, none is marked ALREADY FILED and none is marked OWNED by an open issue.

AWS: Smithy (services/service-com-amazonaws-neptune-amazonrdsv19/smithy-model/com-amazonaws-neptune-amazonrdsv19.json): CreateDBInstance takes DBInstanceIdentifier, DBInstanceClass, Engine and DBClusterIdentifier (all required) and answers CreateDBInstanceResult{DBInstance}; DescribeDBInstances answers DBInstanceMessage{DBInstances}, each DBInstance carrying member DBInstanceStatus — "Specifies the current state of this database." AWS accepts CreateDBInstance immediately with the member in a transient state and advances it asynchronously to the terminal state 'available', which is the state every documented wait-then-connect sequence (and botocore's own DBInstanceAvailable waiter, 30 s delay x 60 attempts = 1800 s ceiling) is written against; only then is DBCluster.Endpoint:Port serviceable. The model does not state a duration, so the duration itself is recorded behavior only: the same suite shows the member DOES eventually reach 'available' for checks that wait with a larger budget (the 29 checks owned by the two transport-level issues all got past this wait and were refused later, at connect), so the terminal state exists but is reached only after a window far longer than real Neptune provisioning and longer than a client's wait.

Emulator: in neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected the member was polled every 2 s for its whole budget (min(1500 s, remaining - 120 s)) and DescribeDBInstances answered DBInstanceStatus 'creating' on every read, never 'available' — the check ends "AssertionError: the writer instance never became available; last status 'creating'". In the other three checks the wait budget was already negative when the wait was entered (min(1500, ctx.time_left() - 400) <= 0), so the polling loop never executed once and the recorded status stayed its initial None — "AssertionError: the cluster instance last reported status None"; that is, the preceding control-plane/EC2 create sequence (CreateSecurityGroup, AuthorizeSecurityGroupIngress, CreateDBSubnetGroup, CreateDBCluster, CreateDBInstance) had itself consumed all but under 400 s of the check's time. Hypothesis: the create path blocks the caller for the simulated provisioning delay instead of returning promptly and advancing the instance's state in the background, so the delay is paid twice — once inside the create calls and again in the client's poll. Per-run hosts, cluster/instance identifiers and the exact elapsed seconds vary and are not part of the requirement; the requirement is that CreateDBInstance return promptly and the member reach 'available' within a bounded window a normal waiter can absorb.

Why: DBInstanceStatus is the only signal a client has that a Neptune cluster member is usable, and DBCluster.Endpoint:Port is only meaningful after it. A client that polls for 'available' — including every AWS SDK waiter — either times out or hangs inside the create calls, so it can never progress to any neptunedata data-plane call (Gremlin status lookup, openCypher explain, ML model-transform listing and cancel in these four checks). Nothing downstream of cluster creation is reachable or gradable, and a client that compensates by raising its timeouts against the emulator will be mis-tuned against AWS.

Fix: the Neptune control plane's DB instance lifecycle — the CreateDBInstance handler and the DB instance state it writes, plus the DescribeDBInstances projection that reads DBInstanceStatus. CreateDBInstance must answer promptly with the member in its transient state, the member's state machine must advance to the terminal 'available' within a bounded window, and DescribeDBInstances must report the current state without blocking on the pending transition.

Not covered by the open issues on this service: 20261119T200025Z-neptunedata-is-still-unreachable-nothing-serves-the-cluster.md and 20261127T094259Z-neptunedata-ten-further-data-plane-checks-are-refused.md both report a TRANSPORT-level failure (EndpointConnectionError) that happens only AFTER the writer has reported 'available', and neither carries these four check ids in its Issue-Trace-Ids; 20261116T010226Z-neptune-dbcluster-projection-publishes-the-emulator-s-listener.md concerns the published Port value and 20261127T093732Z-neptune-createdbinstance-accepts-an-explicit-port-on-a.md concerns CreateDBInstance parameter validation. None of them says anything about the instance reaching 'available'.

Traces: the four failing check ids above, each dying inside its _graph_client/_private_graph setup helper on the wait for DBInstanceStatus == 'available'.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: Total 0/33 passed (0.0%); neptunedata 0/33 (0%), 33 failed — Mismatched 4, Errored 29, Skipped 0, Unloadable 0. The 29 errored checks are marked OWNED by the two transport-level neptunedata issues and are excluded here. The four mismatches below are the unowned failures and all die on the same wait.

1) neptunedata.list-ml-model-transform-jobs-max-items-above-limit-rejected
   File "check_neptunedata_list_ml_model_transform_jobs_max_items_above_limit_rejected.py", line 24, in run
     graph = _graph_client(ctx, "db.t4g.medium")
   File ..., line 105, in _graph_client
     raise AssertionError(f"the writer instance never became available; last status {state!r}")
   AssertionError: the writer instance never became available; last status 'creating'
   The wait is: deadline = time.monotonic() + min(1500, ctx.time_left() - 120); poll DescribeDBInstances(DBInstanceIdentifier=<name>-w)["DBInstances"][0]["DBInstanceStatus"] every 2 s, breaking on 'available' and failing fast on 'failed'/'incompatible-network'/'incompatible-parameters'/'storage-full'. The emulator answered 'creating' on every read until the deadline — it never answered a terminal status at all.

2) neptunedata.gremlin-status-unknown-well-formed-query-id-rejected
   File "check_neptunedata_gremlin_status_unknown_well_formed_query_id_rejected.py", line 24, in run -> line 85, in _graph_client
     assert state == "available", f"the cluster instance last reported status {state!r}"
   AssertionError: the cluster instance last reported status None

3) neptunedata.ml-model-transform-cancel-unknown-id-not-found
   File "check_neptunedata_ml_model_transform_cancel_unknown_id_not_found.py", line 23, in run -> line 91, in _graph_client
   AssertionError: the cluster instance last reported status None

4) neptunedata.opencypher-explain-update-query-refused-graph-unchanged
   File "check_neptunedata_opencypher_explain_update_query_refused_graph_unchanged.py", line 24, in run -> line 107, in _graph_client
   AssertionError: the cluster instance last reported status None

In 2-4 the wait is `limit = time.monotonic() + min(1500, ctx.time_left() - 400)` followed by `state = None` and a `while time.monotonic() < limit:` poll, so a status of None proves the loop body never ran — the 400 s reserve already exceeded the time the check had left when it reached the wait, i.e. the EC2 + Neptune create sequence ahead of it had consumed the rest. Fixed text of these assertions is the harness's; the diverging values are the emulator's DBInstanceStatus ('creating', and never read at all) versus the required terminal 'available'.

Expected: CreateDBInstance returns promptly; DescribeDBInstances on the new cluster member reports a transient DBInstanceStatus and then 'available' within a window a normal waiter absorbs (botocore's DBInstanceAvailable waiter allows 1800 s), after which DescribeDBClusters' Endpoint/Port can be used; each of the four checks is then graded on its real neptunedata assertions — GetGremlinQueryStatus for an unused well-formed UUID answering HTTP 400 InvalidParameterException with message "Supplied queryId <queryId> is invalid" (fixed text "Supplied queryId " + " is invalid", queryId taken from the request), ListMLModelTransformJobs accepting maxItems at the documented ceiling 1024 and refusing 1025 with InvalidParameterException "Max allowed value of maxItems is 1024", CancelMLModelTransformJob on an unknown id answering HTTP 404 MLResourceNotFoundException, and ExecuteOpenCypherExplainQuery refusing an update query with HTTP 400 UnsupportedOperationException "EXPLAIN is not supported for update queries".
Actual: the writer member is reported 'creating' for the entire wait (check 1) or the wait is entered with no time left so no status is ever read (checks 2-4); no cluster endpoint is ever obtained and no neptunedata operation is exercised.

## Steps to Reproduce
1. Clone the repo, build and boot the emulator from this checkout, and replay the simparity-behavioral-aws-v1 behavioral suite.
2. Observe neptunedata 0/33 with the four check ids in trace_ids ending as [mismatch] on the wait for DBInstanceStatus == 'available' inside their cluster-setup helper.
3. Reproduce by hand against the emulator: CreateSecurityGroup in the VPC, AuthorizeSecurityGroupIngress on TCP 8182 from the private CIDR, CreateDBSubnetGroup over the private subnets.
4. Call CreateDBCluster with DBClusterIdentifier=<name>, Engine=neptune, DBSubnetGroupName=<name>, VpcSecurityGroupIds=[<sg>], StorageEncrypted=true, EnableIAMDatabaseAuthentication=true, DeletionProtection=false. Time the call: it must return in seconds.
5. Call CreateDBInstance with DBInstanceIdentifier=<name>-w, DBClusterIdentifier=<name>, DBInstanceClass=db.t4g.medium, Engine=neptune, PubliclyAccessible=false. Time the call: it must return promptly with DBInstance.DBInstanceStatus set to a transient state, not block for the provisioning delay.
6. Poll DescribeDBInstances(DBInstanceIdentifier=<name>-w) every 2 s and record DBInstances[0].DBInstanceStatus. It must leave 'creating' and reach 'available' within a bounded window (equivalently: the botocore waiter DBInstanceAvailable must succeed). Today it answers 'creating' on every read until the client gives up.
7. Only after 'available', read DBCluster.Endpoint and DBCluster.Port from DescribeDBClusters and build a neptunedata client on https://<Endpoint>:<Port>.
8. Re-replay the four check ids in trace_ids to confirm the fix — each must get past its setup wait and then be graded on its actual neptunedata assertions.
