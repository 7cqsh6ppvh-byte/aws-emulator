Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8ead90a3d43cc32b41af9a42efdc96779148d12d

# The minted aliasArn interpolates the unbounded credential-scope region, so it can exceed ResourceArn's own @length(max 2500)

_Filed: 2026-12-02T17:16:53Z_
_Operation: CreatePolicyStoreAlias | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8ead90a3d43cc32b41af9a42efdc96779148d12d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreatePolicyStoreAlias` is the one writer in this crate that builds an ARN carrying a region, and the region it uses is read verbatim out of the request's SigV4 `Credential=` scope. `crate::state::is_region_shaped` is the gate that is supposed to keep an arbitrary header value out of that ARN — its own doc-comment on `request_region` says so explicitly — but the gate constrains only the SHAPE of the segments (all-digit last segment, at least two preceding non-empty all-lowercase segments) and never how LONG the value is. A credential scope whose region is `aaaa…aaa-b-1` (a few thousand lowercase letters) therefore passes, is persisted as the alias's key and is spliced into `arn:aws:verifiedpermissions:{region}:000000000000:{aliasName}`.

The resulting `aliasArn` is longer than 2500 characters, which is the `@length` the model puts on the `ResourceArn` shape that every alias-ARN member of this service targets — `CreatePolicyStoreAliasOutput$aliasArn` (required), `GetPolicyStoreAliasOutput$aliasArn` (required) and `PolicyStoreAliasItem$aliasArn`. So the create answers 200 with an ARN the model says cannot exist, and because the ARN is persisted, every later `GetPolicyStoreAlias` and `ListPolicyStoreAliases` serves that same over-long ARN back, whatever region those reads are signed for. No comment, constant or test in the crate states a reason for emitting an ARN past that bound — on the contrary, `alias_arn`'s own doc-comment is written around keeping the ARN matching "[an] ARN pattern … written for the real service".

## Evidence

The crate states the rule the code then breaks.

1. The stated purpose of the gate — services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/state.rs:884-888:
```
/// The scope's region is honoured only when it has an AWS region's SHAPE
/// ([`is_region_shaped`]): it is interpolated into an ARN, so an arbitrary
/// header value must not be able to shape one. The scope itself is parsed by
/// `emulator_server::sigv4_credential_scope`, the framework's single source of
/// truth for it.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .filter(|region| is_region_shaped(region))
```

2. What the gate actually checks — state.rs:900-913 (no bound on the value's length anywhere):
```
fn is_region_shaped(value: &str) -> bool {
    let mut segments = value.split('-').rev();
    let Some(number) = segments.next() else { return false; };
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) { return false; }
    let words: Vec<&str> = segments.collect();
    words.len() >= 2
        && words.iter().all(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()))
}
```

3. The region is caller-supplied text, accepted by the framework as long as it is non-empty — vendor/server/src/lib.rs:1985-1987:
```
    if access_key_id.is_empty() || date.is_empty() || region.is_empty() || service.is_empty() {
        return None;
    }
```

4. Where it reaches the ARN — src/ops/create_policy_store_alias.rs:248:
```
            arn: crate::state::alias_arn(&region, &input.alias_name),
```
state.rs:1720-1726:
```
pub fn alias_arn(region: &str, alias_name: &str) -> String {
    debug_assert!(...);
    ::engine::emulator_arn(ARN_SERVICE, region, alias_name)
}
```
vendor/server/src/lib.rs:171:
```
    format!("arn:aws:{service}:{region}:{EMULATOR_ACCOUNT_ID}:{resource}")
```

5. The modelled bound the result breaks — `smithy_query(query="operation", operation="CreatePolicyStoreAlias")`:
```
"aliasArn": {"target": "ResourceArn", "required": true, "length": {"min": 1, "max": 2500},
             "pattern": "^arn:[^:]*:[^:]*:[^:]*:[^:]*:.*$"}
```
the same target and bound on `GetPolicyStoreAliasOutput$aliasArn`.

6. The crate itself treats ARN conformance as the point of this function — state.rs:1712-1715:
```
/// region, per `ResourceArn`'s `^arn:[^:]*:[^:]*:[^:]*:[^:]*:.*$` — is the region
/// the request was signed for ([`request_region`]). A present-but-empty region
/// segment shifts nothing on the wire but makes the ARN match no ARN pattern or
/// resource-based policy written for the real service.
```

Test coverage: `tests/all/wire_fidelity.rs:70-119` (`an_alias_arn_names_the_region_the_request_was_signed_for`) is the test that pins this ARN. Its rows are `us-east-1`, `us-west-2`, `eu-central-1`, `ap-southeast-3`, `cn-north-1`, `us-gov-west-1`, the unsigned request, and one non-AWS-shaped value `"not a region"` (which fails the all-digit last-segment check). No row carries a region whose shape passes but whose length is unreasonable, so nothing pins the behaviour described here.

## Steps to Reproduce

1. Create a policy store (CreatePolicyStore) over the wire.
2. Call CreatePolicyStoreAlias with `aliasName` = `policy-store-alias/x` and the store's id, signing the request with an Authorization header whose credential scope region is a long but shape-conforming value, e.g. `Authorization: AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/<2600 'a' characters>-b-1/verifiedpermissions/aws4_request`.
3. Observe the 200 response: `aliasArn` is `arn:aws:verifiedpermissions:<2600 a's>-b-1:000000000000:policy-store-alias/x`, about 2650 characters — longer than the 2500 `@length` max the model puts on `ResourceArn`, the shape `CreatePolicyStoreAliasOutput$aliasArn` targets.
4. Call GetPolicyStoreAlias (and ListPolicyStoreAliases) signed for that same region: the persisted over-long ARN is served back, so the violation is not confined to the create response.
