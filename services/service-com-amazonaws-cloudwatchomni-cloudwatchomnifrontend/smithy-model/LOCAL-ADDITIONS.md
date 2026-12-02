# Local additions to the Smithy model snapshot

`com-amazonaws-cloudwatchomni-cloudwatchomnifrontend.json` in this directory is a snapshot
of the published model and is kept EXACTLY as shipped: it is a third-party artefact consumed
at build time by `#[smithy_macros::smithy]`, so an edit there would be invisible to a reader
of the crate's source and lost on the next refresh of the snapshot.

One member of this service is held to a constraint WIDER than the published snapshot states.
The shapes that carry it are declared in this crate's own source instead, from a small
overlay model beside the snapshot (`local-additions.json`), so the declaration is generated
the same way every modelled shape is — one member list, one set of constraint traits, no
hand-written schema, serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-eks-awswesleyfrontend`
(`smithy-model/local-additions.json` + `src/ops/types/describe_addon_versions_types.rs`) and
by `services/service-com-amazonaws-pcs-awsparallelcomputingservice`.

## `ViewName` admits the period among its trailing characters

- **What AWS does**: a view name is the `view.` prefix, one lowercase alphanumeric character
  and then up to 250 characters drawn from the lowercase alphanumerics, the hyphen, the
  underscore AND the period — which is the expression a refusal of a name outside the class
  advertises, and so the rule a client that compiles that expression derives. Dotted names
  (`view.sales.weekly`) are served.
- **What the snapshot declares**: the snapshot in this directory now spells the class with the
  period as well, but a snapshot is refreshed from the published model and has carried the
  class WITHOUT it (`@pattern("^view\.[a-z0-9][a-z0-9_-]{0,250}$")`). Held to that narrower
  class, the front door refuses names the service serves and advertises an expression narrower
  than the one it enforces, so the class the wire admits is declared here rather than taken
  from whichever class a refresh brings.
- **Where it is declared**: the four inputs that carry a view name —
  `src/ops/types/create_view_types.rs`, `src/ops/types/get_view_types.rs`,
  `src/ops/types/update_view_types.rs`, `src/ops/types/delete_view_types.rs` — each naming
  `local-additions.json`, which restates those structures against the snapshot's own members,
  targets and `@required` markings, with the period inside `ViewName`'s trailing class. The
  length bounds, the idempotency token and every other constraint are the snapshot's own, so
  the trailing character class is the only thing this declaration decides for itself. The
  refusal's wording is untouched: the expression a
  clause quotes is the `@pattern` of the member that was refused
  (`service_common::validation_message`), so it follows the declaration.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen reads:
`ViewDefinition`, `ViewDescription`, `TagMap` with its key and value shapes, each with the
length traits the snapshot spells for them. The idempotency token targets the Smithy
prelude's `String`, which no model file declares, and keeps its own member traits.

`tests/all/view_name_rule.rs` pins both halves on the wire — which names every operation
carrying a view name admits, and that the expression a refusal advertises decides exactly
the names the front door decides. `tests/all/view_name_character_class.rs` sweeps EVERY
character at each position the expression treats differently, so a class narrowed or widened
by one character fails a row naming that character — a snapshot refresh that narrows the
class again cannot pass unnoticed, whichever file the class is read from.

## Retiring the overlay

A declaration here SHADOWS the snapshot's structure of the same name, so while the overlay
stands, a refresh that adds a member to one of the four view requests, or re-marks one, has
to be mirrored into `local-additions.json` — nothing else reads the refreshed member list.
That is the whole cost of keeping it, and it is why the overlay holds no more than the view
requests and the shapes they target.

The overlay exists for the one character class, so it should be retired once the class is no
longer in question: drop the `model = …` argument from the four declarations, delete
`local-additions.json`, and delete this file. Retire it when the published model is the
source of the wide class — not merely when one snapshot in the tree happens to spell it —
and run the two suites above afterwards: they decide the names on the wire, so they fail if
retiring the overlay narrows what the front door serves.
