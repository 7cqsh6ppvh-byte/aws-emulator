# Local additions to the Smithy model snapshot

`com-amazonaws-elasticache-amazonelasticachev9.json` in this directory is a
snapshot of the published ElastiCache model and is kept EXACTLY as shipped: it is
a third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so
an edit there would be invisible to a reader of the crate's source and lost on
the next refresh.

ElastiCache answers some operations with members that snapshot does not declare.
Each is declared in this crate's own source instead, from a small overlay model
beside the snapshot (`local-additions.json`), so the declaration is generated the
same way every modelled shape is — one member list, one set of constraint traits,
no hand-written schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-redshift-redshiftserviceversion20121201` and
`services/service-com-amazonaws-codebuild-codebuild-20161006`.

The members below are declared in `src/ops/types/recorded_members_types.rs`,
generated from `local-additions.json`. That overlay restates the members the
snapshot declares — with their own targets, so every length, enum and list
element name is captured exactly as the snapshot spells it — and adds the one
ElastiCache carries. The shapes it declares beyond the two it restates are only
the shapes those members target, and only as much of each as codegen reads: the
enums carry their values, the lists their element name, and a structure a member
targets is declared as a structure (its own members are generated from the
snapshot, beside the other modelled shapes).

## `DeleteProtection` on a cluster and on a replication group

- **What AWS does**: every projection of a cache cluster and of a replication
  group — the create that mints it, the read that reports it, the modify and the
  delete acknowledgement — carries that resource's delete-protection flag, which
  is `false` for a resource created without asking for it.
- **What the snapshot declares**: `CacheCluster` and `ReplicationGroup` with the
  members `src/ops/types/recorded_members_types.rs` restates, and no
  `DeleteProtection` on either (nor on any other shape).
- **The value**: the flag held on the resource's own record
  (`crate::state::CacheClusterRecord::delete_protection` and
  `crate::state::ReplicationGroupRecord::delete_protection`), resolved when the
  resource is created and reported from state by the one projection every
  operation answers through.

`tests/all/delete_protection.rs` pins both halves: the member on the wire, over
the projections and the kinds of cache the rule spans, and the overlay against
the snapshot, shape by shape — so a refreshed snapshot that declares the member,
drops a member the overlay restates, or changes a target or an element name fails
there rather than silently narrowing what this service reports.
