Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: 312e9ee6321d4f008b7555174cae40350fa5e21b

# CreateDataIntegrationFlow stores `tags` that no tagging operation can ever resolve (tagged_resource reads no flow ARN)

_Filed: 2026-12-04T20:33:23Z_
_Operation: CreateDataIntegrationFlow | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `312e9ee6321d4f008b7555174cae40350fa5e21b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateDataIntegrationFlow` persists the request's `tags` onto the flow record, and the record's own field documentation says they are kept "for the tagging operations to report". They cannot be: the single ARN resolver both tagging directions go through (`crate::state::tagged_resource`) recognises only an instance, a namespace and a dataset resource portion, so a flow ARN (`arn:aws:scn:<region>:<account>:instance/<id>/data-integration-flows/<name>` — a value the modelled `AscResourceArn` pattern admits, since it allows `[-_./A-Za-z0-9]*` after the instance id) resolves to `None`. `ListTagsForResource` therefore answers 404 "Resource not found." for a flow, `TagResource`/`UntagResource` refuse it the same way, and the stored map is read by nothing in the crate (grep for `.tags` shows readers for instances, namespaces and datasets only). The tags a caller sends to `CreateDataIntegrationFlow` are thus write-only state: accepted, persisted, and unobservable through any operation.

## Evidence

services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1111-1114 — "/// The flow's tags. `tags` is `notProperty` on the create request and absent from the `DataIntegrationFlow` shape, so they are stored for the tagging operations to report rather than projected onto the wire shape here. pub tags: BTreeMap<String, String>,"

The write: services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_data_integration_flow.rs:255 — `tags: input.tags.unwrap_or_default().into_iter().collect(),`

The resolver every tag read/write uses, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1348-1358:
```
match segments.as_slice() {
    [instance_id] => Some(TaggedResource::Instance(...)),
    [instance_id, "namespaces", name] => Some(TaggedResource::Namespace(...)),
    [instance_id, "namespaces", namespace, "datasets", name] => Some(TaggedResource::Dataset(...)),
    _ => None,
}
```
and services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:2106-2113 (`resource_tags`), whose match has arms for Instance/Namespace/Dataset only — the same three in `resource_tags_mut` (2118-2132).

Smithy, `CreateDataIntegrationFlowRequest$tags`: "The tags of the DataIntegrationFlow to be created".

Test coverage: tests/all/resource_tagging.rs contains no flow case at all (grep for "flow" finds nothing), and tests/all/data_integration_flows.rs:746-747 only asserts that `tags` is absent from the `DataIntegrationFlow` shape — nothing pins flow tags as unreadable.

## Steps to Reproduce

1. CreateInstance and wait until it reports `Active`.
2. PUT /api/data-integration/instance/{instanceId}/data-integration-flows/orders-flow with a valid `sources`/`transformation`/`target` plus {"tags":{"team":"supply"}} — observe 200.
3. GET /api/tags/arn%3Aaws%3Ascn%3Aus-east-1%3A<account>%3Ainstance%2F{instanceId}%2Fdata-integration-flows%2Forders-flow — observe 404 ResourceNotFoundException "Resource not found." instead of the tag the create stored.
4. Note that no other operation reports the flow's tags either: `DataIntegrationFlow` has no `tags` member, so the stored map is unreachable.
