# Local additions to the Smithy model snapshot

`com-amazonaws-savingsplans-awssavingsplan.json` in this directory is a snapshot of the
published Savings Plans model and is kept EXACTLY as shipped: it is a third-party
artefact consumed at build time by `#[smithy_macros::smithy]`, so an edit there would be
invisible to a reader of the crate's source and lost on the next refresh of the snapshot.

One member class of this service is held to a constraint WIDER than the published
snapshot states. The shapes that carry it are declared in this crate's own source
instead, from a small overlay model beside the snapshot (`local-additions.json`), so the
declaration is generated the same way every modelled shape is — one member list, one set
of constraint traits, no hand-written schema, serializer or validator. The same mechanism
is used by `services/service-com-amazonaws-cloudwatchomni-cloudwatchomnifrontend`
(`smithy-model/local-additions.json` + `src/ops/types/get_view_types.rs`) and by
`services/service-com-amazonaws-dynamodb-dynamodb-20120810`.

## `SavingsPlanArn` admits every AWS partition, not only `aws`

- **What AWS does**: a Savings Plan ARN's partition field is the stem `aws` optionally
  continued by a partition name of lower-case letters and hyphens — `aws`, `aws-cn`,
  `aws-us-gov`, `aws-iso-b` — which is the expression a refusal of a value outside the
  class advertises, and so the rule a client that compiles that expression derives. An
  ARN in a suffixed partition gets past the front door and is answered from the store (a
  404 when nothing holds the plan).
- **What the snapshot declares**:
  `@pattern("^arn:aws:[a-z]+:([a-z]{2}-[a-z]+-\d{1}|):(\d{12}):savingsplan\/(…)$")` on
  `SavingsPlanArn`, with the partition as the bare literal `aws`. Held to it, the front
  door refuses ARNs the service serves and advertises an expression narrower than the one
  it enforces, so no caller in a non-commercial partition can tag, untag or list the tags
  of any plan.
- **Where it is declared**: the four inputs that carry such an ARN —
  `src/ops/types/tag_resource_types.rs`, `src/ops/types/untag_resource_types.rs`,
  `src/ops/types/list_tags_for_resource_types.rs` and
  `src/ops/types/describe_savings_plans_types.rs` — each naming `local-additions.json`,
  which restates those structures against the snapshot's own members, targets and
  `@required` markings, with the partition group `aws([-a-z]*)?` inside `SavingsPlanArn`.
  The list's length bound, the pagination token, the page-size range and every other
  constraint are the snapshot's own, so only the one group differs. The refusal's wording
  is untouched: the expression a clause quotes is the `@pattern` of the member that was
  refused, so it follows the declaration, and the set the boundary enforces and the text
  it advertises cannot drift apart. The crate's shared ARN parse
  (`crate::state::is_aws_partition`) mirrors the same group.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen reads:
`SavingsPlanArnList` with its length bound, `TagMap` with its key and value shapes,
`TagKeyList`, `SavingsPlanIdList`, `PaginationToken` with its length and pattern,
`MaxResults` with its range, `SavingsPlanStateList` with the state enum's values, and
`SavingsPlanFilterList`, whose element is a structure declared from the snapshot and so
carries that structure's id alone.

`tests/all/arn_partition_family.rs` pins both halves on the wire — which partitions every
operation carrying such an ARN admits, and that the expression a refusal advertises
decides exactly the ARNs the front door decides. If the snapshot is ever refreshed with
the wider partition group, the local declarations should give way to it: drop the
`model = …` argument from the four declarations and delete the overlay entries.
