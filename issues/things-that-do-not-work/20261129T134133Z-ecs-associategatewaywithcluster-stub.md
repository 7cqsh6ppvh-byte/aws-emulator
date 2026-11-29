Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.gateway-associates-and-disassociates-from-cluster
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs.gateway-associates-and-disassociates-from-cluster|run#19|AssertionError|assert code == "ClusterNotFoundException", (
Issue-Commit: 8ce01863317bcd010455012273e5b1cf776046d1

# Implement ecs AssociateGatewayWithCluster: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `8ce01863317bcd010455012273e5b1cf776046d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateGatewayWithCluster

## Description
`AssociateGatewayWithCluster` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/associate_gateway_with_cluster.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `AssociateGatewayWithCluster` call, so each one unblocks only when `AssociateGatewayWithCluster` works: `ecs.gateway-associates-and-disassociates-from-cluster`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/ops/associate_gateway_with_cluster.rs`. Replaying the corpus, the emulator refused the `AssociateGatewayWithCluster` call: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
                                              ^^^^^^^
  File "check_ecs_gateway_associates_and_disassociates_from_cluster.py", line 127, in run
    assert code == "ClusterNotFoundException", (
           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError: expected ClusterNotFoundException for a missing cluster, got NotImplemented: 'operation AssociateGatewayWithCluster is scaffolded but not implemented in this emulator'

## Steps to Reproduce
Boot the ecs emulator
Call AssociateGatewayWithCluster and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
