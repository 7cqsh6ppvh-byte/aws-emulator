Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f9a70fe4795ee9df41a5a3a6a5569ab8fd693e44

# Pinpoint existence hop interpolates the caller's application id into the URI unescaped, so the verdict is about a different id

_Filed: 2026-12-04T17:44:27Z_
_Operation: RegisterAppInstanceUserEndpoint | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f9a70fe4795ee9df41a5a3a6a5569ab8fd693e44`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`RegisterAppInstanceUserEndpoint` grounds its `ForbiddenException` refusal in whether Amazon Pinpoint ANSWERED that it holds no application under the id the request's `ResourceArn` carries. That question is asked by building a URI with the caller-supplied id pasted straight into the path: `format!("https://{host}{APPS_SPACE}/{application_id}")`. `pinpoint_application_id` hands back EVERYTHING after the `apps/` (or `apps:`) separator and filters only for emptiness, and the modelled `ChimeArn` resource field is `[^/].{0,1023}` — any characters after the first — so the id can carry `?`, `#`, `/` or a space.

The consequence is that the question asked is not the question the module says it asks:

* `…:apps/<32-hex-id>?x` — `pinpoint_application_id` reports the id as `<32-hex-id>?x`, but the hop is issued at `GET /v1/apps/<32-hex-id>` with `x` moved into the QUERY string. Pinpoint therefore resolves `<32-hex-id>`, a different application id from the one this `ResourceArn` names, and its answer is attributed to the ARN's id: a 404 `NotFoundException` for `<32-hex-id>` refuses a register whose ARN names `<32-hex-id>?x`, and a 200 for it lets a register through for an id Pinpoint was never asked about.
* `…:apps/<id>/x` vs `…:apps/<id>` — the first is asked at `/v1/apps/<id>/x`, which is not the route `GetApp` binds, so the owning service never answers `NotFoundException` and a register that the second form refuses is served. The two differ only by an unescaped separator in a value the model admits.
* An id containing a space or `#` makes `::http::Request::builder()…body()` fail, and the `let Ok(mut request) = … else { return false }` arm turns that into "not absent": no question is asked at all and nothing is refused, silently.

This crate already states the rule for caller text that lands in a URL and applies it to the OTHER value it interpolates — the Region is held to the ARN grammar's label form before it can reach the authority — and skips it for the application id that reaches the path. The id's own form reader already exists in this crate (`names_pinpoint_application_id`).

## Evidence

The module header states exactly which caller values reach the request, and that one of them is held to a form first — services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/state/pinpoint_application.rs:22-25:

  "Nothing here reads or writes this service's own store, and the only values that reach the request are the application id the `ResourceArn` carries, the Region (held to the ARN grammar's own label form before it can land in an authority) and the emulator's own credential…"

The Region is guarded (pinpoint_application.rs:74-76):

```
let addressed = ::service_common::arn::region_of(resource_arn, MOBILETARGETING)
    .or_else(|| ::service_common::arn::region_label(region))
    .unwrap_or(super::DEFAULT_REGION);
```

and the reason that guard exists is stated in services/common/src/arn.rs:260-264: "a value carrying `/`, `@`, `:`, `?` or `#` would re-point or truncate that authority, so it is reported as no Region at all".

The application id gets no such guard — pinpoint_application.rs:94-102:

```
let Ok(mut request) = ::http::Request::builder()
    .method("GET")
    .uri(format!("https://{host}{APPS_SPACE}/{application_id}"))
    …
else {
    return false;
};
```

and the id is taken verbatim from the ARN — src/state.rs:1123-1128:

```
pub(crate) fn pinpoint_application_id(resource_arn: &str) -> Option<&str> {
    if !PINPOINT_APPLICATION.admits(resource_arn) { return None; }
    ::service_common::arn::resource_id_of_type(resource_arn, "apps").filter(|id| !id.is_empty())
}
```

`resource_id_of_type` returns the whole remainder of the resource field (services/common/src/arn.rs:226-229: `let rest = resource(value)?.strip_prefix(resource_type)?; rest.strip_prefix('/').or_else(|| rest.strip_prefix(':'))`), and the model admits it: `RegisterAppInstanceUserEndpoint$ResourceArn` is `ChimeArn`, pattern `^arn:[a-z0-9-\.]{1,63}:…:[^/].{0,1023}$` (smithy_query query="operation" operation="RegisterAppInstanceUserEndpoint").

The handler makes this hop the sole ground of its refusal — src/ops/register_app_instance_user_endpoint.rs:244-259:

```
if crate::state::pinpoint_application::application_is_absent(ctx, &region, &input.resource_arn).await {
    return Err(RegisterAppInstanceUserEndpointErrorModeled::ForbiddenException(…));
}
```

Test coverage: tests/all/user_endpoint_registration.rs exercises only well-formed application ids ("an application id in uuid form", line 424) and states that the existence half is pinned in core/router/tests/all/chime_identity_endpoint_resolves_its_pinpoint_application.rs; no case puts `?`, `#`, a further `/` or a space in the `apps/` segment, so none of the three divergences above is covered.

## Steps to Reproduce

1. Mount this service beside the Amazon Pinpoint emulator (as core/router/tests/all/chime_identity_endpoint_resolves_its_pinpoint_application.rs does) and create an AppInstance and an AppInstanceUser.
2. Create a Pinpoint application and note its 32-character application id, call it <ID>.
3. POST /app-instance-users/{userArn}/endpoints with Type=APNS, a device token, a fresh ClientRequestToken and ResourceArn="arn:aws:mobiletargeting:us-east-1:<account>:apps/<ID>?x" — the hop is issued at GET /v1/apps/<ID> with `x` as the query, so Pinpoint answers about <ID> and the register is NOT refused, even though the ARN names the application id `<ID>?x`, which Pinpoint was never asked about.
4. Delete the Pinpoint application (or pick an id it does not hold) and repeat with ResourceArn="…:apps/<ABSENT-ID>" — the register is refused 403 Forbidden; now repeat with ResourceArn="…:apps/<ABSENT-ID>/x" — the hop lands on a path GetApp does not bind, so no NotFoundException comes back and the register is served instead of refused.
5. Repeat with ResourceArn="…:apps/<ABSENT-ID> y" (a space in the id) — Request::builder fails, application_is_absent answers false without asking anything, and the register is served.
