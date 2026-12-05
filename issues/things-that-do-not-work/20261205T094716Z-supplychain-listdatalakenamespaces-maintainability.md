Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 3eb28c53e20f71475357edd413e20cc3ec7639de

# The page-token envelope is hand-rolled five times in this crate, and the copies have already drifted

_Filed: 2026-12-05T09:47:16Z_
_Operation: ListDataLakeNamespaces | Class: maintainability_

> _Note: this issue was identified against the code base at commit `3eb28c53e20f71475357edd413e20cc3ec7639de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Each of the five paginated listings carries its own private copy of one computation: hex-encode `"<stamp><field>:<field>…"`, and on the way back hex-decode, `strip_prefix(PAGE_STAMP)`, `split(':')`, pull the fields, check `fields.next().is_none()`, compare the query-identity fields and validate the resume key's modelled form. The five copies are byte-for-byte the same shape with a different stamp and a different arity, and they have already drifted in the parts that are supposed to be shared: ListDataLakeNamespaces and ListDataIntegrationEvents validate their resume key through `crate::state::is_modelled_namespace_name` / `crate::state::is_modelled_uuid`, while ListDataLakeDatasets and ListDataIntegrationFlows each re-state the same kind of check locally (`is_modelled_dataset_name`, `is_modelled_flow_name`, with their own MIN/MAX consts), and the refusal the decode feeds differs between them (ListDataLakeNamespaces uses `crate::state::UNISSUED_PAGE_TOKEN_MESSAGE`, the others inline their own sentence). Lifting the envelope into one helper in `crate::state` — parameterised by the stamp, the identity fields and a resume-key predicate — would produce exactly the same token bytes and exactly the same refusal decisions, so every response and every existing test stays unchanged, while the next listing added cannot re-derive the format a sixth time.

## Evidence

Copy 1, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_lake_namespaces.rs:293-312:
```
fn encode_page_token(instance_id: &str, name: &str) -> String {
    ::hex::encode(format!("{PAGE_STAMP}{instance_id}:{name}").as_bytes())
}
...
fn decode_page_token(token: &str, instance_id: &str) -> Option<String> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    let mut fields = decoded.strip_prefix(PAGE_STAMP)?.split(':');
    let token_instance = fields.next()?;
    let token_name = fields.next()?;
    (fields.next().is_none()
        && token_instance == instance_id
        && crate::state::is_modelled_namespace_name(token_name))
    .then(|| token_name.to_string())
}
```

Copy 2, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_integration_flows.rs:296-321 — the same computation, with a locally re-stated key predicate:
```
fn encode_page_token(instance_id: &str, name: &str) -> String {
    ::hex::encode(format!("{PAGE_STAMP}{instance_id}:{name}").as_bytes())
}
...
fn decode_page_token(token: &str, instance_id: &str) -> Option<String> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    let mut fields = decoded.strip_prefix(PAGE_STAMP)?.split(':');
    let token_instance = fields.next()?;
    let token_key = fields.next()?;
    (fields.next().is_none() && token_instance == instance_id && is_modelled_flow_name(token_key))
        .then(|| token_key.to_string())
}

fn is_modelled_flow_name(value: &str) -> bool {
    (MIN_FLOW_NAME_LEN..=MAX_FLOW_NAME_LEN).contains(&value.chars().count())
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
```

The other three copies: src/ops/list_data_lake_datasets.rs:321-352, src/ops/list_data_integration_flow_executions.rs:332-353, src/ops/list_data_integration_events.rs:296-323 (plus src/ops/list_instances.rs:300-313, the position-keyed variant of the same envelope).

Existing tests that cover the behaviour a lift must preserve: tests/all/data_lake_namespace_listing.rs:507 `a_next_token_this_listing_did_not_issue_is_refused` and :604 `a_page_token_still_reports_the_rest_when_the_namespace_it_names_is_gone`; tests/all/data_lake_dataset_listing.rs:547, tests/all/data_integration_flows.rs:2841, tests/all/flow_executions.rs:1287, tests/all/data_integration_events.rs:737 — each listing's "a token this service did not issue is refused" test.

## Steps to Reproduce

1. Open the five listing handlers under services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_*.rs and compare the `encode_page_token` / `decode_page_token` pairs at the bottom of each file.
2. Observe the identical hex + stamp + `split(':')` + field-count + identity-comparison computation repeated once per listing.
3. Observe the drift the copies already carry: two validate the resume key through `crate::state` helpers while two re-state an equivalent predicate locally, and one feeds `crate::state::UNISSUED_PAGE_TOKEN_MESSAGE` to its refusal while the others inline their own sentence.
