# Local additions to the Smithy model snapshot

`com-amazonaws-lambda-awsgirapiservice.json` in this directory is a snapshot of the
published AWS Lambda model and is kept EXACTLY as shipped: it is a third-party artefact
consumed at build time by `#[smithy_macros::smithy]`, so an edit there would be invisible
to a reader of the crate's source and lost on the next refresh.

One member of this service is held to a constraint the published snapshot does not state,
and one admits a value the snapshot does not declare. Each is declared in this crate's own
source instead, from a small overlay model beside the snapshot (`local-additions.json`), so
the declaration is generated the same way every modelled shape is — one member list, one set
of constraint traits, no hand-written schema, serializer or validator.

## `TaggableResource` admits a layer ARN

- **What AWS does**: the `Resource` label of the three tag operations
  (`ListTags` `GET`, `TagResource` `POST`, `UntagResource` `DELETE`, all bound to
  `/2017-03-31/tags/{Resource}`) admits the ARN of a Lambda LAYER, and the constraint
  refusal of a value outside the pattern quotes an alternation carrying
  `layer:([a-zA-Z0-9-_]+)` between the `function:` and the `code-signing-config:`
  alternatives. Recorded behaviour: corpus `simparity-behavioral-aws-v1`, unit
  `lambda.blueprint-tag-list-tags-rejected-for-a-bare-function-name`, and the same
  difference recorded for all three operations in corpus `simparity-wire-aws-v1`, fixture
  `lambda-microvms-tag-error-paths`, steps `task#1`–`task#3` — where the sibling
  `lambdamicrovms` model, whose snapshot carries that alternative, is the published model
  that agrees with the recordings.
- **What the snapshot declares**: the same pattern WITHOUT the `layer:` alternative. Held
  to it, the request walk in front of these operations refuses a layer ARN the recorded
  service answers, and the clause it quotes for every other refused value names an
  alternation the service does not apply — the pattern is both the acceptance predicate
  for the label and the requirement the refusal states, so the two cannot be allowed to
  disagree.
- **Where it is declared**: `src/ops/types/list_tags_types.rs`,
  `src/ops/types/tag_resource_types.rs` and `src/ops/types/untag_resource_types.rs`, which
  hold the three operations' input types. Each is generated from `local-additions.json`,
  which restates its structure against the snapshot's own target shapes — so the label's
  length, the member being `@required`, the path binding, the `tagKeys` query binding and
  the tag map's own key and value constraints are captured exactly as the snapshot spells
  them — with the alternation the service applies.
- **What else is in the overlay**: only the shapes those members target, and only as much
  of each as codegen reads.

`tests/all/taggable_resource_alternation.rs` pins the two halves on the wire — every
alternative the expression names reaching the handler, and every value outside it refused
quoting that same expression — beside `tests/all/tag_resource_arn_constraint.rs`, which
holds the whole message to AWS's envelope. If the snapshot is ever refreshed with the
`layer:` alternative, the local declaration should give way to the modelled shape and the
derives in those three types modules should go back to naming the snapshot alone.

## `InvokeWithResponseStreamRequest$InvocationType` admits `Event`

- **What AWS does**: the response-streaming entry point
  (`POST /2021-11-15/functions/{FunctionName}/response-streaming-invocations`) admits the
  same three invocation types the buffered one does, and the constraint refusal of a value
  outside the set quotes
  `Member must satisfy enum value set: [DryRun, RequestResponse, Event]` — the service's own
  statement of the values this member admits. A request naming `Event` is SERVED: the
  invocation runs and its response is streamed, exactly as for `RequestResponse`. Recorded
  behaviour: corpus `simparity-wire-aws-v1`, fixture
  `invoke-stream-invocation-type-enum-is-case-sensitive`, steps `task#4` (`Event`, answered
  `200` with the `PayloadChunk` → `InvokeComplete` sequence) and `task#5` (a value outside
  the set, whose refusal states the three).
- **What the snapshot declares**: `ResponseStreamingInvocationType` with `RequestResponse`
  and `DryRun` only. Held to it, the request walk in front of the operation refuses an
  invocation the recorded service streams, and the clause it quotes for every other refused
  value names a set short of what the service admits — the value set is both the acceptance
  predicate for the member and the requirement the refusal states, so the two cannot be
  allowed to disagree.
- **Where it is declared**: `src/ops/types/invoke_with_response_stream_types.rs`, which holds
  that operation's input type. It is generated from `local-additions.json`, which restates
  the structure against the snapshot's own target shapes — so the name's length bound and
  pattern, the member being `@required`, the path binding, the header and query bindings, the
  qualifier's and the tenant's own bounds and patterns and the payload's sensitivity are
  captured exactly as the snapshot spells them — with the third invocation type the service
  admits. The ORDER a refusal states the set in is not a property of the model and lives
  where every other value-set order of this service does, in `src/service.rs`.
- **What else is in the overlay**: only the shapes those members target, and only as much of
  each as codegen reads.

`tests/all/response_stream_invocation_types.rs` pins both halves: the overlay against the
snapshot, so a restatement that drops a member or a bound fails; and the wire, where every
admitted invocation type is served as an event stream and a value outside the set is refused
stating the whole set. If the snapshot is ever refreshed with the third invocation type, the
local declaration should give way to the modelled shape and that types module's derive
should go back to naming the snapshot alone.
