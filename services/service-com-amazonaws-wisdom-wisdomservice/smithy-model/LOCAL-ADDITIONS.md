# Local additions to the Smithy model snapshot

`com-amazonaws-wisdom-wisdomservice.json` in this directory is a snapshot of the
published Amazon Connect Wisdom model and is kept EXACTLY as shipped: it is a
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
- **What the snapshot declares**: `com.amazonaws.wisdom#QuickResponseData` with
  eighteen members, none of them `attributeList`. The keys themselves are
  modelled: `ContactAttributeKeys` (a `@uniqueItems` list of
  `ContactAttributeKey`) is what `QuickResponseSearchResultData` reports a
  search's resolved and unresolved attributes as, so the overlay member targets
  that shape rather than inventing one.
- **Where it is declared**: `src/ops/types/quick_response_data_types.rs`, whose
  `QuickResponseData` is the single type every quick-response write and read
  reports. It is generated from `local-additions.json`, which restates the
  eighteen modelled members — with their own targets, so every length, pattern,
  enum value and the `@timestampFormat` of both timestamps is captured exactly as
  the snapshot spells it — and adds the nineteenth.
- **What else is in the overlay**: only the shapes those nineteen members target,
  and only as much of each as codegen reads. `QuickResponseContents` and
  `GroupingConfiguration` are structures, which codegen resolves through the Rust
  field's type rather than through the model, so the overlay declares the shape
  without restating its members; the modelled types in `shared_types.rs` are what
  those members read and write.

`tests/all/local_model_overlay.rs` pins this overlay against the snapshot: every shape
it restates is compared declaration for declaration, and each deliberate difference is
enumerated there — the members a shape adds, the shapes restated for their type alone,
the shapes the snapshot does not declare, and the one shape declared wider than the
snapshot. If the snapshot is ever refreshed with one of those members, with a member an
overlay shape does not restate, or with a changed target, value set, constraint or
timestamp format, that test fails — and the local declaration should then give way to the
modelled shape.

`tests/all/quick_response_optional_members.rs` pins `attributeList` on the wire,
alongside the rest of the quick-response answer.

## `KnowledgeBaseData$lastModifiedTime` / `$lastModifiedRegion`

- **What AWS does**: every 200 answer that carries a `KnowledgeBaseData` reports
  `lastModifiedTime`, an epoch-seconds timestamp of the last write to the record, and
  `lastModifiedRegion`, the Region that write was served in. Recorded in the
  `simparity-wire-aws-v1` wire fixtures of the content plane, on every
  `CreateKnowledgeBase`.
- **What the snapshot declares**: `com.amazonaws.wisdom#KnowledgeBaseData` with eleven
  members, neither of these among them.
- **What the CURRENT model of this same endpoint declares**: both members, on
  `KnowledgeBaseData` AND on `KnowledgeBaseSummary`
  (`smithy_query(query="shape",shape="KnowledgeBaseData",model_path="services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json")`:
  `lastModifiedTime` targets `Timestamp` and `lastModifiedRegion` an `AwsRegion` of
  length 8..31) — so the overlay restates that declaration rather than inventing one, and
  adds the pair to both shapes. `AwsRegion` is the one shape here the snapshot declares
  nothing of.
- **Where it is declared**: `src/ops/types/knowledge_base_data_types.rs`, whose two types
  are the single `KnowledgeBaseData` and `KnowledgeBaseSummary` of this crate.
  `tests/all/knowledge_base_last_modified.rs` pins both members on the wire.

## `StartContentUploadRequest$contentType`

- **What AWS does**: accepts `application/json+guide` as well as the media types the
  snapshot's pattern admits, and quotes the whole live pattern back — with
  `(application/json\+guide)` as its FIRST alternative — in the `ValidationException` it
  refuses a media type outside the set with. Recorded in
  `wisdom-content-upload-and-identifier-validation`.
- **What the snapshot declares**: `com.amazonaws.wisdom#ContentType` with a pattern whose
  first alternative is `(text/(plain|html|csv))`.
- **Where it is declared**: `src/ops/types/start_content_upload_request_types.rs`. The
  pattern is what BOTH halves of that behaviour come from — which media types are accepted
  and the expression the refusal quotes — so it is declared once, in the overlay, and the
  input schema is generated from there. The overlay also restates the `StartContentUpload`
  operation itself: codegen reads an input shape's route off the operation that takes it
  (`@http`), so a request shape in the overlay needs its operation there too.
  `tests/all/content_api_refusals.rs` pins both halves on the wire.
