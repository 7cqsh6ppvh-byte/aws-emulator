Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 631d69fe2cfa881e91aa592faf076965f60deb32

# CreateInstance leaves the look-around @pattern of instanceName and webAppDnsDomain entirely unapplied, although this crate already calls the shared helper that applies one

_Filed: 2026-12-07T00:37:26Z_
_Operation: CreateInstance | Class: validation_

> _Note: this issue was identified against the code base at commit `631d69fe2cfa881e91aa592faf076965f60deb32`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateInstanceRequest` carries two members whose modelled `@pattern` contains a negative look-ahead: `instanceName` (`InstanceName`) and `webAppDnsDomain` (`InstanceWebAppDnsDomain`). The framework's boundary walk compiles a `@pattern` with the `regex` crate and treats one it CANNOT compile as satisfied — and that crate has no look-around — so for these two members the whole expression reaches no request: not just the leading-character rule the look-ahead states, but the character class and the repetition bounds after it. `CreateInstance` then stores whatever the request sent (`record.instance_name = input.instance_name;`, `record.web_app_dns_domain = Some(web_app_dns_domain);`) and answers 200, and every later read reports it.

This is not a missing re-check of a trait the framework enforces, and it is not a new feature: the tree has one home for exactly this gap (`service_common::unapplied_patterns`, whose own docs say "Nothing new should inline the rule again — call this module"), and THIS crate already calls its one-value entry point `modelled_pattern_admits` for the two resource-name labels it keeps off the walk (`src/service/instance_authorization.rs:156`). The two instance members are the only members of this model whose expression carries look-around, and neither goes through it.

Two consequences worth naming together:

* `instanceName` accepts a value starting with a space, `_`, `%`, `-` or `'`, and also any character the class excludes (`/`, `!`, `@`), up to the member's `@length` of 63 which IS applied;
* `webAppDnsDomain` carries NO `@length` at all — its `@pattern` is the only bound the model puts on it — so with the pattern unapplied the handler will persist a 300-character value, a value with uppercase/underscores/dots, a leading hyphen, or a trailing hyphen, and then announce it as the instance's DNS subdomain. The crate hand-implements the look-ahead rule in `is_modelled_web_app_dns_domain` and applies it ONLY to the label it mints itself, under a comment asserting the opposite of what happens to the caller's value.

`UpdateInstance` has the same gap on `instanceName` (filed separately).

## Evidence

The framework's treatment, quoted from the tree's own home for this rule — services/common/src/unapplied_patterns.rs:12-18:
```
//! The framework's constraint walk compiles a `@pattern` with the `regex` crate and treats
//! one it cannot compile as SATISFIED (`pattern_matches` in
//! `vendor/smithy-schema-server/src/constraints.rs`, read-only from here). That crate has no
//! look-around, so a member whose expression carries one is admitted whatever it holds: the
//! requirement the model states for it reaches no request, and a value AWS refuses as
//! invalid input instead travels into a handler
```
and services/common/src/unapplied_patterns.rs:44-45: "Nothing new should inline the rule again — call this module."

The two members, from the model (`smithy_query query="shape" shape="InstanceName,InstanceWebAppDnsDomain"`):
- `InstanceName`: `"pattern": "^(?![ _ʼ'%-])[a-zA-Z0-9 _ʼ'%-]{0,62}[a-zA-Z0-9]$"`, `"length": {"min": 0, "max": 63}`
- `InstanceWebAppDnsDomain`: `"pattern": "^(?![-])[a-zA-Z0-9-]{1,62}[a-zA-Z0-9]$"` — and no `length` key at all.
Both carry `(?!…)`, the construct the quoted paragraph says is never applied.

The handler stores both unchecked — services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_instance.rs:244 and :253-267:
```
        record.instance_name = input.instance_name;
...
        let web_app_dns_domain = match input.web_app_dns_domain {
            Some(named) => named,
```
and its input type is on the walk (no `skip_validation`), src/ops/types/create_instance_types.rs:14-23:
```
#[smithy_macros::smithy(shape = "com.amazonaws.supplychain#CreateInstanceRequest")]
pub struct CreateInstanceInput {
    pub instance_name: Option<String>,
...
    pub web_app_dns_domain: Option<String>,
```
so the walk runs and silently satisfies these two expressions.

The crate's own contradicting claim — src/state/instance_domains.rs:77-79:
```
/// Stated once, here, so what this service MINTS for the member and anything else that has
/// to recognise such a label cannot drift from the modelled constraint. The modelled
/// constraints already refuse a bad `webAppDnsDomain` MEMBER before a handler runs; this is
/// for the value the service generates itself, which no constraint check sees.
```
The crate already holds the helper that would close it — src/service/instance_authorization.rs:156:
```
    if !::service_common::unapplied_patterns::modelled_pattern_admits(constraint.pattern, name) {
```

Test coverage: no test sends a value outside either expression. `tests/all/constraint_refusal_wording.rs` covers only the three compilable label patterns (`UUID`, `DataIntegrationFlowName`, `DataLakeNamespaceName` — lines 65-80, 502, 1469-1479); `tests/all/instance_lifecycle.rs:415-500` and `tests/all/instance_domain_projection.rs:359-479` only ever send values both expressions admit, so nothing pins the current acceptance.

## Steps to Reproduce

1. POST /api/instance with body {"instanceName": " leading space"} — expect a 400 ValidationException naming `instanceName` and quoting the expression; observe 200 and a stored instance.
2. GET /api/instance/{instanceId} — observe the stored instanceName is the value the model's pattern refuses.
3. POST /api/instance with body {"instanceName": "bad/name!"} — observe 200: the character class after the look-ahead is unapplied too.
4. POST /api/instance with body {"webAppDnsDomain": "-bad"} — observe 200, and the leading-hyphen label echoed back in the response's `webAppDnsDomain`.
5. POST /api/instance with body {"webAppDnsDomain": "<300 'a' characters>"} — observe 200: `InstanceWebAppDnsDomain` declares no @length, so the unapplied pattern was its only bound.
6. Compare with src/service/instance_authorization.rs:156, which does run the model's expression for a label through ::service_common::unapplied_patterns::modelled_pattern_admits.
