# Local additions to the Smithy model snapshot

`com-amazonaws-ssm-amazonssm.json` in this directory is a snapshot of the
published Systems Manager model and is kept EXACTLY as shipped: it is a
third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so an
edit there would be invisible to a reader of the crate's source and lost on the
next refresh.

What the live service enforces for the `Filters` of the two Run Command history
reads is not what the snapshot declares. Those shapes are declared in this
crate's own source instead, from the small overlay model `local-additions.json`
beside the snapshot, so the declaration is generated the same way every modelled
shape is — one member list, one set of constraint traits, no hand-written schema
or serializer. The same mechanism is used by
`services/service-com-amazonaws-xray-awsxray`
(`smithy-model/local-additions.json` +
`src/ops/types/update_trace_segment_destination_types.rs`) and by
`services/service-com-amazonaws-connectcampaigns-amazonconnectcampaignservice`,
whose overlay restates an operation input whose enforced constraint is not the
published one.

## `CommandFilter$key` — the value set the service accepts

- **What AWS does**: `ListCommands` and `ListCommandInvocations` accept a filter
  key naming the command itself or the managed node beside the five that name a
  property of a command, and a request naming a key outside the type is refused
  with the constraint clause `Member must satisfy enum value set: [CommandId,
  DocumentName, ExecutionStage, InvokedBefore, InstanceId, InvokedAfter,
  Status]` — the service's own statement of the values its filter-key type
  admits.
- **What the snapshot declares**: `com.amazonaws.ssm#CommandFilterKey` with
  `InvokedAfter`, `InvokedBefore`, `Status`, `ExecutionStage` and `DocumentName`
  only, so a request naming either identity would be refused as a value outside
  the type — reported as a second validation error beside the fault the request
  actually had — and the refusal of any other value would state a set short of
  what the service admits.
- **Where it is declared**: `src/ops/types/shared_types.rs` (`CommandFilter`,
  the structure both listings carry, whose `key` targets the type) and
  `src/ops/types/list_commands_types.rs` /
  `src/ops/types/list_command_invocations_types.rs` (the two inputs that carry
  the filter list, declared from the same overlay so the two reads can never
  admit two different sets). What each key NARROWS BY is the store's own
  (`src/state/commands.rs`: `CommandRecord::matches_filter` and
  `matches_invocation_filter`); the ORDER a refusal states the set in is not a
  property of the model and lives where every other value-set order of this
  service does, in `src/service/refusal.rs`.

## `CommandFilterList` — the length the service admits

- **What AWS does**: a listing narrowed by one filter per key the type declares
  is served, and the same key named twice is refused
  `Cannot specify duplicate filter <key>` — so the longest filter list the
  service takes is one entry per key, seven of them.
- **What the snapshot declares**: `smithy.api#length` `1..5`, which refuses a
  list the service serves.
- **Where it is declared**: the two inputs above, through the overlay's
  `CommandFilterList`. The one-filter-per-key rule the ceiling follows from is
  the handlers' own (`src/state/node_filters.rs`'s
  `duplicate_filter_key_rejection`, the service's one statement of that refusal,
  applied in
  both listings).

## What else is in the overlay

Only the shapes those two inputs' members target, and only as much of each as
codegen reads — the filter structure and its two members, the filter value's
length bound, the command id's, the node id's expression, the page size's range,
the continuation token and the boolean the invocation listing's `Details`
targets, all restated exactly as the snapshot spells them.

`tests/all/command_filter_local_additions.rs` pins both halves: the overlay
against the snapshot, declaration for declaration, so a restatement that drops a
member, a bound or a value fails and only the two divergences above are allowed;
and the wire, where every accepted key narrows a listing and a key outside the
set is refused stating the whole set. If the snapshot is ever refreshed with the
two keys and the wider list, that suite fails — and the local declaration should
then give way to the modelled shape.
