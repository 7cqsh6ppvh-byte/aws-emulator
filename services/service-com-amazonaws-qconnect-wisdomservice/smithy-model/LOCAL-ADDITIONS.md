# Local additions to the Smithy model snapshot

`com-amazonaws-qconnect-wisdomservice.json` in this directory is a snapshot of the
published Amazon Q in Connect model and is kept EXACTLY as shipped: it is a
third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so an
edit there would be invisible to a reader of the crate's source and lost on the
next refresh.

AWS answers some operations with members that snapshot does not declare, and accepts
values its constraints do not admit. Each is declared in this crate's own source instead,
from the small overlay model `local-additions.json` beside the snapshot, so the
declaration is generated the same way every modelled shape is — one member list, one set
of traits, no hand-written schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-workspaces-workspacesservice`
(`smithy-model/local-additions.json` +
`src/ops/types/workspace_properties_types.rs`).

## `QuickResponseData$attributeList`

- **What AWS does**: every 200 answer that carries a `QuickResponseData` —
  `CreateQuickResponse`, `GetQuickResponse`, `UpdateQuickResponse` — reports
  `attributeList`, the contact attributes the quick response's content names, and
  reports it as the EMPTY list for a content that names none. Recorded in the
  `simparity-wire-aws-v1` wire fixtures `wisdom-quick-response-error-paths` (step
  `setup#3`) and `wisdom-quick-response-lifecycle` (steps `task#3`, `task#4`,
  `task#6`, `task#7`). `QuickResponseSummary` carries no such member, and the
  recorded `ListQuickResponses` answer carries none either, so the overlay leaves
  the summary shape alone.
- **What the snapshot declares**: `com.amazonaws.qconnect#QuickResponseData` with
  nineteen members, none of them `attributeList`. The keys themselves are
  modelled: `ContactAttributeKeys` (a `@uniqueItems` list of
  `ContactAttributeKey`) is what `QuickResponseSearchResultData` reports a
  search's resolved and unresolved attributes as, so the overlay member targets
  that shape rather than inventing one.
- **Where it is declared**: `src/ops/types/quick_response_data_types.rs`, whose
  `QuickResponseData` is the single type every quick-response write and read
  reports. The module is DECLARED from `src/ops/types_local/mod.rs` (reached as
  `crate::service::types_local`), not from the `@generated` `types/mod.rs`, which
  a model update rewrites with only the modules the generator rendered; the
  generated `shared_types.rs` re-exports the type, so every module rendered
  against the snapshot resolves `QuickResponseData` through `types/mod.rs` as
  before. It is generated from `local-additions.json`, which restates the
  nineteen modelled members — with their own targets, so every length, pattern,
  enum value and the `@timestampFormat` of both timestamps is captured exactly as
  the snapshot spells it — and adds the twentieth.
- **What else is in the overlay**: only the shapes those twenty members target,
  and only as much of each as codegen reads. `QuickResponseContents` and
  `GroupingConfiguration` are structures, which codegen resolves through the Rust
  field's type rather than through the model, so the overlay declares the shape
  without restating its members; the modelled types in `shared_types.rs` are what
  those members read and write.

`tests/all/quick_response_optional_members.rs` pins the member on the wire,
alongside the rest of the quick-response answer, and its last test pins this
overlay against the snapshot: every restated shape is compared declaration for
declaration, and `QuickResponseData` must differ from the snapshot's by exactly
`attributeList`. If the snapshot is ever refreshed with `attributeList`, with a
member the overlay does not restate, or with a changed target, value set,
constraint or timestamp format, that test fails — and the local declaration
should then give way to the modelled shape.

`tests/all/quick_response_data_declaration.rs` pins the arrangement itself: that
the crate holds ONE `QuickResponseData` type whichever module path reaches it, and
that every operation answering with one reports the members the overlay declares —
each `@required` one, `attributeList`, and nothing the overlay does not declare.

## `StartContentUploadRequest$contentType`

- **What AWS does**: accepts `application/json+guide` as well as the media types the
  snapshot's pattern admits, and quotes the whole live pattern back — with
  `(application/json\+guide)` as its FIRST alternative — in the `ValidationException` it
  refuses a media type outside the set with. Recorded in the `simparity-wire-aws-v1` wire
  fixture `wisdom-content-upload-and-identifier-validation` (step `task#4`).
- **What the snapshot declares**: `com.amazonaws.qconnect#ContentType` with a pattern whose
  first alternative is `(text/(plain|html|csv))`.
- **Where it is declared**: `src/ops/types/start_content_upload_request_types.rs`, declared
  from `src/ops/types_local/mod.rs` and re-exported by `shared_types.rs` exactly as
  `QuickResponseData` is, for the same reason. The pattern is what BOTH halves of that
  behaviour come from — which media types are accepted and the expression the refusal quotes
  — so it is declared once, in the overlay, and the input schema is generated from there.
  The overlay also restates the `StartContentUpload` operation itself: codegen reads an
  input shape's route off the operation that takes it (`@http`), so a request shape in the
  overlay needs its operation there too. WHICH of those media types a knowledge base takes
  an upload of is a different rule, in `src/state.rs` (`takes_content_upload`), and
  `tests/all/content_constraint_refusals.rs` pins both on the wire.

## After a model refresh

The modules' `mod` lines are out of the generator's reach, so the crate keeps
building through them. What the op-stub generator does rewrite is
`src/ops/types/shared_types.rs`, into which it renders a `QuickResponseData` of its
own, and `src/ops/types/start_content_upload_types.rs`, into which it renders a
`StartContentUploadInput`, so a refresh of the snapshot leaves two things to redo, which
the compiler points at: drop those rendered declarations and leave the re-exports of the
local ones in their place — those modules load the snapshot alone, so a declaration
carrying `attributeList`, or the wider pattern, does not resolve there.

Then restate in `local-additions.json` whatever members the refreshed snapshot
added, which is what the overlay test above asks for.

