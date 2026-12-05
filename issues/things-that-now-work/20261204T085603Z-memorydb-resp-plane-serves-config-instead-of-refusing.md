Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: memorydb.valkey-cluster-serves-acl-enforced-resp-over-tls-and-runs-its-lifecycle
Issue-Shape-Id: com.amazonaws.memorydb#AmazonMemoryDB
Issue-Key: memorydb.valkey-cluster-serves-acl-enforced-resp-over-tls-and-runs-its-lifecycle|run#15|AssertionError|assert not bad, f"{len(bad)} of {len(want)} probes differ: {bad!r}"
Issue-Commit: a217c4ffed99ef99ffb92d0d977d33986dfd8d85

# memorydb RESP plane serves CONFIG instead of refusing it, and refuses MemoryDB-restricted ACL/CLUSTER subcommands with non-engine wording (2 causes)

> _Note: this issue was identified against the code base at commit `a217c4ffed99ef99ffb92d0d977d33986dfd8d85`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCluster

## Description
Replaying simparity-behavioral-aws-v1 against this checkout left 5 checks mismatched (20/25 passed, 0 errored, 0 skipped, bootstrap_signal false). Four are marked OWNED by already-filed issues and are skipped (both cloudformation__memorydb checks -> 20261109T115509Z-cloudformation-memorydb-an-aws-memorydb-user-provisioned-by.md; memorydb.redis-oss-cluster-identifies-as-redis-over-the-wire and memorydb.string-commands-honour-set-options-expiry-and-type-errors -> 20261201T011708Z-memorydb-resp-data-plane-sorted-set-hash-and.md). The one surviving failure is memorydb.valkey-cluster-serves-acl-enforced-resp-over-tls-and-runs-its-lifecycle under `### memorydb`, which grades 26 probes of a live Valkey cluster and reports `12 of 26 probes differ`. This issue bundles the TWO net-new root causes the readable part of that output exposes, both inside the probe labelled "restricted commands, then supported ones".

Context on related issues (neither covers these causes; this check is not marked owned). The open issue 20261201T011708Z-memorydb-resp-data-plane-sorted-set-hash-and.md covers UNKNOWN subcommands of container commands (CLIENT NO-TOUCH, CLUSTER MYSHARDID must answer `-ERR unknown subcommand '<SUB>'. Try <CONTAINER> HELP.`) plus missing zset/hash/INCRBYFLOAT commands and SET NX+XX — a different class from cause 2 below, which is about subcommands the engine DOES know but MemoryDB has taken away. The fixed issue 20261202T222206Z-memorydb-valkey-cluster-resp-plane-hello-info-name.md landed: this run shows HELLO's server is now `$redis` and `ACL WHOAMI` now returns the authenticated user name (`$<full-user>`) and `PING` answers `+PONG` in this very probe, so nothing here is a refusal that fix left in place — these are divergences the fix uncovered further down the same probe list.

Cause 1 of 2: CONFIG is served instead of being refused — MemoryDB removes the CONFIG command entirely.
  AWS: the RESP data plane is not in the Smithy model — `com.amazonaws.memorydb#AmazonMemoryDB` (2021-01-01) models only the control plane; `Cluster$ClusterEndpoint` is just `Endpoint{Address: String, Port: Integer}` ("Represents the information required for client programs to connect to the cluster and its nodes."), and there is no shape for RESP commands or their errors — so: recorded behavior only. The recording probes the commands MemoryDB documents as unavailable on a managed cluster and expects each top-level one to be refused as if it did not exist: for CONFIG, exactly `-ERR unknown command 'CONFIG', with args beginning with: 'GET' 'maxmemory' `. The fixed text is `unknown command '` … `', with args beginning with: `; the variable parts are the command token and the request's arguments, each echoed as sent, single-quoted and followed by a space (so the trailing space after the last argument is part of the reply). Any CONFIG form (GET/SET/RESETSTAT) must be refused the same way, with that request's own arguments.
  Emulator: `CONFIG GET maxmemory` succeeds and answers the parameter array `['$maxmemory', '$8388608']`. The other restricted top-level commands in the same probe are correct (BGSAVE, SAVE, BGREWRITEAOF, DEBUG SLEEP 0, MODULE LIST, REPLICAOF NO ONE, SLAVEOF NO ONE, MIGRATE … all answer the documented unknown-command error), so the command table is right except that CONFIG is registered and implemented.
  Why: clients and tools probe CONFIG to decide whether they may read or tune server parameters. Against this emulator the probe succeeds, so a client takes the "self-managed Redis/Valkey" branch — reading maxmemory to size its own eviction behaviour, or attempting CONFIG SET — and that code path hard-fails in production, where MemoryDB answers unknown command and exposes parameters only through the control plane's parameter groups. The emulator also invents a maxmemory value that no MemoryDB API publishes.
  Fix: the memorydb data-plane engine's command dispatch table in the memorydb service crate — unregister CONFIG (and keep it out of the served command set for every engine/version), so it falls through to the same unknown-command error path the other restricted top-level commands already take.
  Traces: memorydb.valkey-cluster-serves-acl-enforced-resp-over-tls-and-runs-its-lifecycle, probe "restricted commands, then supported ones".

Cause 2 of 2: restricted subcommands of container commands the engine otherwise serves (ACL SETUSER/DELUSER/SAVE/LOAD, CLUSTER SETSLOT) are refused with a pre-7.0 "Unknown <CONTAINER> subcommand or wrong number of arguments" message instead of MemoryDB's container-level unknown-command refusal.
  AWS: recorded behavior only (data plane, not modelled; see cause 1). MemoryDB serves ACL and CLUSTER as container commands but removes the subcommands that would manage users or move slots behind the service's back. It refuses such a subcommand by naming ONLY the container, exactly as it answers the container name on its own: `-ERR unknown command 'ACL'` and `-ERR unknown command 'CLUSTER'`. The whole text is fixed apart from the container name taken from the request; the subcommand and its arguments do NOT appear, and no arity wording appears. This is a different class from an unknown subcommand of a served container (which AWS answers `-ERR unknown subcommand '<SUB>'. Try <CONTAINER> HELP.`, the subject of open issue 20261201T011708Z-…-sorted-set-hash-and.md) and from a real arity error.
  Emulator: `ACL SETUSER <name>` answers `-ERR Unknown ACL subcommand or wrong number of arguments for 'SETUSER <name>'`, and likewise for `ACL DELUSER <name>`, `ACL SAVE` (`… for 'SAVE'`), `ACL LOAD` (`… for 'LOAD'`) and `CLUSTER SETSLOT 0 STABLE` (`-ERR Unknown CLUSTER subcommand or wrong number of arguments for 'SETSLOT 0 STABLE'`). So: the pre-7.0 capitalised wording, the container named before the subcommand, the unknown-subcommand and arity classes folded into one message, and the subcommand's ARGUMENTS interpolated into the quoted token — none of which MemoryDB ever sends. Five of the probe's replies diverge this way.
  Why: the error message is a requirement. A client that tries to manage ACL users on the connection (a very common migration mistake, since MemoryDB users live in the control plane) must learn that the capability is absent at the CONTAINER level — that is what `unknown command 'ACL'` tells it, and it is why MemoryDB words it that way. Against this emulator the same attempt looks like a syntax/arity mistake in an otherwise supported ACL management surface, so error classification, capability detection and retry logic all take the wrong branch, and a self-management code path that the emulator appears to merely mis-call is in fact unavailable in production. The leaked user name in the quoted token is also text AWS never returns.
  Fix: the error formatting of the data-plane engine's container-command dispatch in the memorydb service crate — mark the MemoryDB-restricted subcommands of ACL and CLUSTER as removed and emit `ERR unknown command '<CONTAINER>'` for them, keeping the unknown-subcommand and wrong-arity messages as their own separate classes for the subcommands that ARE served.
  Traces: memorydb.valkey-cluster-serves-acl-enforced-resp-over-tls-and-runs-its-lifecycle, probe "restricted commands, then supported ones".

Scope note for the fixer: the check reports `12 of 26 probes differ` but the suite truncates the assertion detail partway through the FIRST entry's expected list, so only the probe "restricted commands, then supported ones" is readable in this run. The other 11 differing probe labels are not visible and are deliberately NOT described here — do not assume they are covered. After fixing the two causes above, re-replay the check and trace any residual probes from the fresh assertion output; the check only passes when all 26 probes agree.

## Evidence
Behavioral suite run against the emulator built from this checkout: 20/25 passed (80.0%), 5 mismatched, 0 errored, 0 skipped, 0 unloadable, bootstrap_signal false. Per-service: memorydb 19/22 (3 failed), cloudformation__memorydb 0/2 (2 failed), cloudformation__ec2__memorydb 1/1 (100%).

Surviving failure — memorydb.valkey-cluster-serves-acl-enforced-resp-over-tls-and-runs-its-lifecycle, check line 1028:
  assert not bad, f"{len(bad)} of {len(want)} probes differ: {bad!r}"
  -> AssertionError: 12 of 26 probes differ:

probe 'restricted commands, then supported ones' (the only entry the report's truncation leaves readable):
  seen:     ['+OK',
             ['$maxmemory', '$8388608'],                                   <- CONFIG GET maxmemory SERVED
             "-ERR unknown command 'BGSAVE', with args beginning with: ",
             "-ERR unknown command 'SAVE', with args beginning with: ",
             "-ERR unknown command 'BGREWRITEAOF', with args beginning with: ",
             "-ERR unknown command 'DEBUG', with args beginning with: 'SLEEP' '0' ",
             "-ERR unknown command 'MODULE', with args beginning with: 'LIST' ",
             "-ERR Unknown ACL subcommand or wrong number of arguments for 'SETUSER sim2real-never-created'",
             "-ERR Unknown ACL subcommand or wrong number of arguments for 'DELUSER sim2real-never-created'",
             "-ERR Unknown ACL subcommand or wrong number of arguments for 'SAVE'",
             "-ERR Unknown ACL subcommand or wrong number of arguments for 'LOAD'",
             "-ERR unknown command 'REPLICAOF', with args beginning with: 'NO' 'ONE' ",
             "-ERR unknown command 'SLAVEOF', with args beginning with: 'NO' 'ONE' ",
             "-ERR unknown command 'MIGRATE', with args beginning with: '127.0.0.1' '1' 'sim2real-never-created' '0' '100' ",
             "-ERR Unknown CLUSTER subcommand or wrong number of arguments for 'SETSLOT 0 STABLE'",
             '$sim2real-mdbva-<id>-full', '+PONG']
  expected: ['+OK',
             "-ERR unknown command 'CONFIG', with args beginning with: 'GET' 'maxmemory' ",
             … the same five BGSAVE/SAVE/BGREWRITEAOF/DEBUG/MODULE replies …,
             "-ERR unknown command 'ACL'"  (x4, for SETUSER/DELUSER/SAVE/LOAD),
             … the same REPLICAOF/SLAVEOF/MIGRATE replies …,
             "-ERR unknown command 'CLUSTER'"  (for SETSLOT 0 STABLE),
             '$<full-user>', '+PONG']
  (the expected list is where the report's detail is cut off.)

The check builds `expected` from its own helper, which states the rule rather than one run's values:
  _RESTRICTED = [['CONFIG','GET','maxmemory'], ['BGSAVE'], ['SAVE'], ['BGREWRITEAOF'], ['DEBUG','SLEEP','0'], ['MODULE','LIST'], ['ACL','SETUSER',<name>], ['ACL','DELUSER',<name>], ['ACL','SAVE'], ['ACL','LOAD'], ['REPLICAOF','NO','ONE'], ['SLAVEOF','NO','ONE'], ['MIGRATE',…], ['CLUSTER','SETSLOT','0','STABLE']]
  def _unknown_command(cmd):  # "The RESP error MemoryDB answers a disabled command with."
      if cmd[0] in ('ACL','CLUSTER'): return f"-ERR unknown command '{cmd[0]}'"
      args = ''.join(f"'{a}' " for a in cmd[1:])
      return f"-ERR unknown command '{cmd[0]}', with args beginning with: {args}"

AUTH (+OK), ACL WHOAMI (the authenticated user name) and PING (+PONG) at the ends of the probe all matched, so the session, TLS, ACL auth and the container command's served subcommand are fine; only the CONFIG row and the five ACL/CLUSTER restricted-subcommand rows diverge in the readable entry. The cluster/ACL/user names (`sim2real-mdbva-<id>-full`), the `sim2real-never-created` user argument and the 8388608 maxmemory value are per-run/emulator-invented values, not requirements; the command set and the message texts are.

Model: com.amazonaws.memorydb#AmazonMemoryDB (2021-01-01) models only the control plane — `Cluster` carries Engine/EngineVersion/TLSEnabled/ACLName and `ClusterEndpoint: Endpoint{Address,Port}`; there is no shape for RESP commands, restricted-command sets or their error texts, so both causes are cited as recorded behavior.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout (memorydb is bootstrapped; bootstrap_signal is false).
2. CreateSubnetGroup(SubnetGroupName=<n>, SubnetIds=[<two subnets in the test VPC>]); CreateUser for a full-access user (AccessString "on ~* &* +@all", AuthenticationMode={"Type":"password","Passwords":[<secret>]}); CreateACL(ACLName=<n>, UserNames=[<full-user>]) polled until Status=="active".
3. CreateCluster(ClusterName=<n>, NodeType="db.t4g.medium", Engine="valkey", EngineVersion=<the check's pinned version>, NumShards=1, NumReplicasPerShard=0, ACLName=<n>, SubnetGroupName=<n>, TLSEnabled=True); poll DescribeClusters until Status=="available" and read ClusterEndpoint.Address/.Port.
4. From inside the cluster's VPC open a TLS RESP2 connection to that address/port and send `AUTH <full-user> <secret>` (+OK).
5. Cause 1: send `CONFIG GET maxmemory`. It must be refused with exactly `-ERR unknown command 'CONFIG', with args beginning with: 'GET' 'maxmemory' ` (note the trailing space), not answered with a parameter array. Same for `CONFIG SET maxmemory 0` and `CONFIG RESETSTAT`, each echoing its own arguments.
6. Cause 2: send `ACL SETUSER sim2real-never-created`, `ACL DELUSER sim2real-never-created`, `ACL SAVE`, `ACL LOAD` — each must answer exactly `-ERR unknown command 'ACL'` (no subcommand, no arguments, no arity wording) — and `CLUSTER SETSLOT 0 STABLE`, which must answer exactly `-ERR unknown command 'CLUSTER'`.
7. On the same connection confirm the served parts still work: `ACL WHOAMI` returns the bulk string `<full-user>` and `PING` returns `+PONG`; and that the already-correct restricted top-level commands (BGSAVE, SAVE, BGREWRITEAOF, `DEBUG SLEEP 0`, `MODULE LIST`, `REPLICAOF NO ONE`, `SLAVEOF NO ONE`, MIGRATE) keep their current replies.
8. Re-replay memorydb.valkey-cluster-serves-acl-enforced-resp-over-tls-and-runs-its-lifecycle; all 26 probes must agree (see the scope note: 11 further differing probes were not readable in this run's truncated output and must be traced from the fresh assertion).
