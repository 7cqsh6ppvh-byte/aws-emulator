# Local additions to the Smithy model snapshot

`com-amazonaws-redshiftserverless-redshiftserverless.json` in this directory is a
snapshot of the published Amazon Redshift Serverless model and is kept EXACTLY as
shipped: it is a third-party artefact consumed at build time by
`#[smithy_macros::smithy]` and rewritten by every model refresh, so an edit there — or
in a type file rendered from it — is lost on the next one.

AWS answers some operations with members that snapshot does not declare. Each is
declared in this crate's own source instead, from a small overlay model beside the
snapshot (`local-additions.json`), so the declaration is generated the same way every
modelled shape is — one member list, one set of constraint traits, no hand-written
schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-workspaces-workspacesservice`
(`smithy-model/local-additions.json` +
`src/ops/types/workspace_properties_types.rs`).

## `featureType` and `limitType` on every usage limit

- **What AWS does**: every usage-limit object a response carries names the feature the
  limit is taken out over in `featureType` and the metered dimension its `amount` is
  counted in in `limitType` — `featureType` restating the `usageType` the limit was
  created with (`serverless-compute` for a limit over serverless compute), `limitType`
  naming the unit that usage type is metered in (`compute-used` for serverless compute,
  which `CreateUsageLimitRequest$amount` documents as "Redshift Processing Units (RPU)
  consumed per hour"; `data-scanned` for cross-Region data sharing, which that same
  member documents as "terabytes (TB) of data transferred between Regions"). The pair is
  recorded on the `CreateUsageLimit` and `GetUsageLimit` 200 bodies.
- **What the snapshot declares**: `UsageLimit` with the members `usageLimitId`,
  `usageLimitArn`, `resourceArn`, `usageType`, `amount`, `period` and `breachAction`,
  neither of the two, and no shape for the dimension at all.
- **Where it is declared**: `src/ops/types/usage_limit_types.rs`, the one `UsageLimit`
  type of this crate — the shape `CreateUsageLimit`, `GetUsageLimit`, `ListUsageLimits`,
  `UpdateUsageLimit` and `DeleteUsageLimit` all report a limit through, and the record
  the store holds. It is generated from `local-additions.json`, which restates the seven
  members the snapshot declares — with their own targets, so every enum value set is
  captured exactly as the snapshot spells it — and adds the two. `featureType` is
  targeted at the snapshot's own `UsageLimitUsageType`, the value set it restates;
  `limitType` at an open `string`, because nothing publishes a value set for it, and the
  value follows from the usage type (`crate::state::usage_limit_limit_type`).
- **What else is in the overlay**: only the shapes those members target, and only as
  much of each as codegen reads — the enums carry their values, the strings their type.

`tests/all/usage_limit_local_members.rs` pins both halves: the member SET on the wire,
over every modelled usage type and period and through every operation that reports a
usage limit; and the overlay against the snapshot, shape by shape (type, members, value
sets and constraint traits, documentation aside). If the snapshot is ever refreshed with
either member, with a member the overlay does not restate, or with a changed target,
value set or constraint, that suite fails — and the local declaration should then give
way to the modelled shape.
