# Local additions to the Smithy model snapshot

`com-amazonaws-directconnect-overtureservice.json` in this directory is a snapshot of the
published model and is kept EXACTLY as shipped: it is a third-party artefact consumed at
build time by `#[smithy_macros::smithy]`, so an edit there would be invisible to a reader
of the crate's source and lost on the next refresh of the snapshot.

Two members Direct Connect answers with are absent from that snapshot. The shape that
carries them is declared from a small overlay model beside the snapshot
(`local-additions.json`), so the declaration is generated the same way every modelled
shape is — one member list, one set of constraint traits, no hand-written schema,
serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-codeconnections-codeconnections-20231201`
(`smithy-model/local-additions.json` + `src/ops/types/connection_types.rs`).

## `DirectConnectGateway` carries its ARN and its type

- **What AWS does**: every rendering of a Direct Connect gateway — the create, the
  describe, the rename and the delete — carries `directConnectGatewayArn`, the gateway's
  own ARN, and `directConnectGatewayType`, which kind of gateway it is. Recorded
  behaviour: the snapshot declares neither member and no `DirectConnectGatewayType`
  shape, while every recorded 200 that carries a gateway reports both.
- **What the snapshot declares**: `directConnectGatewayId`, `directConnectGatewayName`,
  `amazonSideAsn`, `ownerAccount`, `directConnectGatewayState`, `stateChangeError`,
  `totalPrefixPoolAllocations` and `tags`.
- **Where it is declared**: `src/ops/types/shared_types.rs`, naming
  `local-additions.json`, which restates those eight members against their own targets —
  so every value set and range is the snapshot's own — and adds the two. Both are filled
  by the ONE projection of a stored gateway
  (`state::ComAmazonawsDirectconnectOvertureserviceState::gateway_output`): the ARN from
  `state::gateway_arn`, keyed on the gateway's own id so it survives a rename, and the
  type from `state::DIRECT_CONNECT_GATEWAY_TYPE_DEFAULT`, the kind this service mints.

## What else is in the overlay

Only the shapes that member list targets, and only as much of each as codegen reads: the
scalar and enum targets with the traits the snapshot spells for them, `TagList` with its
length trait, and `Tag` as a bare structure — its own Rust type is generated from the
snapshot, and a nested structure serializes through that type's own declaration.

`tests/all/direct_connect_gateway_lifecycle.rs` pins the member set and both values across
the whole gateway lifecycle. If the snapshot is ever refreshed with the two members, the
local declaration should give way to it: drop the `model = …` argument and delete the
overlay.
