Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: ee873658c32f9453bd8b2359443ee197cc002fa7

# Resolve the addressed @connections endpoint host once: addressed_at and endpoint_host read Host vs URI authority in opposite order

_Filed: 2026-11-30T17:04:37Z_
_Operation: DeleteConnection | Class: maintainability_

> _Note: this issue was identified against the code base at commit `ee873658c32f9453bd8b2359443ee197cc002fa7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate answers the same question — "which endpoint host was this request addressed at?" — in two places, with OPPOSITE precedence and different normalisation, and both answers are fed to the SAME shared endpoint authority (`service_common::execute_api_connections_endpoint`).

* `crate::state::addressed_at` reads the `Host` header FIRST and falls back to the URI authority, then trims whitespace and discards an empty value. It is what the three handlers scope connections with (`connection_at` / `connection_at_mut` / `remove_connection_at`) and what `manage_connections_authorization::addressed_stage` hands the authority's `installed_addressed_stage` reading.
* `crate::service::endpoint_host` reads the URI AUTHORITY first and falls back to the `Host` header, with no trimming and no empty filter. It is what `Service::override_operation` hands `connections_endpoint::addresses_nothing`, i.e. the authority's deployment reading.

So one layer can judge the stage/deployment of endpoint A while the handler scopes connections to endpoint B for the very same request (a request carrying an absolute-form target whose authority differs from its `Host` field), and an empty or space-padded `Host` is `None` to one reader and `Some("")`/untrimmed to the other. The two copies are free to drift because nothing ties them together.

The fix is to compute the addressed endpoint in ONE place and have the service seam call it (the only difference is the argument type: `http::request::Parts` vs the runtime-API `Request`, from which the same two fields are read). Every response and every existing test stays unchanged, because the whole suite builds requests with the URI authority and the `Host` header set to the same value.

## Evidence

Copy 1 — `services/service-com-amazonaws-apigatewaymanagementapi-apigatewaymanagementapi/src/state.rs:166-180`:
```
/// The ENDPOINT a request was addressed at: the authority its `Host` field names, or the one
/// an absolute-form request target carries.
...
pub fn addressed_at(parts: &::http::request::Parts) -> Option<String> {
    parts
        .headers
        .get(::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .or_else(|| parts.uri.authority().map(::http::uri::Authority::as_str))
        .map(|host| host.trim().to_string())
        .filter(|host| !host.is_empty())
}
```

Copy 2 — `services/service-com-amazonaws-apigatewaymanagementapi-apigatewaymanagementapi/src/service.rs:173-187`:
```
/// The endpoint HOST this request named: the authority of an absolute request URI, or the
/// `Host` header an origin-form request carries it in.
fn endpoint_host(req: &aws_smithy_runtime_api::http::Request) -> Option<String> {
    if let Some(authority) = req
        .uri()
        .parse::<http::Uri>()
        .ok()
        .and_then(|uri| uri.authority().map(ToString::to_string))
    {
        return Some(authority);
    }
    req.headers()
        .get(http::header::HOST.as_str())
        .map(ToString::to_string)
}
```

Both answers go to the same authority cell. `src/service.rs:425-432`:
```
        if let Some(prefix) = invoke_path_prefix(req.uri()) {
            if connections_endpoint::addresses_nothing(
                &*self.engine,
                endpoint_host(req).as_deref(),
                &prefix,
            ) {
```
`src/service/manage_connections_authorization.rs:395-401`:
```
    let prefix = super::invoke_path_prefix(&parts.uri.to_string())?;
    let host = crate::state::addressed_at(parts);
    let cell = crate::state::connections_endpoint_authority(engine)?;
    ...
    reading(engine as &dyn ::std::any::Any, host.as_deref(), &prefix)
```
and the handlers use the state copy, e.g. `src/ops/delete_connection.rs:186`: `let addressed_at = crate::state::addressed_at(ctx.parts());`.

Why no test distinguishes them (so unification is behaviour-preserving) — `tests/all/support.rs:48-49` sets both forms to the same value:
```
        .uri(format!("https://{host}{path}"))
        .header("host", host)
```
Test coverage that pins the behaviour either reader produces: `tests/all/connection_endpoint_scope.rs::a_connection_is_addressed_only_at_the_endpoint_it_was_established_at` (lines 88-153, endpoint-scoped 200/204 vs 410), `tests/all/invoke_path_routing.rs` (rows varying `host`, lines 49-118), `tests/all/manage_connections_authorization.rs` (lines 502-515, `invoke_host`), `tests/all/connection_error_envelope.rs` (lines 83-91, endpoint forms).

## Steps to Reproduce

1. Read `src/state.rs:172-180` (`addressed_at`): `Host` header first, URI authority second, trimmed and empty-filtered.
2. Read `src/service.rs:175-187` (`endpoint_host`): URI authority first, `Host` header second, untrimmed and not empty-filtered.
3. Note both values are passed to the same shared endpoint authority: `src/service.rs:426-430` passes `endpoint_host(req)` to `connections_endpoint::addresses_nothing`, while `src/service/manage_connections_authorization.rs:396-401` passes `crate::state::addressed_at(parts)` to the authority's `installed_addressed_stage` reading, and the handlers pass it to `connection_at`/`remove_connection_at`.
4. Observe that `tests/all/support.rs:48-49` always sets the URI authority and the `Host` header to the same string, so no existing test can detect the divergence; a request whose absolute-form authority differs from its `Host` field (or whose `Host` is empty/space-padded) is judged at one endpoint by the stage gate and at another by the connection scoping.
