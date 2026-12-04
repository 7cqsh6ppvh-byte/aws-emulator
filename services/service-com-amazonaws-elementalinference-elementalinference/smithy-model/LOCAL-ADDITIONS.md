# Local additions to the Smithy model snapshot

`com-amazonaws-elementalinference-elementalinference.json` in this directory is a
snapshot of the published Elemental Inference model and is kept EXACTLY as shipped:
it is a third-party artefact consumed at build time by `#[smithy_macros::smithy]`,
so an edit there would be invisible to a reader of the crate's source and lost on
the next refresh.

AWS answers some operations with members that snapshot does not declare. Each is
declared in this crate's own source instead, from the small overlay model
`local-additions.json` beside the snapshot, so the declaration is generated the
same way every modelled shape is — one member list, one set of constraint traits,
no hand-written schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-workspaces-workspacesservice`
(`smithy-model/local-additions.json` + `src/ops/types/workspace_properties_types.rs`).

## `CroppingConfig$audioInput`, `ClippingConfig$audioInput`, `SubtitlingConfig$audioInput`

- **What AWS does**: every output of a feed reads one of the feed's audio inputs,
  and the service reports which one on the output's own config — on the
  `CreateFeed` (202) answer, on the `UpdateFeed` (200) answer and on every
  `GetFeed` (200). Recorded in the `simparity-wire-aws-v1` wire fixtures
  `elementalinference-feed-association-error-paths`,
  `elementalinference-feed-lifecycle-associate-disassociate`,
  `elementalinference-list-dictionaries-and-feeds-pagination` and
  `elementalinference-feed-dictionary-subtitling-reference`, for a cropping, a
  clipping and a subtitling output alike.
- **What the snapshot declares**: `CroppingConfig` with `templateGroups` only,
  `ClippingConfig` with `callbackMetadata`/`dataSourceConfiguration` and
  `SubtitlingConfig` with `language`/`aspectRatio`/`dictionary`/`profanityFilter`
  — none of them an `audioInput`, and no such member anywhere in the
  `OutputConfig` union's targets.
- **Where it is declared**: `src/ops/types/feed_audio_input_types.rs`, whose three
  config types are the single ones every operation of this crate parses, stores
  and reports an output's configuration through (`CreateFeed`, `UpdateFeed`,
  `AssociateFeed`, `GetFeed`, `ListFeeds`). They are generated from
  `local-additions.json`, which restates the members the snapshot declares — with
  their own targets, so every enum, length and pattern constraint is captured
  exactly as the snapshot spells it — and adds the binding. It targets
  `ResourceName`, the spelling every other name this service mints carries,
  because the value is the name of an audio input of the feed.
- **What the overlay does NOT add it to**: `ContextualMetadataConfig` and
  `FunctionConfig`, the other two members of the union. A function output reads
  what OTHER outputs of the feed produced and names those by output name
  (`FunctionConfig$subtitlingSettings` and its siblings); nothing records either
  shape carrying an audio-input reference, so declaring one would report a binding
  no evidence shows.

## `GetFeedResponse$inputs`

- **What AWS does**: a read of the feed reports the input set the feed exposes, as
  `{"audio": [{"name": "<input name>"}]}` — the list the outputs' `audioInput`
  points into, and the list the media data plane addresses by POSITION
  (`/v1/feed/{id}/input/{n}/metadata`). Recorded on the `GetFeed` steps of the
  fixtures above; the `CreateFeed` and `UpdateFeed` answers of those same
  recordings carry no input set, so it is a read-response member.
- **What the snapshot declares**: `GetFeedResponse` with
  `arn`/`name`/`id`/`dataEndpoints`/`outputs`/`accessRoleArn`/`status`/`association`/`tags`,
  and no `inputs`; it declares no `FeedInputs` or `AudioInput` shape at all.
- **Where it is declared**: `src/ops/types/feed_audio_input_types.rs`, which
  restates the nine modelled members against their own targets and adds `inputs`,
  plus the two shapes it needs (`FeedInputs`, whose `audio` list is required, and
  `AudioInput`, whose `name` is).
- **What else is in the overlay**: only the shapes those members target, and only
  as much of each as codegen reads — the enums carry their values (that is what
  validation enforces), the scalars their type and constraints, the lists and the
  map their member targets. A member targeting a STRUCTURE is resolved through the
  Rust field's type rather than through the model, so the overlay declares
  `TemplateGroup`, `DataSourceConfiguration`, `AspectRatio`, `FeedAssociation` and
  `GetOutput` without restating their members; the modelled types in
  `shared_types.rs` are what those members read and write.

`tests/all/feed_audio_binding.rs` pins every half of this: the two members on the
wire, and each shape the overlay restates, compared member for member against the
snapshot — so a snapshot that declares either member itself, or that adds, removes
or retargets a member of a restated shape, fails that suite, and the local
declaration should then give way to the modelled shape.

## Keeping the two models in step

Two things follow from the overlay being a second model file:

- The scaffold generator renders this service's types from the snapshot, so a
  refresh writes these shapes back into the `@generated`
  `src/ops/types/shared_types.rs` and `src/ops/types/get_feed_types.rs` without
  the members the overlay adds. Each shape therefore stays declared once, in
  `src/ops/types/feed_audio_input_types.rs` against the overlay, and the duplicate
  a refresh writes into a generated module is removed, leaving the comment that
  points at this file. Until the snapshot declares the members itself, when the
  local declaration goes away entirely.
- `smithy_model!` reads the overlay during macro expansion, and a file a proc macro
  reads is invisible to cargo. `feed_audio_input_types.rs` therefore `include_str!`s
  the overlay as well, so editing it recompiles the declarations — and the
  constraints they validate against — rather than leaving the previous build's in
  place.
