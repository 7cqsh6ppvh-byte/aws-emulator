Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 6eab13c878ae60707112cb1f8a580b0e9909c0da

# A refusal the modelled input schema decides is answered 400 BadRequestException ahead of the identity-authorization gate, so an unauthorized caller is told its request was malformed instead of AccessDeniedException

_Filed: 2026-11-30T08:58:28Z_
_Operation: StartConfigurationSession | Class: error-response_

> _Note: this issue was identified against the code base at commit `6eab13c878ae60707112cb1f8a580b0e9909c0da`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states one ordering rule for both operations: the caller's identity-based IAM policies decide the call FIRST, ahead of the service's own reading of the request's input, so a caller granted none of this service's actions is answered 403 `AccessDeniedException` "whatever it supplied" and "only a caller past that gate is told its request was malformed (`BadRequestException`, 400)".

The gate is implemented as the first statement of each handler's `handle` body — but `handle` is the LAST step of the framework walk the crate documents (`deserialize -> validate -> handle`), and this crate's own `ModeledInputCheck` (src/service.rs) owns the step that answers a refusal the modelled schema decides. So for every refusal decided by the input schema rather than by the handler, the 400 is produced while `handle` — and therefore the gate — never runs:

* `StartConfigurationSession` with an identifier outside the modelled `@length 1..128`, or with `RequiredMinimumPollIntervalInSeconds` outside the modelled `range 15..86400`, or with an absent `@required` identifier: an unauthorized caller gets 400 `BadRequestException` carrying the validation envelope that names the member and the constraint it failed — i.e. it is told exactly what the rule says it must not be told — where the very same caller sending an ARN-shaped (but in-bounds) identifier gets 403.
* `GetLatestConfiguration` with NO `configuration_token` parameter at all: the crate itself notes this spelling "never reaches this handler, because the member is `@required`", so it is answered 400 with the service's own "ConfigurationToken must be provided…" sentence, while the present-but-blank spelling of the identical condition (`configuration_token=%20`) is answered 403 for the same caller. Two spellings of "I sent no token" — which the crate says are "answered in one wording" — land in different classes and statuses depending on whether the schema or the handler decided them.

This is the residue of the already-FIXED issue `…getlatestconfiguration-error-response--r2`, which moved the HANDLER-level blank-token refusal after the gate; the schema-decided refusals were left ahead of it. The crate already owns both halves of the fix: `identity_authorization::refusal(engine, ctx, NAME, resource)` is a crate helper that needs only `ctx`, and `ModeledInputCheck::run` (the crate's `override_operation` seam) is handed `svc`, `req` and `ctx` before it delegates to the routing table — so the path that skips the helper is the one path that could call it. A caller the gate allows still gets exactly today's 400, so the existing wire-shape tests for out-of-bound input are unaffected.

## Evidence

THE RULE, stated by this crate's own suite — tests/all/identity_authorization.rs:1181-1188:
```
/// RULE: authorization is decided at the IAM layer AHEAD of the service's own reading of the
/// request's input, so a caller whose identity-based policies do not allow the action is
/// answered `AccessDeniedException` (403) whatever it supplied — including a value the
/// handler would itself refuse as input it cannot use — and only a caller past that gate is
/// told its request was malformed (`BadRequestException`, 400). Both operations of this data
/// plane take that order
```
and by the handler under test — src/ops/start_configuration_session.rs:18-23:
```
//! Whether the CALLER may open a session at all is decided first, against its own
//! identity-based IAM policies ([`crate::state::identity_authorization`]): AWS decides
//! authorization ahead of the service's reading of the request, so a caller granted none
//! of this service's actions is refused `AccessDeniedException` rather than told anything
//! about the identifiers it named
```

THE SUITE ADMITS THE GAP — tests/all/identity_authorization.rs:1124-1128 (why the precedence row uses an in-bounds value):
```
/// An identifier written as an Amazon Resource Name — neither an id nor a name, so it is a
/// request `StartConfigurationSession`'s own handler refuses for its form: the sibling
/// operation's equivalent of a blank token, and well inside the member's modelled 1..128
/// length so nothing refuses it before the handler runs.
const ARN_SHAPED_IDENTIFIER: &str = "arn:aws:appconfig:us-east-1:000000000000:application/other";
```
("so nothing refuses it before the handler runs" — i.e. a value OUTSIDE the bound IS refused before the handler, and therefore before the gate). The rows it does exercise are only present-but-blank token spellings — tests/all/identity_authorization.rs:1110-1116:
```
const BLANK_TOKENS: &[(&str, &str)] = &[
    ("a single space", "%20"),
    ("a tab", "%09"),
```

WHY THE GATE CANNOT RUN FOR THOSE INPUTS — src/ops/start_configuration_session.rs:28-30 (the walk order) :
```
//! `StartConfigurationSession::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
```
with the gate living inside `handle` — src/ops/start_configuration_session.rs:271-289:
```
        let addressed = crate::state::identity_authorization::configuration_addressed(
...
            return Err(crate::scaffolded::Scaffolded::access_denied(denial));
```
and the handler's own statement that the constraints are decided by the schema walk and by `crate::service`'s precheck — src/ops/start_configuration_session.rs:311-316:
```
        // Every modelled constraint (the three required identifiers, their 1..128
        // lengths, and `RequiredMinimumPollIntervalInSeconds`'s 15..86400 range) is
        // refused before the session is minted — the schema walk for a value outside a
        // bound, `crate::service`'s own precheck for an absent required member — and
        // both are worded as the modelled `BadRequestException`
```

THE CRATE-OWNED PATH THAT ANSWERS THEM, WITH NO GATE — src/service.rs:200-213:
```
            // A request the framework SERVED is answered as it answered it. Only a
            // refusal is looked at, and then only to state it in the modelled error
            // shape.
            if answered.status().is_success() {
                return answered;
            }
...
                let violations =
                    service_common::validation::refusing_violations::<O>(protocol, req);
                refusal_message(&violations).map(|message| {
                    let error = crate::ops::types::BadRequestException {
                        message: Some(message),
```
and src/service.rs:360-368, which enumerates exactly the inputs this path refuses:
```
        // Both operations model `BadRequestException` (HTTP 400) as the answer to
        // input that "fails to satisfy the constraints specified by the service",
        // and that is exactly what the framework refused here — an absent required
        // identifier, an identifier outside 1..128, or a
        // `RequiredMinimumPollIntervalInSeconds` outside 15..86400.
```

THE SIBLING LEG, SAME CAUSE — src/ops/get_latest_configuration.rs:197-201:
```
/// Read by [`crate::service`] too, for the request that omits the parameter altogether —
/// which never reaches this handler, because the member is `@required` — so both ways of
/// supplying no token are answered in one wording.
pub(crate) const CONFIGURATION_TOKEN_REQUIRED_MESSAGE: &str = "ConfigurationToken must be provided. \
```
(answered "in one wording", but in two classes once the caller is unauthorized: 400 for the omitted parameter, 403 for `%20`).

TEST COVERAGE: the schema-decided length refusal is pinned only under the harness's allowed ambient caller — tests/all/identifier_form_refusals.rs:398-401 and :439-449:
```
/// An identifier past `Identifier`'s modelled `@length` 1..128 upper bound.
const TOO_LONG: &str = "aaaa…";
...
        WireCase {
            name: "an identifier past the modelled length bound",
            earn: Earn::Session(
                r#"{"ApplicationIdentifier":"TOO_LONG_HERE", …}"#,
            ),
            code: BAD_REQUEST_EXCEPTION,
            status: BAD_REQUEST_STATUS,
```
so no test pins the current order for an UNAUTHORIZED caller, and that row (an allowed caller) keeps its 400 under the correct order.

## Steps to Reproduce

1. Boot the emulator with AppConfigData, the AppConfig control plane, IAM and STS on one shared engine (as tests/all/identity_authorization.rs::Emulator does) and deploy a configuration into an application/environment/profile triple.
2. Create an assumed-role caller whose identity policies grant none of this service's actions (the suite's "no statement grants the action" row, tests/all/identity_authorization.rs GATE_PRECEDENCE_ROWS) and obtain its credential.
3. Signed as that caller, POST /configurationsessions with an ARN-shaped ApplicationIdentifier (in-bounds): observed 403 AccessDeniedException with IAM's denial sentence — the gate decided the call, as the rule requires.
4. Signed as the SAME caller, POST /configurationsessions with ApplicationIdentifier set to 129 'a' characters (tests/all/identifier_form_refusals.rs::TOO_LONG) and valid Environment/Profile identifiers.
5. Observed: 400 BadRequestException whose Message is the validation envelope naming ApplicationIdentifier and the 1..128 length it failed. Expected per tests/all/identity_authorization.rs:1181-1188 and src/ops/start_configuration_session.rs:18-23: 403 AccessDeniedException, the same answer the ARN-shaped identifier earns for this caller.
6. Repeat with a well-formed triple but RequiredMinimumPollIntervalInSeconds = 5 (outside the modelled 15..86400): observed 400 BadRequestException, expected 403.
7. Repeat with the body omitting ApplicationIdentifier entirely (absent @required member): observed 400 BadRequestException, expected 403.
8. Sibling leg: signed as the same caller, GET /configuration with NO configuration_token parameter: observed 400 BadRequestException "ConfigurationToken must be provided. Use the StartConfigurationSession API to obtain an InitialConfigurationToken"; then GET /configuration?configuration_token=%20 for the same caller: 403 AccessDeniedException. Two spellings of the same condition, two classes.
9. Control that must not change: make the same out-of-bound calls with the harness's default (allowed) credential — they must keep answering 400 BadRequestException exactly as tests/all/identifier_form_refusals.rs pins them.
