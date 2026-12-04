# Local additions to the Smithy model snapshot

`com-amazonaws-ecrpublic-spencerfrontendservice.json` in this directory is a
snapshot of the published ECR Public model and is kept EXACTLY as shipped: it is
a third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so
an edit there would be invisible to a reader of the crate's source and lost on
the next refresh.

When AWS answers an operation with a member that snapshot does not declare, the
member is declared in this crate's own source instead, from the small overlay
model `local-additions.json` beside the snapshot, so the declaration is
generated the same way every modelled shape is — one member list, one set of
constraint traits, no hand-written schema or serializer. The same mechanism is
used by `services/service-com-amazonaws-workspaces-workspacesservice`
(`smithy-model/local-additions.json` +
`src/ops/types/workspace_properties_types.rs`).

## The overlay is currently EMPTY

There is nothing this crate declares locally: every member it reports is a
member the snapshot declares.

### Retired: `ImageDetail$repositoryType`

The overlay used to restate `com.amazonaws.ecrpublic#ImageDetail` and add
`repositoryType`, the registry tier of the repository an image sits in, which
AWS answered `DescribeImages` with while the snapshot of the day declared
neither the member nor a `RepositoryType` shape.

The refreshed snapshot declares both — `ImageDetail$repositoryType` targeting
the `RepositoryType` enum (`FREE` / `PREMIUM`), which several request members
now carry as well — so the local declaration gave way to the modelled shape,
exactly as this document said it should. `ImageDetail` is the generated shape in
`src/ops/types/describe_images_types.rs`, the value catalogue is the generated
`REPOSITORY_TYPE_VALUES` in `src/ops/types/shared_types.rs`, and
`src/ops/types/image_detail_types.rs` declares nothing any more.

`tests/all/image_detail_repository_type.rs` still pins what the service reports
for the member, now against the snapshot itself: the member and its target, the
value set the catalogue must equal, and the tier a repository of this registry
is hosted in.
