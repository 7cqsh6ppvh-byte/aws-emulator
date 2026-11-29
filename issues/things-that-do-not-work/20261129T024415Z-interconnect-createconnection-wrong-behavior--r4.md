Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 0e9e8ea6ccba9ea41472e2e4f0463f30c7282838

# The minted Connection$arn is built from the unbounded SigV4 credential-scope region, so it can violate AmazonResourceName's own @length/@pattern and become unaddressable by every ARN-addressed operation

_Filed: 2026-11-29T02:44:15Z_
_Operation: CreateConnection | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `0e9e8ea6ccba9ea41472e2e4f0463f30c7282838`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateConnection` mints the connection's `arn` from `crate::state::request_region(ctx)` — the region field of the request's SigV4 credential scope — and nothing bounds or shapes that text. The framework's parser accepts ANY non-empty region that contains no `/` (it splits the credential on `/`), so the region may be arbitrarily long and may contain a colon.

The model, however, bounds the value the handler puts in that member exactly: `Connection$arn` targets `AmazonResourceName`, is `@required`, and carries `@length(min: 59, max: 150)` plus `@pattern ^arn:aws[a-z-]*:interconnect:[^:]+:[0-9]{12}:connection/(mcc|lmcc)-[a-z0-9]{8}$`. Output members are not walked by the boundary validator, so nothing catches the violation — the handler simply answers 200 with a `@required` member outside its own declared constraints. Two concrete breakages follow, both from values the emulator serves today:

1. **A region longer than 92 characters overruns the maximum.** The minted text is `arn:aws:interconnect:` (21) + region + `:` + 12-digit account + `:` + `connection/mcc-xxxxxxxx` (23) = 58 + len(region) characters, so any signing region of 93+ characters produces an `arn` past the modelled 150.
2. **A region containing `:` destroys the ARN's field structure.** The minted text becomes e.g. `arn:aws:interconnect:us:east:000000000000:connection/mcc-1a2b3c4d`, which the member's `[^:]+` region field cannot match — and which the crate's OWN `parse_connection_arn` then fails to parse (the 4th field is `us`, the 5th is `east`, which `is_arn_account_field` rejects).

Because the crate resolves every ARN-addressed operation through that same parse, the connection it just created can no longer be addressed by its own ARN at all: `TagResource`, `UntagResource` and `ListTagsForResource` refuse it through `judge_connection_arn` as "not the ARN of an Interconnect connection" (and the boundary validator refuses it even earlier, against the input member's identical pattern/length). The resource exists, `GetConnection` returns it, and nothing can ever tag it.

It also breaks an invariant the crate states for itself. `arn_attach_point_descriptor` publishes `connection.arn` as the attach point's `identifier` precisely so that "what the listing publishes is exactly what a create may send back" — but `judge_attach_point_value`/`is_connection_arn_text` hold an incoming `AttachPoint$arn` to `ATTACH_POINT_ARN_LENGTH = (59, 150)` and to `parse_connection_arn`. So for such a connection `ListAttachPoints` offers an identifier that `CreateConnection` and `AcceptConnectionProposal` are guaranteed to refuse — the exact disagreement that helper exists to prevent.

The defect is that a server-owned, model-constrained identifier is assembled verbatim out of uncontrolled request text instead of being derived so that it always satisfies the member it travels on.

## Evidence

The model's constraint on the member the handler writes (`smithy_query(query="shape", shape="Connection")`):
```
"arn": {"target": "AmazonResourceName", "required": true, "length": {"min": 59, "max": 150},
        "pattern": "^arn:aws[a-z-]*:interconnect:[^:]+:[0-9]{12}:connection/(mcc|lmcc)-[a-z0-9]{8}$",
        "doc": "<p>An ARN of a <a>Connection</a> object.</p>"}
```

The handler minting it from the request's region — services/service-com-amazonaws-interconnect-interconnect/src/ops/create_connection.rs:419-420 and :510-516:
```
        // Every ARN this call mints carries the region the request was signed for.
        let region = crate::state::request_region(ctx);
...
        let connection = Connection {
            id: id.clone(),
            arn: ::emulator_server::emulator_arn(
                crate::state::ARN_NAMESPACE,
                &region,
                &format!("connection/{id}"),
            ),
```

Where that region comes from — src/state.rs:612-615:
```
pub fn request_region(ctx: &smithy_server_runtime::OperationContext<'_>) -> String {
    ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
}
```
and the only rule that text satisfies — vendor/server/src/lib.rs:1974-1993 (split on `/`, so a `:` passes; the sole check is non-emptiness, so the length is unbounded):
```
    let mut fields = credential.split('/');
    let (Some(access_key_id), Some(date), Some(region), Some(service), Some("aws4_request"), None) = (
...
    if access_key_id.is_empty() || date.is_empty() || region.is_empty() || service.is_empty() {
        return None;
    }
...
        region: region.to_string(),
```
and the verbatim interpolation — vendor/server/src/lib.rs:170-172:
```
pub fn emulator_arn(service: &str, region: &str, resource: &str) -> String {
    format!("arn:aws:{service}:{region}:{EMULATOR_ACCOUNT_ID}:{resource}")
}
```

The crate's OWN parse of that ARN, which a colon-bearing region defeats — src/state.rs:1377-1402:
```
pub fn parse_connection_arn(arn: &str) -> Option<ConnectionArn<'_>> {
...
    let region = fields.next().filter(|region| !region.is_empty())?;
    let account = fields.next().filter(|account| is_arn_account_field(account))?;
    if fields.next() != Some(ARN_RESOURCE_TYPE) || fields.next().is_some() || id.is_empty() {
        return None;
    }
```
(`is_arn_account_field`, src/state.rs:1349-1351, requires exactly twelve digits.)

What that makes the tag operations answer for the connection's own ARN — src/state.rs:1503-1511:
```
pub fn judge_connection_arn<E: ArnRefusal>(arn: &str, request_shape: &str) -> Result<(), E> {
    let Some(parsed) = parse_connection_arn(arn) else {
        return Err(E::invalid_arn(not_a_connection_arn_message(arn)));
    };
```
reached by all three ARN-addressed handlers (src/ops/tag_resource.rs:205, src/ops/untag_resource.rs:205, src/ops/list_tags_for_resource.rs:200).

The internal inconsistency on the attach-point side — src/state.rs:893-907 states the invariant and publishes the ARN as the identifier:
```
/// `AttachPointDescriptor$type` is "the type of this AttachPoint, which will dictate the
/// syntax of the identifier", so the ARN form ([`ATTACH_POINT_TYPE_ARN`]) carries the
/// connection's FULL ARN as its `identifier` — the value the member's own pattern spells
/// out, so what the listing publishes is exactly what a create may send back.
pub fn arn_attach_point_descriptor(connection: &Connection) -> AttachPointDescriptor {
    AttachPointDescriptor {
        r#type: ATTACH_POINT_TYPE_ARN.to_string(),
        identifier: connection.arn.clone(),
```
while the writers hold an incoming `AttachPoint$arn` to the bound that ARN can exceed — src/state.rs:771-773 and :811-817:
```
/// The `@length` the model gives `AttachPoint$arn`, whose pattern is an Interconnect
/// connection ARN: the shortest such ARN is 59 characters and the longest 150.
pub const ATTACH_POINT_ARN_LENGTH: (usize, usize) = (59, 150);
...
pub fn is_connection_arn_text(arn: &str) -> bool {
    let (min, max) = ATTACH_POINT_ARN_LENGTH;
    (min..=max).contains(&arn.chars().count())
        && parse_connection_arn(arn).is_some_and(|parsed| is_connection_id_text(parsed.id))
}
```

Test coverage: nothing exercises a signing region outside the closed set of real Region ids. The harness builds the credential scope from an arbitrary string — tests/all/emulator.rs:165: `"AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}/aws4_request, "` — but every suite passes a well-formed id (tests/all/emulator.rs:27 `DEFAULT_SIGNING_REGION: &str = "us-east-1"`; tests/all/attach_points_are_scoped_to_the_environment.rs:41 `REGIONS = [DEFAULT_SIGNING_REGION, "eu-west-1", "ap-southeast-2"]`), so no test pins the minted ARN against `AmazonResourceName`'s own length or pattern.

## Steps to Reproduce

1. Boot the emulator and sign Interconnect requests with a credential scope whose region field contains a colon: `Authorization: AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us:east/interconnect/aws4_request, ...` (accepted by vendor/server/src/lib.rs:1974-1993, which only splits on `/` and checks non-emptiness).
2. Call ListEnvironments on that endpoint and note the published `environmentId` and one of its `bandwidths.available` values.
3. Create a Direct Connect gateway for the account and call CreateConnection with that `environmentId`, that bandwidth and `attachPoint={"directConnectGateway": "<gateway id>"}`.
4. Read `connection.arn` in the 200 response: it is `arn:aws:interconnect:us:east:000000000000:connection/mcc-xxxxxxxx` — seven colon-separated fields, which `Connection$arn`'s `@pattern ^arn:aws[a-z-]*:interconnect:[^:]+:[0-9]{12}:connection/(mcc|lmcc)-[a-z0-9]{8}$` cannot match.
5. Send that exact ARN to TagResource (or UntagResource, or ListTagsForResource): the request is refused — the input member carries the same pattern, and `judge_connection_arn` (src/state.rs:1503-1511) answers `not_a_connection_arn_message` for it. The connection can never be tagged.
6. Poll GetConnection until that connection reports `available`, then call ListAttachPoints for the same `environmentId`: the page offers a descriptor whose `identifier` is that unusable ARN. Send it back as `attachPoint={"arn": "<that identifier>"}` on a second CreateConnection — it is refused, contradicting src/state.rs:895-896 ("what the listing publishes is exactly what a create may send back").
7. Repeat step 3 signing for a region of 93 or more characters (e.g. 100 `a`s): the minted `arn` is 58 + len(region) characters long, past the `@length(max: 150)` the model puts on the member.
