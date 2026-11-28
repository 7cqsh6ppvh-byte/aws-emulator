Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 983c7e0912f56c2e240b0522015edabe107fadca

# UpdateApplicationSettings applies only the REQUIRED half of the crate's per-ApplicationType member rule, so an SAP_ABAP application is given credentials of its own that RegisterApplication refuses

_Filed: 2026-11-28T18:29:19Z_
_Operation: UpdateApplicationSettings | Class: validation_

> _Note: this issue was identified against the code base at commit `983c7e0912f56c2e240b0522015edabe107fadca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states the per-`ApplicationType` member rule in ONE table, `CONDITIONALLY_REQUIRED_MEMBERS`, which has two halves: the members a registration of a type must CARRY (`required`) and the members it must NOT carry (`excluded`). For `SAP_ABAP` the excluded half is `Credentials`, and the crate gives that half its own accessor, `excluded_members()`.

`RegisterApplication` applies BOTH halves (through `conditional_requirements_met`, which reads `rule.required` and `rule.excluded`), so a registration that declares `ApplicationType: SAP_ABAP` together with `Credentials` is refused with `ValidationException`.

`UpdateApplicationSettings` applies only the REQUIRED half: its one type check asks `conditionally_required_members(&application.app_type).contains(&ConditionalMember::Credentials)` and refuses only an update that would leave a type that NEEDS credentials without them. Nothing in the handler (or in `credentials_after`, which only checks removal consistency and the per-application ceiling) asks the excluded half, and `excluded_members()` is called by nothing in `src/`.

Consequence: register an `SAP_ABAP` application (legitimately, with no credentials), let its discovery settle, then call `UpdateApplicationSettings` with `CredentialsToAddOrUpdate`. The call is accepted, the credential is persisted on the application, and because `StoredApplication::databases` derives one SAP HANA database per credential the ABAP application now owns an `ssm-sap` `database/...` resource of its own — the exact state the crate says an ABAP application cannot be in, and the exact request its sibling registration path refuses. Re-registering the same application with the same body would be refused, so one application's two write paths contradict each other about what an `SAP_ABAP` application may hold.

## Evidence

THE RULE, BOTH HALVES — services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:3425-3428:
```
    /// The members a registration of this type must NOT carry: a member that names
    /// something only another type of application has, so carrying it describes an
    /// application this type cannot be.
    pub excluded: &'static [ConditionalMember],
```
state.rs:3445-3451 (the table's own account of why):
```
/// An SAP_ABAP application is NOT its database: the SAP HANA database it runs on belongs
/// to the HANA application that manages it, so an ABAP registration names that database by
/// its ARN (`RegisterApplication$DatabaseArn`) and never by credentials of its own.
/// Credentials therefore describe a HANA registration, and one carried on an ABAP
/// registration is the registration's own account of what it is contradicting its
/// `ApplicationType`
```
state.rs:3463-3468 (the ABAP row):
```
    TypeMemberRule {
        application_type: ABAP_APPLICATION_TYPE,
        required: &[],
        excluded: &[ConditionalMember::Credentials],
        requirement: "The SID and database ARN of ASCS or Application Server",
    },
```

THE ACCESSOR NOBODY CALLS — state.rs:3485-3489:
```
/// The members a registration of `application_type` must NOT carry. Empty when the type
/// excludes none.
pub fn excluded_members(application_type: &str) -> &'static [ConditionalMember] {
    type_member_rule(application_type).map_or(&[], |rule| rule.excluded)
}
```
`grep -rn 'excluded_members' services/service-com-amazonaws-ssmsap-ssmsap/src` matches only this definition (state.rs:3487).

THE SIBLING THAT APPLIES BOTH HALVES — src/ops/register_application.rs:219-232:
```
        // Some members the model leaves optional are required by the service for some
        // application types, and some describe an application another type is
        // (`crate::state::CONDITIONALLY_REQUIRED_MEMBERS`): ... an SAP_ABAP application has no credentials of its
        // own because the SAP HANA database it runs on is named by ARN. ...
        crate::state::conditional_requirements_met(
            &input.application_type,
            input.sid.as_deref(),
            input.sap_instance_number.as_deref(),
            input.credentials.as_deref().unwrap_or_default(),
        )
        .map_err(RegisterApplicationErrorModeled::ValidationException)?;
```
and state.rs:3517-3518, where that helper reads both halves:
```
    if rule.required.iter().copied().all(carried)
        && !rule.excluded.iter().copied().any(carried)
```

THE HANDLER THAT APPLIES ONLY THE REQUIRED HALF — src/ops/update_application_settings.rs:248-262:
```
        // An application of a type that cannot be managed without credentials
        // (`crate::state::CONDITIONALLY_REQUIRED_MEMBERS`) cannot be left without them by
        // an update either: the requirement is the application's, not the registering
        // call's, so it is stated in the same words here.
        if crate::state::conditionally_required_members(&application.app_type)
            .contains(&crate::state::ConditionalMember::Credentials)
            && credentials.is_empty()
        {
```
By the comment's own reasoning ("the requirement is the application's, not the registering call's") the EXCLUSION is the application's too, yet it is never asked.

WHAT THE ACCEPTED UPDATE THEN DERIVES — state.rs:1253-1264:
```
        for credential in &self.credentials {
            let database_id = database_id_from_name(&credential.database_name);
            databases
                .entry(database_id.clone())
                .or_insert_with(|| ApplicationDatabase {
                    application_id: self.id.clone(),
                    ...
                    arn: database_arn(region, &self.id, &database_id),
```

TEST COVERAGE: the only test that pairs an SAP_ABAP application with `CredentialsToAddOrUpdate` is tests/all/settings_update_precondition.rs:220-225 (`case: "a credential for an ABAP application"`), and that whole table is about a registration that FAILED — the rows are refused with the `ConflictException` "The specified application has not been registered successfully" (tests/all/settings_update_precondition.rs:183 `const ROWS`, :235-242 `registration_of`). No test exercises `CredentialsToAddOrUpdate` against a SUCCESSFULLY registered SAP_ABAP application, so nothing pins the current acceptance. tests/all/register_application_conditional_requirements.rs covers the registration side of the same table.

## Steps to Reproduce

1. POST /register-application with {"ApplicationId":"abap-1","ApplicationType":"SAP_ABAP","Instances":["<a running EC2 instance id>"],"Sid":"ABC","DatabaseArn":"arn:aws:ssm-sap:us-east-1:<acct>:database/hdb-1/SYSTEMDB"} — accepted (an ABAP registration requires no credentials and must carry none).
2. Wait for the registration to settle (one TRANSITION_SPAN) so GetApplication reports Status ACTIVATED / DiscoveryStatus SUCCESS.
3. POST /register-application again for a fresh id with the SAME body plus {"Credentials":[{"DatabaseName":"SYSTEMDB","CredentialType":"ADMIN","SecretId":"secret-1"}]} — refused 400 ValidationException "The SID and database ARN of ASCS or Application Server must be specified for SAP applications with type SAP_ABAP." (the excluded half of the rule).
4. POST /update-application-settings with {"ApplicationId":"abap-1","CredentialsToAddOrUpdate":[{"DatabaseName":"SYSTEMDB","CredentialType":"ADMIN","SecretId":"secret-1"}]} — expected the same ValidationException the crate's rule table states for an SAP_ABAP application carrying Credentials. Actual: 200 with a Message and an OperationId.
5. Wait one TRANSITION_SPAN, then POST /list-databases with {"ApplicationId":"abap-1"} and POST /get-database with {"ApplicationId":"abap-1","DatabaseId":"SYSTEMDB"} — the ABAP application now owns a database derived from its own credential, and GetDatabase reports that credential in Database$Credentials.
