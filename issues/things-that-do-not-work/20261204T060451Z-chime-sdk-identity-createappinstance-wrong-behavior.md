Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: af5c4019c8d551bee573040e69e459fa0285a2ee

# The minted AppInstanceArn interpolates the SigV4 credential-scope region raw, so it can break ChimeArn's own pattern and make the instance's children unparseable to this crate

_Filed: 2026-12-04T06:04:51Z_
_Operation: CreateAppInstance | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `af5c4019c8d551bee573040e69e459fa0285a2ee`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateAppInstance` mints the `AppInstanceArn` by interpolating the Region read straight out of the request's SigV4 credential scope, with no check that the value is a Region LABEL. The crate ALREADY holds the very same value to that grammar on its other path — `RegisterAppInstanceUserEndpoint` passes `request_region`'s output through `::service_common::arn::region_label` before using it — and `region_label`'s own doc says that grammar "is the one every model's ARN pattern states for the field". Skipping it on the minting path has two consequences inside this crate:

1. The ARN handed back (and persisted) can violate the modelled `ChimeArn` pattern of the `AppInstanceArn` output member. A credential scope whose region field is e.g. `US-EAST-1` mints `arn:aws:chime:US-EAST-1:000000000000:app-instance/<uuid>`, whose fourth field is not `[a-z0-9-\.]{0,63}`.

2. A region field containing a `:` SHIFTS every subsequent ARN field, and this crate parses an ARN by colon position. `identity_kind` and `names_identity_resource` both read the resource field as `arn.splitn(6, ':').nth(5)`, so for an instance minted under region `us-east-1:x` the resource field reads as `000000000000:app-instance/<uuid>…` and the instance's own children stop being recognised as identities of this service. From that one mis-parse:
   * `CreateAppInstanceAdmin` refuses to promote an `AppInstanceUser` the same emulator just created under that instance, answering `BadRequestException` "… is not an AppInstanceUser or AppInstanceBot of AppInstance …" for an ARN that IS one.
   * `taggable()` asks `names_identity_resource(arn).then(|| self.resource_exists(arn))`, which is now `None` — i.e. "another member's resource, taken at its word" — so a tagging call naming a user ARN under that instance that NEVER existed is SERVED (200/204) instead of refused with the `NotFound` BadRequest the crate's one tagging rule states for an absent resource of this service. An error is turned into a success.

The defect is the unchecked interpolation on the minting path, not the Region's value: every ARN this service mints for an instance (and therefore every user/bot ARN derived from it) is built from it.

## Evidence

Model — the output member this handler fills is pattern-constrained, Region field included:
`services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/OPERATIONS.md:30`
> - **Output:** `AppInstanceArn` (string, len 5..1600, pattern ^arn:[a-z0-9-\.]{1,63}:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:[^/].{0,1023}$)

The unchecked read — `src/state.rs:956-960`:
```rust
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}
```
and it goes straight into the ARN — `src/state.rs:966-969`:
```rust
pub fn new_app_instance_arn(region: &str) -> String {
    let resource = format!("app-instance/{}", new_uuid_v4());
    ::engine::emulator_arn(ARN_SERVICE, region, &resource)
}
```
called from `src/ops/create_app_instance.rs:243`:
```rust
let arn = crate::state::new_app_instance_arn(&crate::state::request_region(ctx.parts()));
```
(`vendor/server/src/lib.rs:170-172` — `format!("arn:aws:{service}:{region}:{EMULATOR_ACCOUNT_ID}:{resource}")`, so the region lands in the fourth field verbatim.)

The helper the crate ALREADY applies to this same value on its other path — `src/state/pinpoint_application.rs:74-77`:
```rust
let addressed = ::service_common::arn::region_of(resource_arn, MOBILETARGETING)
    .or_else(|| ::service_common::arn::region_label(region))
    .unwrap_or(super::DEFAULT_REGION);
```
whose doc states the grammar is the ARN pattern's own — `services/common/src/arn.rs:262-264`:
> The grammar is the one every model's ARN pattern states for the field — non-empty, at most [`MAX_REGION_LENGTH`] characters, composed only of `[a-z0-9-]` — so this is also what [`region_of`] holds an ARN's Region field to.

Why a `:` in that field breaks this crate's own parsers — `src/state.rs:909-913`:
```rust
pub fn identity_kind(arn: &str) -> Option<IdentityKind> {
    let resource = arn.splitn(6, ':').nth(5)?;
    let tokens: Vec<&str> = resource.split('/').collect();
    match tokens.as_slice() {
        ["app-instance", id, child, child_id] if !id.is_empty() && !child_id.is_empty() => {
```
and `src/state.rs:866-867`:
```rust
pub fn names_identity_resource(arn: &str) -> bool {
    let Some(resource) = arn.splitn(6, ':').nth(5) else {
```

The two paths that then mis-answer — `src/ops/create_app_instance_admin.rs:209-227` refuses when `identity_kind(...)`/`names_identity_of(...)` say no, and `src/state.rs:684-689`:
```rust
pub fn taggable(&self, arn: &str) -> bool {
    ::service_common::chime_tags::addresses_taggable_resource(
        arn,
        names_identity_resource(arn).then(|| self.resource_exists(arn)),
    )
}
```
with `services/common/src/chime_tags.rs:345-348`:
```rust
pub fn addresses_taggable_resource(resource_arn: &str, own_resource_exists: Option<bool>) -> bool {
    crate::arn::is_resource_arn_of(resource_arn, CHIME_ARN_NAMESPACE)
        && own_resource_exists.unwrap_or(true)
}
```
— `own_resource_exists` is `None`, so the absent user ARN is admitted.

Test coverage: the only test of the minting path uses well-formed labels only — `tests/all/app_instance_lifecycle.rs:1744-1747`:
```rust
async fn a_minted_arn_carries_the_signed_region() {
    // Rows span regions in different partitions' naming forms; …
    for region in ["us-east-1", "eu-west-1", "ap-southeast-2"] {
```
so no test pins the behaviour for a region outside the label grammar.

## Steps to Reproduce

1. Send `POST /app-instances` (CreateAppInstance) with an `Authorization` header whose credential scope carries a region field of `us-east-1:x`, i.e. `AWS4-HMAC-SHA256 Credential=AKID/20230101/us-east-1:x/chime/aws4_request, …`.
2. Observe 201 with `AppInstanceArn` = `arn:aws:chime:us-east-1:x:000000000000:app-instance/<uuid>` — the credential-scope region interpolated raw.
3. `POST /app-instance-users` with that `AppInstanceArn` and `AppInstanceUserId=u1` → 201, `AppInstanceUserArn` = `<instance-arn>/user/u1`.
4. `POST /app-instances/<instance-arn>/admins` with `AppInstanceAdminArn` = that user ARN → 400 BadRequestException "AppInstanceAdminArn … is not an AppInstanceUser or AppInstanceBot of AppInstance …", although the user exists and is a child of that instance.
5. `GET /tags?arn=<instance-arn>/user/never-created` (ListTagsForResource) → 200 with an empty `Tags` list instead of the 400 BadRequestException/`NotFound` the same call earns for an absent user under an instance minted in `us-east-1`; `POST /tags?operation=tag-resource` on that same non-existent ARN likewise answers 204 and stores tags.
6. Repeat step 1 with region field `US-EAST-1` and observe the returned `AppInstanceArn` whose fourth field is not `[a-z0-9-\.]{0,63}`, breaking the modelled `ChimeArn` pattern of the output member.
