Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|GetItem|2xx->2xx|$.Item
Issue-Commit: eb0e57278aff1e9d4d65bb616d1670c4dcbffccf

# DynamoDB PartiQL UPDATE reports success but does not persist the attributes it sets

> _Note: this issue was identified against the code base at commit `eb0e57278aff1e9d4d65bb616d1670c4dcbffccf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetItem

## Description
Cause 1 of 1 - a PartiQL UPDATE statement that SETs attributes on an existing item is accepted (the statement step passes, so status and body of the write agree with the recording), but a later GetItem of the same key returns the item WITHOUT those attributes: the write was acknowledged and silently dropped.

AWS: Smithy: ExecuteStatement/BatchExecuteStatement (Statements -> PartiQLBatchRequest) carry the PartiQL statement; GetItem.Item targets AttributeMap and is documented as the item's attributes. The model does not describe PartiQL SET semantics, so recorded behavior only: the recording shows that after the trajectory's PartiQL updates, GetItem on the item answers 200 with the item carrying BOTH the attributes it already had and every attribute the accepted UPDATE ... SET introduced (in this trajectory two further string attributes alongside the pre-existing ones). The requirement is that an accepted PartiQL UPDATE's SET clauses are durably applied to the stored item, so a subsequent read returns them; AWS never acknowledges a DML statement whose effect is not applied.
Emulator: GetItem answers 200 with the item missing the attributes the accepted PartiQL UPDATE set - only the attributes that existed before the UPDATE are returned. The write path reported success, so nothing in the response of the UPDATE itself flags the loss.
Why: this is silent data loss on an acknowledged write. A client that updates an item through PartiQL and then reads it back sees its change gone, with no error to retry on; any read-modify-write or migration driven by PartiQL UPDATE produces wrong state, and tests of PartiQL-based code pass against AWS and fail here only at the later read.
Hypothesis: the PartiQL UPDATE path parses and validates the statement and returns the success envelope without committing its SET clauses to item state (or commits to a copy that is discarded) - the apply step, not the parser, is the suspect, since the statement step itself did not diverge.
Fix: the PartiQL statement execution path's UPDATE apply into item state (ExecuteStatement/BatchExecuteStatement handler and the item-state mutation it must perform), not the response serializer.
Traces: dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes#task#10 (GetItem, 200 -> 200, $.Item value_mismatch; 1 affected step).

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, 8595 steps, 271 mismatched).

Fixture dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes step task#10, GetItem, expected 200 / actual 200:
  $.Item: value_mismatch
    expected {'environment': {'S': 'production'}, 'ec2_instance_id': {'S': 'i-0a1b2c3d4e5f60718'}, 'ec2_instance_type': {'S': 't3.micro'}, 'id': {'S': 'PROD-EC2-015'}, 'name': {'S': 'production-server-15'}, 'created_by': {'S': 'terraform'}}
    actual   {'environment': {'S': 'production'}, 'id': {'S': 'PROD-EC2-015'}, 'name': {'S': 'production-server-15'}, 'created_by': {'S': 'terraform'}}
  cluster key service=dynamodb|GetItem|status=200->200|keys=$.Item, 1 affected step, owned_by none, stub_path none.

The two absent members ('ec2_instance_id', 'ec2_instance_type' in this recording) are exactly the attributes the trajectory's earlier PartiQL UPDATE ... SET introduced; the attribute names and values shown are this recording's data, the requirement is that whatever attributes an accepted UPDATE sets are readable afterwards. Every earlier step of the fixture - including the PartiQL statement steps themselves - passed, so the divergence appears only on the read-back.

## Steps to Reproduce
1. Clone the repo, boot the emulator built from it and replay the wire corpus (replay_wire_corpus, no arguments).
2. Replay fixture dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes in order; its PartiQL statement steps are accepted.
3. At step task#10, GetItem the updated item's key and compare $.Item with the recording: the attributes introduced by the accepted PartiQL UPDATE ... SET must be present.
4. Minimal form: create a table, PutItem an item, run ExecuteStatement `UPDATE "<table>" SET a = 'x', b = 'y' WHERE <key>`, then GetItem the same key - attributes a and b must be returned.
5. Re-replay dynamodb-ddbstrip-traj-partiql-bulk-update-mistakes#task#10 after the fix; it must pass.
