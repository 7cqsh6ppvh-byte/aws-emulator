Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: memorydb.redis-oss-cluster-identifies-as-redis-over-the-wire memorydb.string-commands-honour-set-options-expiry-and-type-errors
Issue-Shape-Id: com.amazonaws.memorydb#AmazonMemoryDB
Issue-Key: memorydb.redis-oss-cluster-identifies-as-redis-over-the-wire|run#28|AssertionError|assert observed == expected, f"observed {observed!r} for EngineVersion {cluster['EngineVersion']!r}"
Issue-Key: memorydb.string-commands-honour-set-options-expiry-and-type-errors|run#34|AssertionError|assert not wrong, f"{len(wrong)} command(s) answered otherwise (command, expected, got): {wrong!r}"
Issue-Commit: 8794710d02677d098f974615036649f6ee278a7d

# memorydb RESP data plane: sorted-set, hash and INCRBYFLOAT commands unimplemented, container-command error wording non-engine, and SET accepts NX+XX together (5 causes)

> _Note: this issue was identified against the code base at commit `8794710d02677d098f974615036649f6ee278a7d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCluster

## Description
Replaying simparity-behavioral-aws-v1 against this checkout left 6 checks failing; 3 are marked ALREADY FILED / OWNED and are skipped. The three surviving failures are all under `### memorydb`. This issue bundles the FIVE net-new root causes that live in the RESP data plane an `available` cluster serves (both data-plane checks); the sixth cause, in UpdateSubnetGroup, is filed separately because it is a different operation.

Context on a related open issue: `20261127T124349Z-memorydb-the-clusterendpoint-address-an-available-cluster-announces.md` carries a replay key for `memorydb.string-commands-honour-set-options-expiry-and-type-errors` at the CONNECT assertion (`body["failure"] is None`, 0 replies, gaierror). In this replay the announced endpoint resolves, the TLS RESP session is established and all 43 replies come back, and neither surviving check is marked owned, so the causes below are downstream of that one and net-new: they are about WHICH commands the served engine implements and HOW it words its errors, not about reaching it.

Cause 1 of 5: sorted-set commands are not implemented by the served engine.
  AWS: the data plane is not in the Smithy model (`com.amazonaws.memorydb` models only the control plane; `Cluster$ClusterEndpoint` is just `Endpoint{Address,Port}`), so: recorded behavior only. A MemoryDB cluster created with `Engine="redis", EngineVersion="7.1"` answers the Redis OSS 7.1 command set on its endpoint: `ZADD <key> <score> <member>` on a missing key creates the sorted set and replies with the integer count of newly added members (1 for one new member); `ZRANK <key> <member> WITHSCORE` is a 7.2 form that 7.1 does NOT accept, so 7.1 answers the arity error `-ERR wrong number of arguments for 'zrank' command` (fixed text; the only variable part is the lowercase command name) — it must NOT answer "unknown command", because ZRANK exists in 7.1. A later `DEL key1 key2` must then report 2, the number of keys that existed.
  Emulator: `ZADD {<tag>}:zset 1 a` answers `-ERR unknown command 'ZADD', with args beginning with: '{<tag>}:zset' '1' 'a' ` and `ZRANK {<tag>}:zset a WITHSCORE` answers `-ERR unknown command 'ZRANK', with args beginning with: '{<tag>}:zset' 'a' 'WITHSCORE' `. Because the zset key was never created, the trailing `DEL <string-key> <zset-key>` reports 1 instead of 2.
  Why: a client that stores leaderboards, queues or indexes in sorted sets — the single most common MemoryDB workload after strings — gets `unknown command` from a cluster that reports itself available on Redis 7.1. Worse, the unknown-command reply is also wrong as a VERSION signal: the check exists to prove a 7.1 cluster rejects the 7.2 `ZRANK ... WITHSCORE` form with an arity error while still knowing ZRANK, so an "unknown command" answer makes a client conclude the engine is older/different than the control plane says.
  Fix: the memorydb cluster data-plane engine's command table and its sorted-set type (the RESP dispatch and keyspace in the memorydb service crate), including per-engine-version arity gating so a 7.1 cluster accepts `ZRANK key member` and rejects the extra `WITHSCORE` argument with the arity error rather than reporting the command unknown.
  Traces: memorydb.redis-oss-cluster-identifies-as-redis-over-the-wire.

Cause 2 of 5: the unknown-subcommand error for container commands (CLIENT, CLUSTER) uses non-engine wording.
  AWS: recorded behavior only (data plane, not modelled). Redis OSS 7.1 refuses an unknown subcommand of a container command with `-ERR unknown subcommand '<SUBCOMMAND>'. Try <CONTAINER> HELP.` — fixed text `unknown subcommand '` … `'. Try ` … ` HELP.`, with the subcommand echoed from the request as sent and the container command name in upper case. The recording probes two 7.2/Valkey-only subcommands on a 7.1 cluster and expects exactly `-ERR unknown subcommand 'NO-TOUCH'. Try CLIENT HELP.` and `-ERR unknown subcommand 'MYSHARDID'. Try CLUSTER HELP.`
  Emulator: answers `-ERR Unknown CLIENT subcommand or wrong number of arguments for 'NO-TOUCH ON'` and `-ERR Unknown CLUSTER subcommand or wrong number of arguments for 'MYSHARDID'` — the pre-7.0 wording, capitalised differently, naming the container before the subcommand, folding the arity case into the same message, and echoing the subcommand's ARGUMENTS into the quoted token (`'NO-TOUCH ON'`) instead of just the subcommand.
  Why: the error message is a requirement, not decoration. Clients and libraries probe engine capability exactly this way (send the subcommand, parse the refusal) and many match on `unknown subcommand`; against this emulator the probe neither matches the modern form nor is distinguishable from an arity mistake, so capability detection and error classification both go wrong.
  Fix: the error formatting of the data-plane engine's container-command dispatch (CLIENT/CLUSTER and every other container command), emitting one message per class: unknown subcommand as above, and wrong arity as its own `wrong number of arguments` message.
  Traces: memorydb.redis-oss-cluster-identifies-as-redis-over-the-wire.

Cause 3 of 5: INCRBYFLOAT is not implemented, so a counter never becomes a float and the follow-on INCR refusal never happens.
  AWS: recorded behavior only. On a `valkey` 7.3 cluster, `INCRBYFLOAT <key> 0.5` against a key holding `15` replies with the new value as a bulk string `15.5` and leaves the key holding the string `15.5`. A subsequent `INCR <key>` on that value is then refused with `-ERR value is not an integer or out of range` (fixed text, no variable part), and `GET <key>` still returns `15.5`.
  Emulator: `INCRBYFLOAT str:{<tag>}:num 0.5` answers `-ERR unknown command 'INCRBYFLOAT', with args beginning with: 'str:{<tag>}:num' '0.5' `; the key keeps the integer, so `INCR` succeeds and returns 16 where AWS refuses it, and `GET` returns `16` instead of `15.5`.
  Why: float counters silently diverge. A client incrementing by a fractional amount sees an unknown-command failure, and — the more dangerous half — the integer-overflow/non-integer refusal that guards INCR never fires, so code paths that depend on that error to detect a non-integer counter take the success branch and the stored value is wrong.
  Fix: the data-plane engine's string/counter command set (add INCRBYFLOAT, with the same long-double formatting and trailing-zero trimming the engine uses) and the integer parse in INCR/INCRBY so a float-valued key yields the documented error.
  Traces: memorydb.string-commands-honour-set-options-expiry-and-type-errors.

Cause 4 of 5: hash commands are not implemented, so no key can hold a non-string type and WRONGTYPE is never produced.
  AWS: recorded behavior only. `HSET <key> <field> <value>` on a missing key creates a hash and replies with the integer number of fields added (1). A `GET` against that key is then refused with `-WRONGTYPE Operation against a key holding the wrong kind of value` (fixed text, no variable part), and a later `SET <key> plain` replaces it so `TYPE <key>` answers `+string`.
  Emulator: `HSET str:{<tag>}:hash f v` answers `-ERR unknown command 'HSET', with args beginning with: 'str:{<tag>}:hash' 'f' 'v' `; the key therefore does not exist and `GET` returns a null bulk instead of the WRONGTYPE error.
  Why: hashes are a core MemoryDB type, and the WRONGTYPE class is how every client distinguishes "wrong data type stored here" from "key missing". Against this emulator a type collision is indistinguishable from an absent key, so a client reads nil and overwrites or re-creates data it would have been told about.
  Fix: the data-plane engine's hash type and command table (HSET and the rest of the H* family) plus a per-key type tag enforced by every type-specific command, so a command issued against a key of another type is refused with WRONGTYPE.
  Traces: memorydb.string-commands-honour-set-options-expiry-and-type-errors.

Cause 5 of 5: SET accepts the mutually exclusive NX and XX options instead of refusing them.
  AWS: recorded behavior only. `SET <key> <value> NX XX` is a syntax error: the engine refuses it with `-ERR syntax error` (fixed text, no variable part) and does not create the key, so a following `EXISTS <key>` reports 0.
  Emulator: the call is accepted and answers a null bulk (the "condition not met" reply) rather than an error, i.e. the option parser treats NX and XX as compatible and evaluates them instead of rejecting the combination. (`EXISTS` then reporting 0 only hides it: the key is absent for the wrong reason.)
  Why: a client cannot tell a malformed command from a condition that legitimately did not hold — both come back as nil. A bug that sends both flags (common when flags are assembled from configuration) is silently swallowed, and the client's "set did not apply" branch runs for a request AWS never executed.
  Fix: the option parsing/validation of SET in the data-plane engine's string commands: reject NX together with XX (and likewise any other mutually exclusive or repeated option group, and unknown tokens) with `ERR syntax error` before any keyspace mutation.
  Traces: memorydb.string-commands-honour-set-options-expiry-and-type-errors.

## Evidence
Behavioral suite run against the emulator built from this checkout: 19/25 passed (76.0%), 5 mismatched, 1 errored, 0 skipped, bootstrap_signal false. Per-service: memorydb 18/22 (4 failed), cloudformation__memorydb 0/2 (2 failed), cloudformation__ec2__memorydb 1/1 (100%). Skipped as already filed: both cloudformation__memorydb checks (OWNED by 20261109T115509Z-cloudformation-memorydb-an-aws-memorydb-user-provisioned-by.md) and memorydb.valkey-cluster-serves-acl-enforced-resp-over-tls-and-runs-its-lifecycle (ALREADY FILED, blocked by unimplemented CreateSnapshot).

1) memorydb.redis-oss-cluster-identifies-as-redis-over-the-wire, check line 165:
   `assert observed == expected, f"observed {observed!r} for EngineVersion {cluster['EngineVersion']!r}"`
   The check created a subnet group, a password user with AccessString "on ~* &* +@all", an ACL polled to active, then CreateCluster(Engine="redis", EngineVersion="7.1", NodeType="db.t4g.small", NumShards=1, NumReplicasPerShard=0, TLSEnabled=True) polled to available, and ran one in-VPC Lambda RESP/TLS session against Cluster.ClusterEndpoint. The session itself succeeded (session["error"] is None, 10 replies), so this is purely the engine's answers:
     observed: {'auth': '+OK', 'hello_server': '$redis', 'hello_mode': '$cluster', 'hello_version_matches_cluster': True, 'info_redis_version_matches_cluster': True, 'info_has_valkey_version': False, 'set': '+OK', 'get': '$v1',
                'zadd_count': "-ERR unknown command 'ZADD', with args beginning with: '{sim2real-probe}:zset' '1' 'a' ",
                'zrank_withscore': "-ERR unknown command 'ZRANK', with args beginning with: '{sim2real-probe}:zset' 'a' 'WITHSCORE' ",
                'client_no_touch': "-ERR Unknown CLIENT subcommand or wrong number of arguments for 'NO-TOUCH ON'",
                'cluster_myshardid': "-ERR Unknown CLUSTER subcommand or wrong number of arguments for 'MYSHARDID'",
                'del_count': 1}
     expected: zadd_count 1; zrank_withscore "-ERR wrong number of arguments for 'zrank' command"; client_no_touch "-ERR unknown subcommand 'NO-TOUCH'. Try CLIENT HELP."; cluster_myshardid "-ERR unknown subcommand 'MYSHARDID'. Try CLUSTER HELP."; del_count 2.
   AUTH, HELLO (server/mode/version), INFO server and SET/GET all matched — the divergence is confined to the four command/wording causes above (del_count 1 vs 2 is the downstream effect of ZADD never creating the key). The `{sim2real-probe}` hash tag and the 7.1 pin are per-run/test inputs; the error texts are the requirement.

2) memorydb.string-commands-honour-set-options-expiry-and-type-errors, check line 348:
   `assert not wrong, f"{len(wrong)} command(s) answered otherwise (command, expected, got): {wrong!r}"`
   -> `AssertionError: 6 command(s) answered otherwise (command, expected, got): [(['INCRBYFLOAT', 'str:{s...}:num', '0.5'], '15.5', {'error': "ERR unknown command 'INCRBYFLOAT', with args beginning with: 'str:{s...}:num' '0.5' "}), (['INCR', 'str:{s...}:num'], {'error': 'ERR value is not an integer or out of range'}, 16), (['GET', 'str:{s...}:num'], '15.5', '16'), (['HSET', 'str:{s...}:hash', 'f', 'v'], 1, {'error': "ERR unknown command 'HSET', with args beginning with: 'str:{s...}:hash' 'f' 'v' "}), (['GET', 'str:{s...}:hash'], {'error': 'WRONGTYPE Operation against a key holding the wrong kind of value'}, None), (['SET', 'str:{s...}:bad', 'v', 'NX', 'XX'], {'error': 'ERR syntax error'}, None)]`
   Setup: valkey 7.3, NumShards=1, NumReplicasPerShard=0, TLSEnabled=True, ACL with one password user, polled to available; one in-VPC Lambda sent the 43-command script over one TLS RESP2 connection. AUTH answered OK and 37 of the 42 graded commands matched (SET NX/XX/GET, GETDEL, STRLEN on a CRLF-framed value, 64 KiB value + GETRANGE, INCRBY, SETRANGE zero padding, TYPE, SET EX/KEEPTTL with TTL in 1..100, TTL -1/-2, PEXPIREAT, `ERR invalid expire time in 'set' command`). Only the six rows above diverge, collapsing to causes 3, 4 and 5. The `str:{s...}` key prefix is a per-run value.

Model: `com.amazonaws.memorydb#AmazonMemoryDB` (2021-01-01, awsJson1_1/rpcv2Cbor) models only the control plane; `Cluster$ClusterEndpoint` is `Endpoint{Address: String, Port: Integer}` documented "Represents the information required for client programs to connect to the cluster and its nodes." The RESP semantics above are therefore cited as recorded behavior.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout (memorydb is bootstrapped; bootstrap_signal is false).
2. CreateSubnetGroup(SubnetGroupName=<n>, SubnetIds=[<valid subnets>]); CreateUser(UserName=<u>, AccessString="on ~* &* +@all", AuthenticationMode={"Type":"password","Passwords":[<secret>]}); CreateACL(ACLName=<n>, UserNames=[<u>]) polled to Status=="active".
3. CreateCluster(ClusterName=<n>, NodeType="db.t4g.small", Engine="redis", EngineVersion="7.1", NumShards=1, NumReplicasPerShard=0, ACLName=<n>, SubnetGroupName=<n>, TLSEnabled=True, SnapshotRetentionLimit=0) and poll DescribeClusters until Status=="available"; read ClusterEndpoint.Address/.Port.
4. From inside the cluster's VPC open a TLS RESP2 connection to that address/port, AUTH <u> <secret>, then send: `ZADD {t}:zset 1 a` (expect :1, got unknown command), `ZRANK {t}:zset a WITHSCORE` (expect `-ERR wrong number of arguments for 'zrank' command`), `CLIENT NO-TOUCH ON` (expect `-ERR unknown subcommand 'NO-TOUCH'. Try CLIENT HELP.`), `CLUSTER MYSHARDID` (expect `-ERR unknown subcommand 'MYSHARDID'. Try CLUSTER HELP.`), then `DEL {t}:key {t}:zset` (expect :2).
5. Repeat with Engine="valkey", EngineVersion="7.3" and send: `SET n 10`; `INCRBY n 5` (:15); `INCRBYFLOAT n 0.5` (expect bulk `15.5`); `INCR n` (expect `-ERR value is not an integer or out of range`); `GET n` (expect `15.5`); `HSET h f v` (expect :1); `GET h` (expect `-WRONGTYPE Operation against a key holding the wrong kind of value`); `SET b v NX XX` (expect `-ERR syntax error`) followed by `EXISTS b` (:0).
6. Re-replay both checks in trace_ids; both must pass.
