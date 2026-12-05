Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 69dd9b567d169424411945da3fc6e9f75178c915

# The single unissued-page-token sentence is used by one of six listings; the other five inline two further wordings

_Filed: 2026-12-04T23:43:27Z_
_Operation: ListInstances | Class: error-response_

> _Note: this issue was identified against the code base at commit `69dd9b567d169424411945da3fc6e9f75178c915`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::UNISSUED_PAGE_TOKEN_MESSAGE` exists so that, in its own words, "the listings cannot drift into several sentences for one refusal" — the refusal of a `nextToken` this service did not issue. Exactly one of the six paginated operations uses it (`ListDataLakeNamespaces`). The other five build the sentence inline, and they do not agree: `ListInstances` inlines a literal identical to the constant, while `ListDataLakeDatasets`, `ListDataIntegrationFlows`, `ListDataIntegrationFlowExecutions` and `ListDataIntegrationEvents` inline a different sentence ending "for this query". So the rule the constant's doc states is broken by the code under it: one crate answers two different bodies for one refusal, and five copies of the literal can drift from the constant independently.

## Evidence

The rule, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:365-374:
```
/// How a paginated read of this service refuses a `nextToken` it did not issue.
/// ... The APIs document a refusal for such a value, never a page, and the modelled
/// `ValidationException` (HTTP 400) is the channel every paginated operation here has for
/// it. Stated once, here, so the listings cannot drift into several sentences for one
/// refusal. ...
pub const UNISSUED_PAGE_TOKEN_MESSAGE: &str = "nextToken is not a pagination token this service issued";
```

The one user, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_lake_namespaces.rs:216-218:
```
message: Some(
    crate::state::UNISSUED_PAGE_TOKEN_MESSAGE.to_string(),
),
```

The duplicated literal, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_instances.rs:186-191:
```
message: Some(
    "nextToken is not a pagination token this service issued".to_string(),
),
```

The divergent sentence, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_lake_datasets.rs:247-251:
```
message: Some(
    "nextToken is not a pagination token this service issued for this \
     query"
        .to_string(),
),
```
and the same three further copies at src/ops/list_data_integration_flows.rs:227-231, src/ops/list_data_integration_flow_executions.rs:264-268 and src/ops/list_data_integration_events.rs:225-229.

Test coverage: the refusal class (400 ValidationException for a token the service did not issue) is exercised per listing, but no test asserts one shared sentence across the six — the constant is referenced by exactly one handler (grep for `UNISSUED_PAGE_TOKEN_MESSAGE` finds its definition and the single `list_data_lake_namespaces.rs` use).

## Steps to Reproduce

1. CreateInstance and poll GetInstance until it reports `Active`.
2. GET /api/instance?maxResults=5&nextToken=deadbeef — observe 400 with message "nextToken is not a pagination token this service issued".
3. GET /api/datalake/instance/{instanceId}/namespaces/sales/datasets?maxResults=5&nextToken=deadbeef — observe 400 with message "nextToken is not a pagination token this service issued for this query".
4. GET /api/datalake/instance/{instanceId}/namespaces?maxResults=5&nextToken=deadbeef — observe the constant's sentence again: three handlers, two sentences, for the refusal src/state.rs:365-374 says is "Stated once, here, so the listings cannot drift into several sentences".
