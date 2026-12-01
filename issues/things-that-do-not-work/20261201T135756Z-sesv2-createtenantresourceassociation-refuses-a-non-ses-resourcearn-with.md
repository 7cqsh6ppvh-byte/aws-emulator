Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sesv2.create-tenant-resource-association-unsupported-resource-type-blocked
Issue-Shape-Id: com.amazonaws.sesv2#SimpleEmailService_v2
Issue-Key: sesv2.create-tenant-resource-association-unsupported-resource-type-blocked|run#10|AssertionError|assert err == expected, f"expected {expected!r}, got {err!r}"
Issue-Commit: 018e003d652017986d0cb289c60a0ab4e5ad2628

# sesv2: CreateTenantResourceAssociation refuses a non-SES ResourceArn with an emulator-authored BadRequestException message instead of AWS's "Provided ARN is not in SES resource ARN format"

> _Note: this issue was identified against the code base at commit `018e003d652017986d0cb289c60a0ab4e5ad2628`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateTenantResourceAssociation

## Description
One net-new cause.

Cause 1 of 1: the BadRequestException message for a ResourceArn that is not an SES resource ARN is emulator-authored text, not AWS's wording.

AWS: Smithy (services/service-com-amazonaws-sesv2-simpleemailservice-v2/smithy-model/com-amazonaws-sesv2-simpleemailservice-v2.json) models CreateTenantResourceAssociation with required members TenantName (TenantName, @length min 1) and ResourceArn (AmazonResourceName, @length min 1), and binds errors AlreadyExistsException (400), BadRequestException (400, "The input you provided is invalid"), NotFoundException (404) and TooManyRequestsException (429); the operation documents that "Resources can be email identities, configuration sets, or email templates". The model does not state the message text, so this is recorded behavior only: real SES refuses an ARN whose service/resource portion is not an SES resource ARN with HTTP 400, error code BadRequestException and the message `Provided ARN is not in SES resource ARN format`. That message is entirely FIXED text — it interpolates nothing from the request (no ARN, no tenant name, no resource type), which is why the recorded ARN value (an arn:aws:sns:<region>:<account>:<topic> built per run) never appears in it.

Emulator: for the same request the emulator answers the correct status (400) and the correct code (BadRequestException), but with the message `Provided resource identifier is not an SES resource`. The text comes from the shared constant `crate::state::UNSUPPORTED_RESOURCE_ARN`, returned when `crate::state::tenant_resource_not_found(&resource_arn)` yields None. The surrounding behavior is right: the tenant's resource list is unchanged after the refusal and a configuration-set ARN still associates and lists, so only the message diverges.

Why: the code and status are the only machine-readable parts, but clients and test suites that assert on the SES-worded message (or surface it to operators/logs) see a message SES never emits. Anything matching `Provided ARN is not in SES resource ARN format` — regression assertions, error-classification rules, support runbooks — fails or mis-routes against the emulator while the call is otherwise correctly refused.

Fix: the shared message constant used by this operation's validation — `crate::state::UNSUPPORTED_RESOURCE_ARN` — must carry AWS's fixed text `Provided ARN is not in SES resource ARN format`. Because the constant is shared, check the sibling tenant-resource path (DeleteTenantResourceAssociation) that takes the same read, so both surfaces report the unsupported-ARN class with AWS's wording rather than only this one being patched.

Traces: sesv2.create-tenant-resource-association-unsupported-resource-type-blocked.

## Evidence
Check sesv2.create-tenant-resource-association-unsupported-resource-type-blocked, assertion in check_sesv2_create_tenant_resource_association_unsupported_resource_type_blocked.py line 32:

  AssertionError: expected ('BadRequestException', 'Provided ARN is not in SES resource ARN format'), got ('BadRequestException', 'Provided resource identifier is not an SES resource')

Expected (real AWS): HTTP 400, Error.Code = BadRequestException, Error.Message = "Provided ARN is not in SES resource ARN format" (fixed text, no request-derived parts).
Actual (emulator):   HTTP 400, Error.Code = BadRequestException, Error.Message = "Provided resource identifier is not an SES resource".

Source of the emulator text: services/service-com-amazonaws-sesv2-simpleemailservice-v2/src/ops/create_tenant_resource_association.rs:177-185 returns BadRequestException with message `crate::state::UNSUPPORTED_RESOURCE_ARN` when `crate::state::tenant_resource_not_found(&resource_arn)` returns None.

The rest of the check's expectations hold: ListTenantResources after the refusal does not contain the rejected ARN, and the positive control (a configuration-set ARN) associates and appears in ListTenantResources.

## Steps to Reproduce
1. sts:GetCallerIdentity to obtain the account id.
2. sesv2:CreateTenant with a fresh TenantName (e.g. TenantName="sim2real-tenant-<unique>", Tags=[{Key:env,Value:test}]).
3. sesv2:CreateTenantResourceAssociation with that TenantName and a ResourceArn of a non-SES resource type, e.g. ResourceArn="arn:aws:sns:<region>:<account-id>:<topic-name>".
4. Observe the ClientError: the code is BadRequestException (correct) but Error.Message is "Provided resource identifier is not an SES resource" instead of AWS's "Provided ARN is not in SES resource ARN format".
5. (Controls that already pass) sesv2:ListTenantResources(TenantName=...) does not list the SNS ARN; sesv2:CreateConfigurationSet then CreateTenantResourceAssociation with "arn:aws:ses:<region>:<account-id>:configuration-set/<name>" succeeds and the ARN appears in ListTenantResources.
