Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: cb9559d6f3089d2fa369d4de720e709b697e41ca

# A full 100-entry regions list is accepted, and the endpoint it creates reports 101 Regions — one past the modelled RegionList bound

_Filed: 2026-12-07T06:34:18Z_
_Operation: CreateWebFunctionEndpoint | Class: validation_

> _Note: this issue was identified against the code base at commit `cb9559d6f3089d2fa369d4de720e709b697e41ca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`regions` is bounded by the model at 1..100 entries on BOTH the request and every response member that reports it, and the member documents that the service ADDS the home Region to whatever the caller named: "The home Region is added automatically if you don't include it". The crate implements the addition (`endpoint_regions` inserts the home Region and then every requested Region) but nothing judges the SIZE of the resulting set, and the one rule the crate applies to `regions` (`endpoint_config_violation`) only checks the HomeRegion case, an empty list and a list naming nothing but the home Region.

So a `MultiRegion`/`PerRegion` create carrying the largest list the model allows — 100 Regions, none of them the home Region, which the request boundary accepts because it is exactly at the bound — is accepted, and the endpoint it stores carries 101 Regions. Every reader then reports a `regions` list of 101 entries (`CreateWebFunctionEndpoint`, `GetWebFunctionEndpoint`, `UpdateWebFunctionEndpoint`, `ListWebFunctionEndpoints` summaries) and a `regionalEndpoints` map with 101 keys: a response whose own `regions` member the model says cannot hold more than 100. The same path is reached through `CreateWebFunction`'s `endpointConfig`, which calls the same two functions.

## Evidence

Model (`smithy_query(query="shape", shape="RegionList")`): `"RegionList": {"type": "list", "length": {"min": 1, "max": 100}, "uniqueItems": true, ...}` — and the response member targets it: `FunctionEndpointSummary` -> `"regions": {"target": "RegionList", "required": true, "length": {"min": 1, "max": 100}}`, restated in services/service-com-amazonaws-lambdaweb-lambdaweb/OPERATIONS.md:119 for CreateWebFunctionEndpoint's output: "`regions` (list<string>, len 1..100, required)".

The member's own doc states the addition the handler performs (`smithy_query(query="shape", shape="CreateWebFunctionEndpointRequest")`, member `regions`): "Required when the endpoint type is `MultiRegion` or `PerRegion`: specify at least one Region other than the Region where you create the endpoint (the home Region). The home Region is added automatically if you don't include it; specifying only the home Region isn't allowed."

The code that adds it, with no bound on the result — services/service-com-amazonaws-lambdaweb-lambdaweb/src/state/endpoints.rs:960-974:
```
    let mut regions: BTreeMap<String, EndpointRegion> = BTreeMap::new();
    let mut insert = |region: &str| { ... };
    insert(home_region);
    if endpoint_type != ENDPOINT_TYPE_HOME_REGION {
        for region in requested.unwrap_or_default() {
            insert(region);
        }
    }
    regions
```

The only rule applied to `regions` — services/service-com-amazonaws-lambdaweb-lambdaweb/src/state/endpoints.rs:856-878 — judges the HomeRegion case, emptiness and "at least one Region other than the home Region", and nothing else:
```
    let named: Vec<&String> = regions.unwrap_or_default().iter().collect();
    let has_other_region = named.iter().any(|region| region.as_str() != home_region);
    ...
    if named.is_empty() { return Some(format!("The regions parameter is required when endpointType is {endpoint_type}.")); }
    if !has_other_region { return Some(...); }
    None
```
It is called at services/service-com-amazonaws-lambdaweb-lambdaweb/src/ops/create_web_function_endpoint.rs:424-431, and the stored set is then reported verbatim at services/service-com-amazonaws-lambdaweb-lambdaweb/src/ops/create_web_function_endpoint.rs:616 (`regions: endpoint.region_list()`) and :623 (`regional_endpoints: endpoint.regional_endpoints()`).

Test coverage: the `regions` rows in services/service-com-amazonaws-lambdaweb-lambdaweb/tests/all/web_function_endpoint.rs carry at most three Regions (lines 234-236: `requested_regions: Some(&["us-west-2", "eu-central-1", REGION])`, `expected_regions: &["eu-central-1", "us-west-2", REGION]`), so nothing pins the behaviour at the bound and no comment or test in the crate justifies a 101-entry answer.

## Steps to Reproduce

1. Sign every call for us-east-1 (the home Region of the function created below).
2. CreateWebFunction with `{"functionName":"regions-bound","revisionConfig":{...}}` so the function exists with one revision.
3. CreateWebFunctionEndpoint on that function with `endpointType: "PerRegion"`, `authType: "IamAuth"` and `regions` holding exactly 100 distinct Region labels, none of them `us-east-1` (the request boundary accepts it: RegionList's max is 100).
4. Read the 202 response: `regions` holds 101 entries — the 100 requested plus the automatically added home Region `us-east-1` — and `regionalEndpoints` has 101 keys, although the model bounds that member's list at 100.
5. GetWebFunctionEndpoint for the same endpoint: the same 101-entry `regions` list is reported again, so the over-long set is stored, not just echoed.
