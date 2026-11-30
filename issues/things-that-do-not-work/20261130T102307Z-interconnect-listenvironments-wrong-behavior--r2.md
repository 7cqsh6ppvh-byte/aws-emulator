Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c5ef5a7fea737cc6aa8c5b46911bbd47cdf3391b

# The published environmentId is built from the unbounded signing-region text, so a catalog entry can exceed EnvironmentId's @length(max: 64) and then be unusable as an input on its own endpoint

_Filed: 2026-11-30T10:23:07Z_
_Operation: ListEnvironments | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c5ef5a7fea737cc6aa8c5b46911bbd47cdf3391b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`environment_catalog` derives the one published `environmentId` per Region as `mce-aws-<partner>-<facility>`, where `<facility>` is `region_facility_code(region)` — the city code for one of the 29 table entries, or, for every other Region string, the REGION TEXT ITSELF. That Region text is the region field of the request's SigV4 credential scope (`request_region`), which nothing in this crate bounds or shapes.

`mce-aws-gcp-` is 12 characters, so any signing region of 53 or more characters produces an `environmentId` of 65+ characters. The model bounds the member exactly: `EnvironmentId` is `@length(min: 1, max: 64)` and `Environment$environmentId` is `@required`. Output members are not walked by the boundary validator, so nothing catches it: `ListEnvironments` answers 200 with a `@required` member outside its own declared constraint, and `GetEnvironment` does the same from the same catalog function. `CreateConnection` then copies that value into `Connection$environmentId`, which carries the identical `@length(min: 1, max: 64)`.

The second half of the defect is that the over-long id is not merely cosmetic — it makes that endpoint's whole catalog unaddressable. `GetEnvironmentRequest$id`, `ListAttachPointsRequest$environmentId` and `CreateConnectionRequest$environmentId` all target `EnvironmentId`, so the boundary validator refuses the very id the listing just published, with this service's `ValidationException`. On such an endpoint `ListEnvironments` offers an Environment that `GetEnvironment` can never read, `ListAttachPoints` can never list attach points for, and `CreateConnection` can never create a connection on.

That contradicts three rules the crate states for itself: the module doc's "a `GetEnvironment` is byte-identical to the entry `ListEnvironments` returned for that id", `environment_catalog`'s "what a Region's listing offers is exactly what a create through that Region's endpoint accepts", and `environment_id_in`'s own claim that the derived id is "Well inside the `@length(min: 1, max: 64)` the model gives `EnvironmentId`" — a claim whose qualifier ("for every Region id AWS publishes") is exactly the case the code does not cover. The defect is that a model-constrained, server-owned identifier is assembled verbatim out of uncontrolled request text instead of being derived so it always satisfies the member it travels on.

This is distinct from the open collision finding on the same helper (that one is about two Regions producing ONE id; this one is about an id outside the modelled length, and about the input members that then refuse it).

## Evidence

The model's bound on the member the catalog writes — `smithy_query(query="shape", shape="EnvironmentId")`:
```
"EnvironmentId": {"type": "string", "length": {"min": 1, "max": 64}}
```
and `smithy_query(query="shape", shape="Environment")`:
```
"environmentId": {"target": "EnvironmentId", "required": true, "length": {"min": 1, "max": 64}, "doc": "<p>The identifier of this <a>Environment</a> </p>"}
```

The derivation — services/service-com-amazonaws-interconnect-interconnect/src/state.rs:2442-2446 (the claim, and the code under it):
```
/// single id can name both. Well inside the `@length(min: 1, max: 64)` the model gives
/// `EnvironmentId` for every Region id AWS publishes.
fn environment_id_in(partner: &str, region: &str) -> String {
    format!("mce-aws-{partner}-{}", region_facility_code(region))
}
```
and the fallback that puts the raw Region text into it — state.rs:2421-2428:
```
/// The facility code of `region`, or the Region id itself when the table names no code
/// for it.
fn region_facility_code(region: &str) -> &str {
    REGION_FACILITY_CODES
        .iter()
        .find(|(named, _)| *named == region)
        .map_or(region, |(_, code)| *code)
}
```
where `MULTICLOUD_PARTNER = "gcp"` (state.rs:2451) and the catalog keys the entry by that id — state.rs:2519:
```
        environment_id: environment_id_in(MULTICLOUD_PARTNER, region),
```

That the Region is caller-supplied text, not a closed set — state.rs:612-615:
```
pub fn request_region(ctx: &smithy_server_runtime::OperationContext<'_>) -> String {
    ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
}
```
reached by the publisher — src/ops/list_environments.rs:155 and :215:
```
        let region = crate::state::request_region(ctx);
...
        let matching: Vec<(String, Environment)> = crate::state::environment_catalog(&region)
```
and by the per-id read — src/ops/get_environment.rs:150 and :163-166.

The rules this breaks, in the crate's own words — state.rs:12-14:
```
//!   they were called in. So a `GetEnvironment` is byte-identical to the entry
//!   `ListEnvironments` returned for that id, and an id of another Region's catalog
//!   resolves to nothing.
```
and state.rs:2498-2502:
```
/// every entry in it belongs to that Region alone. Every operation that resolves an
/// `environmentId` resolves it here, for the Region it was called in
/// ([`environment_in_region`]), so what a Region's listing offers is exactly what a
/// create through that Region's endpoint accepts
```
The input members that then refuse the published id (OPERATIONS.md:104 `GetEnvironment` — `id` (string, len 1..64, required); OPERATIONS.md:43 `ListAttachPoints` — `environmentId` (string, len 1..64, required); OPERATIONS.md:69 `CreateConnection` — `environmentId` (string, len 1..64, required)), all boundary-validated before the handler runs.

Test coverage: the rule is stated and asserted, but only for table Regions. tests/all/region_scoped_environment_catalog.rs:54-57:
```
/// The `@length` the model gives `EnvironmentId`
/// (`smithy_query(query="shape",shape="EnvironmentId")`), which every id a Region's
/// catalog publishes has to fit.
const ENVIRONMENT_ID_LENGTH: (usize, usize) = (1, 64);
```
and :110-125 asserts both the length and "GetEnvironment reports the listed record" — over `REGIONS` (tests/all/region_scoped_environment_catalog.rs:46-52), every one of which is a Region the 29-entry table names:
```
const REGIONS: [&str; 5] = [
    DEFAULT_SIGNING_REGION,
    "eu-west-1",
    "ap-southeast-2",
    "sa-east-1",
    "me-south-1",
];
```
so the fallback branch of `region_facility_code` is pinned by no test.

## Steps to Reproduce

1. Boot the emulator and sign Interconnect requests with a credential scope whose region field is a 53-character string the facility table does not name, e.g. `Authorization: AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/interconnect/aws4_request, ...` (the region field is taken verbatim by src/state.rs:612-615).
2. Call `ListEnvironments` on that endpoint. The published `environmentId` is `mce-aws-gcp-` + that 53-character region = 65 characters, outside the `@length(min: 1, max: 64)` the model puts on the `@required` `Environment$environmentId` (state.rs:2444-2446 with the fallback at state.rs:2423-2428).
3. Send that exact id back as `GetEnvironment{id: "<published id>"}` on the same endpoint: it is refused by the boundary validator against `GetEnvironmentRequest$id`'s `@length(1..64)` with this service's `ValidationException`, although state.rs:12-14 states that a `GetEnvironment` is byte-identical to the listed entry.
4. Send it as `ListAttachPoints{environmentId: "<published id>"}` and as `CreateConnection{environmentId: "<published id>", ...}`: both are refused the same way, so no connection can ever be created through that endpoint — contradicting state.rs:2500-2502 ("what a Region's listing offers is exactly what a create through that Region's endpoint accepts").
5. Repeat step 2 with a region of 52 characters or fewer and observe the id is accepted, confirming the bound is crossed purely by the length of the uncontrolled region text.
