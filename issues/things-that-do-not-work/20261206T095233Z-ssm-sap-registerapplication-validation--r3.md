Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: b6f3f24b3eda44830c96663acc5ca7d44d0ed6b1

# The SAP_ABAP row of CONDITIONALLY_REQUIRED_MEMBERS requires nothing, so the service serves a refusal naming a SID/database-ARN requirement it never enforces

_Filed: 2026-12-06T09:52:33Z_
_Operation: RegisterApplication | Class: validation_

> _Note: this issue was identified against the code base at commit `b6f3f24b3eda44830c96663acc5ca7d44d0ed6b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate decides "which optional members a registration of a given ApplicationType must carry" in one table, `crate::state::CONDITIONALLY_REQUIRED_MEMBERS`, and `conditional_requirements_met` applies it for both write paths (`RegisterApplication` and `UpdateApplicationSettings`).

The SAP_ABAP row carries `required: &[]` while its `requirement` phrase — the phrase the refusal for that type is built around — reads "The SID and database ARN of ASCS or Application Server". So the two halves of the one row contradict each other:

* A `RegisterApplication` call of type `SAP_ABAP` that specifies NEITHER `Sid` NOR `DatabaseArn` passes `conditional_requirements_met` (an empty `required` list makes `rule.required.iter().copied().all(carried)` vacuously true) and is stored, settling to `ACTIVATED` with no SID, no HANA component, and no database.
* The SAME service, for the SAME type, serves the sentence "The SID and database ARN of ASCS or Application Server must be specified for SAP applications with type SAP_ABAP." whenever the row's `excluded` half trips (an ABAP registration — or settings update — carrying `Credentials`).

A client therefore reads a diagnostic stating that SID and database ARN must be specified for SAP_ABAP from an emulator that accepts an SAP_ABAP registration specifying neither. The `required` half of the row is the place the crate already has for that rule: `ConditionalMember::Sid` exists and is enforced for the HANA row, so the SID half is expressible with the machinery that is already there (the `carried` closure is handed `sid`, `sap_instance_number` and `credentials`, and `ConditionalMember` has no `DatabaseArn` variant at all, so the database-ARN half the sentence also names cannot even be expressed today).

The refusal wording and the enforcement must agree: either the row enforces what its own sentence names, or the sentence stops naming requirements the service does not have.

## Evidence

The row, with its two contradicting halves — services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:3748-3753:

```rust
    TypeMemberRule {
        application_type: ABAP_APPLICATION_TYPE,
        required: &[],
        excluded: &[ConditionalMember::Credentials],
        requirement: "The SID and database ARN of ASCS or Application Server",
    },
```

What the `requirement` field is documented to be — state.rs:3714-3719:

```
    /// How the service states what a registration of this type has to specify — the
    /// phrase its refusal is built around ([`conditional_requirement_message`]), in SAP's
    /// own vocabulary rather than in wire member names. It names what the type requires,
    /// so it answers both a registration that left one of those out and one that
    /// described the application as another type instead.
```

What an empty `required` means — state.rs:3706-3709:

```
    /// The members a registration of this type must CARRY. Empty when it requires
    /// nothing beyond the modelled members, so such a registration is accepted on those
    /// alone.
```

The sentence the service actually serves — state.rs:3823-3828:

```rust
pub fn conditional_requirement_message(application_type: &str) -> String {
    let requirement = type_member_rule(application_type).map_or("", |rule| rule.requirement);
    format!(
        "{requirement} must be specified for SAP applications with type {application_type}."
    )
}
```

Why an empty `required` accepts anything — state.rs:3802-3812:

```rust
    let carried = |member: ConditionalMember| match member {
        ConditionalMember::Sid => sid.is_some(),
        ConditionalMember::SapInstanceNumber => sap_instance_number.is_some(),
        ConditionalMember::Credentials => !credentials.is_empty(),
    };
    if rule.required.iter().copied().all(carried)
        && !rule.excluded.iter().copied().any(carried)
    {
        return Ok(());
    }
```

The table's own prose says an ABAP registration names its database by ARN — state.rs:3730-3732:

```
/// An SAP_ABAP application is NOT its database: the SAP HANA database it runs on belongs
/// to the HANA application that manages it, so an ABAP registration names that database by
/// its ARN (`RegisterApplication$DatabaseArn`) and never by credentials of its own.
```

The handler that applies it — services/service-com-amazonaws-ssmsap-ssmsap/src/ops/register_application.rs:247-253:

```rust
        crate::state::conditional_requirements_met(
            &input.application_type,
            input.sid.as_deref(),
            input.sap_instance_number.as_deref(),
            input.credentials.as_deref().unwrap_or_default(),
        )
        .map_err(RegisterApplicationErrorModeled::ValidationException)?;
```

No `DatabaseArn` variant exists for the rule to name — state.rs:3659-3668 (`pub enum ConditionalMember { Sid, SapInstanceNumber, Credentials }`).

Test coverage, which is table-driven and therefore generates NO case for SAP_ABAP: tests/all/register_application_conditional_requirements.rs:60-71 builds the omission cases from `conditionally_required_members(app_type)` (`for mask in 0..((1u32 << required.len()) - 1)` — an empty `required` yields an empty range), and :105-111 asserts the refusal names `member.label()` for each REQUIRED member only. tests/all/application_lifecycle.rs:392-401 builds every registration body from the same table (`for member in conditionally_required_members(app_type)`), so an SAP_ABAP body carries no `Sid` today and would carry one as soon as the row names it.

## Steps to Reproduce

1. POST /register-application with {"ApplicationId": "abap-1", "ApplicationType": "SAP_ABAP", "Instances": ["i-0123456789abcdef0"]} — neither `Sid` nor `DatabaseArn` is sent.
2. Observe HTTP 200: the registration is accepted and stored, and a later GetApplication reports it (settling to ACTIVATED) with no SID, no components and no databases.
3. POST /register-application with {"ApplicationId": "abap-2", "ApplicationType": "SAP_ABAP", "Instances": ["i-0123456789abcdef0"], "Credentials": [{"DatabaseName": "HDB", "CredentialType": "ADMIN", "SecretId": "sap/hdb/admin"}]}.
4. Observe HTTP 400 ValidationException carrying "The SID and database ARN of ASCS or Application Server must be specified for SAP applications with type SAP_ABAP." — the same service that just accepted a SAP_ABAP registration specifying neither.
