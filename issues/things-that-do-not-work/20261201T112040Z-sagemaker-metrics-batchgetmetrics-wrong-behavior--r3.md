Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f2940fd0c49c93cf10039a33b953badacca21112

# A request whose body is not a JSON object is answered with no IAM decision at all, breaking the crate's own "EVERY path takes that decision first" rule

_Filed: 2026-12-01T11:20:40Z_
_Operation: BatchGetMetrics | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f2940fd0c49c93cf10039a33b953badacca21112`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states one rule about authorization: every path that answers a request takes the IAM decision BEFORE the request is judged, and a request that addresses no resource of its own is decided against `ANY_RESOURCE` so that "every request this service serves is decided on at least one resource". Both operations' handlers honour it, and so does the envelope layer (`RefusedEnvelope`), which was built precisely so an envelope refusal cannot be worded in front of IAM.

One class of request escapes it entirely: a body that is well-formed-but-not-an-object (`[]`, `7`, `"text"`), or text that is not JSON at all. `submitted_members` answers `None` for such a body, which collapses `addressed` to `None`, which makes `refusal` -> `refuses` answer `false`, so `Service::override_operation` does NOT claim the request. It is dispatched to the generated operation, whose deserialization fails inside the codec (`read_struct` on a non-object token), and the framework renders that failure. No handler body ever runs, so `crate::service::authorization::refusal` is never called: an unauthorized caller — one whose identity-based policies allow nothing, or one an explicit `Deny` covers — is answered a refusal about ITS REQUEST instead of the `403 AccessDeniedException` every other path of this crate answers it.

The inconsistency is sharpest inside `submitted_members` itself: a request with NO BODY AT ALL is read as an empty object and therefore IS decided (against `ANY_RESOURCE`, pinned by a test row), while a body of `[]` — which states no member either — is not decided at all. The action is not unknown for such a request: `addressed` resolves the routing key and the input schema SUCCESSFULLY and only then throws the request away on the body read, so the comment claiming such a request "names no action and no resources to decide" is contradicted by the two lines above it.

Both operations are affected (`POST /BatchGetMetrics` and `PUT /BatchPutMetrics`); the get side is the simplest reproduction.

## Evidence

The rule the path breaks — `services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/service/authorization.rs:40-43`:
```
//! EVERY path of this crate that answers a request takes that decision first: each operation's
//! own handler, from the input it was handed, and the envelope layer that answers a request in
//! front of the modelled operation, from the members the body carried ([`resources_submitted`])
//! — a request no input was ever built from is one AWS decides at the IAM layer all the same.
```
and its "at least one resource" half, `src/service/authorization.rs:167-170` with the code that keeps it at `:215-218`:
```
/// A request that addresses no resource of its own — a batch carrying no item at all — is
/// judged against [`ANY_RESOURCE`], as a query carrying no reference is, so every request this
/// service serves is decided on at least one resource.
...
    if addressed.is_empty() {
        return vec![ANY_RESOURCE.to_string()];
    }
```

The path that takes no decision — `src/service/envelope.rs:455-464`:
```
fn submitted_members(req: &RtRequest) -> Option<Document> {
    let bytes = req.body().bytes().unwrap_or_default();
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Some(Document::Object(Vec::new()));
    }
    match Document::read(::std::str::from_utf8(bytes).ok()?) {
        Ok(members @ Document::Object(_)) => Some(members),
        _ => None,
    }
}
```
`None` from it discards a request whose ACTION was already resolved — `src/service/envelope.rs:387-395`:
```
fn addressed<'d>(
...
    let key = definition.protocol().routing_key(req).ok()?;
    let input = super::input_schema(key)?;
    let members = submitted_members(req)?;
    Some((key, input, members))
}
```
so the layer declines the request — `src/service/envelope.rs:369-378`:
```
/// `None` covers several outcomes deliberately: the envelope is serviceable; the body is
/// not a JSON object, so no member of it can be named (the framework's own rendering of a
/// body it cannot read stands); or the request names no operation this service serves,
/// which is the router's routing failure to answer.
fn refusal(definition: &dyn ErasedServiceDefinition, req: &RtRequest) -> Option<Refusal> {
    let (_, input, members) = addressed(definition, req)?;
```
and `Service::override_operation` therefore never claims it — `src/service.rs:162`:
```
        envelope::refuses(self.definition(), req).then_some(&self.refused_envelope as _)
```
The same hole is admitted (and asserted to be a non-problem) inside the layer that does take the decision — `src/service/envelope.rs:730-735`:
```
        // IAM first, as AWS decides it in front of the service: ... A request that named no operation of
        // this service, or carried no JSON object to read members from, names no action and no
        // resources to decide: the paths below answer it.
        if let Some((operation, _, members)) = read.as_ref() {
```
The handler path is the one that would have decided it — `src/ops/batch_get_metrics.rs:605-615` (`referenced_resources` + `authorization::refusal` + `Scaffolded::access_denied`) — and it is never reached because the codec refuses the body first (`vendor/smithy-schema-server/src/json.rs:783-791`: `Token::StartObject { .. } => {}` / `t => return Err(SerdeError::custom(format!("expected object start, got {}", ...)))`).

Test coverage: the precedence suite pins the rule only for OBJECT bodies, so a fix changes no existing assertion. `tests/all/envelope_refusal_authorization.rs:668-672` states the RULE ("the IAM decision about the caller is taken before this service judges anything about the request ... whatever this service would otherwise refuse that request's envelope with"), and every row of `rows()` (`tests/all/envelope_refusal_authorization.rs:416-561`) sends a JSON object or the empty string — including the row that proves a request stating nothing IS decided, `:523-530`:
```
        Row {
            case: "get: no body at all",
            method: "POST",
            path: "/BatchGetMetrics",
            body: String::new(),
            resource: None,
            served: NO_DETAIL,
        },
```
(`resource: None` is the `ANY_RESOURCE` decision, asserted through `assert_denied` at `:579-623`). No test anywhere sends a non-object body.

## Steps to Reproduce

1. Read src/service/authorization.rs:40-43 and :167-170 with :215-218: every path of this crate that answers a request takes the IAM decision first, and a request addressing no resource of its own is decided against ANY_RESOURCE.
2. Create a principal whose identity-based policies allow nothing (the setup of tests/all/envelope_refusal_authorization.rs:677-702, row "a role carrying no policy at all").
3. Signed with that credential, send POST /BatchGetMetrics with the body [] (a well-formed JSON array). Observed: submitted_members (src/service/envelope.rs:460-463) answers None, so refuses() is false (src/service.rs:162), the generated operation is dispatched, and vendor/smithy-schema-server/src/json.rs:783-791 refuses the body — the framework's deserialization answer, with crate::service::authorization::refusal never called.
4. Expected from the quoted rules: the 403 AccessDeniedException carrying IAM's own sentence, decided against ANY_RESOURCE for sagemaker:BatchGetMetrics, exactly as the same caller is answered for the body {} (row "get: no queries member", tests/all/envelope_refusal_authorization.rs:499-506).
5. Repeat with the bodies 7, "text" and the malformed text {"MetricQueries": — each takes the same path, and PUT /BatchPutMetrics with body [] behaves identically.
6. Confirm the inconsistency inside one function: the same caller sending NO body at all is decided (src/service/envelope.rs:457-459 reads it as an empty object), while a body of [] — which states no member either — is not decided at all.
