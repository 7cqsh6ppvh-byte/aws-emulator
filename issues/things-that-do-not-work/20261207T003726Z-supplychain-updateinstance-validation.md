Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 631d69fe2cfa881e91aa592faf076965f60deb32

# UpdateInstance rewrites instanceName without applying the member's look-around @pattern, which the boundary walk cannot apply

_Filed: 2026-12-07T00:37:26Z_
_Operation: UpdateInstance | Class: validation_

> _Note: this issue was identified against the code base at commit `631d69fe2cfa881e91aa592faf076965f60deb32`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateInstanceRequest$instanceName` targets `InstanceName`, whose modelled `@pattern` carries a negative look-ahead. The framework's constraint walk treats a `@pattern` it cannot compile as satisfied and the `regex` crate has no look-around, so the expression reaches no request: `UpdateInstance` replaces the stored name with whatever the request carried (`record.instance_name = Some(name);`) and reports it, for values the model's expression refuses — a name starting with a space/`_`/`%`/`-`/`'`, or one carrying a character the class excludes.

The crate is not missing a helper for this: it already calls `::service_common::unapplied_patterns::modelled_pattern_admits` for the resource-name labels it keeps off the walk (`src/service/instance_authorization.rs:156`), and that module is the tree's stated home for exactly this class of gap. Same defect as the CreateInstance half, filed separately because it is a second operation; `UpdateInstance` carries no `webAppDnsDomain` member, so `instanceName` is its only affected member.

## Evidence

The framework's treatment — services/common/src/unapplied_patterns.rs:12-18:
```
//! The framework's constraint walk compiles a `@pattern` with the `regex` crate and treats
//! one it cannot compile as SATISFIED (`pattern_matches` in
//! `vendor/smithy-schema-server/src/constraints.rs`, read-only from here). That crate has no
//! look-around, so a member whose expression carries one is admitted whatever it holds: the
//! requirement the model states for it reaches no request
```

The member — model (`smithy_query query="shape" shape="InstanceName"`): `"pattern": "^(?![ _ʼ'%-])[a-zA-Z0-9 _ʼ'%-]{0,62}[a-zA-Z0-9]$"`, i.e. an expression carrying `(?!…)`; `OPERATIONS.md:241` lists `instanceName` (string, len 0..63, pattern ^(?![ _ʼ'%-])…) on `UpdateInstance`'s input.

The handler writes it unchecked — services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/update_instance.rs:192-197:
```
        // Absent member = leave the stored value alone; present member = replace it.
        let mut changed = false;
        if let Some(name) = input.instance_name {
            changed |= record.instance_name.as_deref() != Some(name.as_str());
            record.instance_name = Some(name);
```
and its input type carries no `skip_validation`, so the walk runs and silently satisfies this expression (src/ops/types/update_instance_types.rs declares `UpdateInstanceInput` straight off the model shape).

The helper the crate already uses for an expression the walk does not apply — src/service/instance_authorization.rs:156:
```
    if !::service_common::unapplied_patterns::modelled_pattern_admits(constraint.pattern, name) {
```

Test coverage: `tests/all/instance_deletion_window.rs:377-444` and `tests/all/instance_lifecycle.rs:299-331` only ever PATCH names the expression admits (`"renamed"`, `"demo-renamed"`, `"rename-attempt"`), so no test pins the acceptance of a name outside it.

## Steps to Reproduce

1. POST /api/instance with {"instanceName": "state-gate"} and poll GET /api/instance/{instanceId} until it reports Active.
2. PATCH /api/instance/{instanceId} with {"instanceName": " leading space"} — expect a 400 ValidationException naming `instanceName`; observe 200.
3. GET /api/instance/{instanceId} — observe the stored instanceName is now a value the model's pattern refuses.
4. PATCH /api/instance/{instanceId} with {"instanceName": "bad/name!"} — observe 200, i.e. the character class after the look-ahead is unapplied as well.
