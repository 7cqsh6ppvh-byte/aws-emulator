Issue-Severity: LOW
Issue-Gap-Class: validation
Issue-Commit: f09f294107dea11b128078e642ec826b9cdf1cd7

# GetDatabase's missing-identifier refusal states a rule the handler does not apply

_Filed: 2026-12-03T04:24:23Z_
_Operation: GetDatabase | Class: validation_

> _Note: this issue was identified against the code base at commit `f09f294107dea11b128078e642ec826b9cdf1cd7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states the GetDatabase reference rule in two contradictory ways, and the one a CALLER sees is the one the handler does not implement.

`src/state.rs` documents the rule as "the database's own ARN, or the application, component and database ids together", and the message the handler returns for a request that names nothing says exactly that: "Either database ARN or a combination of applicationId, componentId and databaseId must be provided".

`src/ops/get_database.rs` implements a different rule: the reference is `database_arn` OR `database_id` alone, with `ApplicationId` and `ComponentId` merely narrowing where that reference is resolved. So a request carrying only `DatabaseId` — no `ApplicationId`, no `ComponentId` — is served, even though the refusal the same operation hands out for the neighbouring case tells the caller that all three ids are required when no ARN is given.

The defect is the contradiction itself: the service's own diagnostic asserts a requirement its handler never enforces, so a client that reads the refusal and "fixes" its request is being told something untrue about this operation's input rule, and the two in-crate statements of the rule (state.rs's doc and get_database.rs's comment) cannot both be right. I do not propose which side should move: the lenient resolution is pinned by a test with a stated reason (`tests/all/get_database.rs:607-611`, "RULE: `ApplicationId` only NARROWS where a reference is resolved, so a `DatabaseId` named on its own resolves among every application of the Region"), so the fix is to make the stated rule and the emitted message agree with the rule the handler and that test actually hold.

## Evidence

Side 1 — the rule the crate documents and the sentence the service returns, `services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:4049-4059`:

    /// Every member of the operation is optional (`smithy_query(query="operation",
    /// operation="GetDatabase")`: `ApplicationId`, `ComponentId`, `DatabaseId`,
    /// `DatabaseArn`), so which of them NAME a database to read is the service's rule: the
    /// database's own ARN, or the application, component and database ids together. A
    /// request carrying neither names nothing to read, ...
    pub const MISSING_DATABASE_IDENTIFIER_MESSAGE: &str =
        "Either database ARN or a combination of applicationId, componentId and databaseId \
         must be provided";

Side 2 — the rule the handler applies, `services/service-com-amazonaws-ssmsap-ssmsap/src/ops/get_database.rs:161-168`:

        // Every member is optional in the model, but a database is identified by its own
        // ARN or by its `DatabaseId`, so a request carrying neither names nothing to read;
        // `ApplicationId` and `ComponentId` only narrow where such a reference is
        // resolved. ...
        let Some(reference) = input.database_arn.as_deref().or(input.database_id.as_deref()) else {
            return Err(GetDatabaseErrorModeled::ValidationException(
                crate::state::validation(crate::state::MISSING_DATABASE_IDENTIFIER_MESSAGE),

`database_arn.or(database_id)` admits `DatabaseId` with neither companion id, which the quoted message says is not enough.

Test coverage of the behaviour (lenient side), `services/service-com-amazonaws-ssmsap-ssmsap/tests/all/get_database.rs:607-636`:

    /// RULE: `ApplicationId` only NARROWS where a reference is resolved, so a `DatabaseId`
    /// named on its own resolves among every application of the Region ...
    async fn a_database_id_named_on_its_own_resolves_in_application_id_order() {
        ...
        let reply = get_database(&emulator, json!({"DatabaseId": database_id})).await;
        assert_eq!(reply.status, 200, ...);

No test in the suite asserts the message's stricter claim (`grep -n 'MISSING_DATABASE_IDENTIFIER\|componentId and databaseId' tests/all` → no matches), so nothing pins the two statements together.

## Steps to Reproduce

1. Register a HANA application, e.g. POST /register-application with ApplicationId "HDB-TEST", ApplicationType "HANA", Sid "HDB", SapInstanceNumber "00", one instance and one credential for database "HDB"; wait until GetApplication reports Status ACTIVATED.
2. POST /get-database with body {"ApplicationId": "HDB-TEST", "ComponentId": "HDB-HANA"} (no DatabaseId, no DatabaseArn). Observe HTTP 400 ValidationException carrying "Either database ARN or a combination of applicationId, componentId and databaseId must be provided" — the service states that all three ids are required when no ARN is given.
3. POST /get-database with body {"DatabaseId": "HDB"} — only one of the three ids the message just demanded. Observe HTTP 200 with the Database projected: the requirement the refusal stated is not one the handler applies.
4. Compare src/state.rs:4051-4052 ("the database's own ARN, or the application, component and database ids together") with src/ops/get_database.rs:161-166 ("its own ARN or by its `DatabaseId` ... `ApplicationId` and `ComponentId` only narrow"): the crate states the one rule two incompatible ways.
