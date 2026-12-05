Issue-Severity: HIGH
Issue-Gap-Class: wrong-behavior
Issue-Commit: 86769d610bef8860bce09ff59ebac77a3cc039d2

# BatchCreateCertificateAuthorityReplica authorizes acm-pca:BatchCreateCertificateAuthorityReplica instead of the documented acm-pca:CreateCertificateAuthorityReplica

_Filed: 2026-12-05T04:47:20Z_
_Operation: BatchCreateCertificateAuthorityReplica | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `86769d610bef8860bce09ff59ebac77a3cc039d2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model states explicitly which IAM action this operation is checked against, and names an action OTHER than the operation's own name: `acm-pca:CreateCertificateAuthorityReplica`, checked once per replica, with the whole request denied if any replica is denied. The handler instead composes the action from `Self::NAME`, so the gate evaluates `acm-pca:BatchCreateCertificateAuthorityReplica`.

Consequences, in both directions:
* a principal holding exactly the documented grant (`acm-pca:CreateCertificateAuthorityReplica` on the primary CA) is REFUSED by the emulator, because no statement allows the action the gate asks about;
* a principal holding only `acm-pca:BatchCreateCertificateAuthorityReplica` is ALLOWED to create replicas.

The per-Region part of the documented rule is unimplemented too: the documentation also requires `acm-pca:CreateCertificateAuthority` in each replica Region (and `acm-pca:TagCertificateAuthority` there when the entry carries tags), and the handler takes exactly one authorization decision for the whole batch, never one per replica entry. The crate already knows how to gate a second, differently named documented action: `IssueCertificate` takes an extra `authorize(... READ_CERTIFICATE_ACTION ...)` decision precisely because the model documents `acm-pca:GetCertificate` as required for `ReturnValues=CERTIFICATE`.

## Evidence

Smithy (`smithy_query(query="doc", shape="BatchCreateCertificateAuthorityReplica")`), also copied verbatim into the handler's own module doc at services/service-com-amazonaws-acmpca-acmprivateca/src/ops/batch_create_certificate_authority_replica.rs:50-57:

  "To use this operation, you must have the acm-pca:CreateCertificateAuthorityReplica permission on the primary CA, and the acm-pca:CreateCertificateAuthority permission in each replica Region. If you tag the replicas, you must also have the acm-pca:TagCertificateAuthority permission in each replica Region. Amazon Web Services Private CA checks acm-pca:CreateCertificateAuthorityReplica once for each replica. If any replica is denied, the whole request is denied and Amazon Web Services Private CA creates no replicas."

The code under that doc (batch_create_certificate_authority_replica.rs:165-172):

        // IAM decides before this service acts: the action is `acm-pca:<OperationName>` on
        // the private CA the request names ([`crate::state::authorization`]).
        crate::state::authorization::authorize(
            &*self.engine,
            ctx,
            Self::NAME,
            &input.certificate_authority_arn,
        )?;

with `const NAME: &'static str = "BatchCreateCertificateAuthorityReplica";` (same file, line 155) and the action composed as `format!("{ACTION_PREFIX}:{operation}")` in src/state/authorization.rs:155.

The crate's own precedent for gating a documented, differently named action — src/ops/issue_certificate.rs:306-310 and 254-261:

    /// The operation whose permission reading the issued certificate back takes: "to use
    /// CERTIFICATE, you must have the acm-pca:GetCertificate permission on the private CA"
    const READ_CERTIFICATE_ACTION: &str = "GetCertificate";

Test coverage: tests/all/issuance_authorization.rs:505 `every_operation_is_judged_against_its_own_action` enumerates the operations it pins (lines 512-553) and does NOT include BatchCreateCertificateAuthorityReplica, so no test pins the current action name.

## Steps to Reproduce

1. Mount the emulator with the IAM and STS services and sign requests as an IAM role (as tests/all/issuance_authorization.rs:76 `router_with_identity` does).
2. Attach to that role the grant AWS documents for this call: {"Effect":"Allow","Action":"acm-pca:CreateCertificateAuthorityReplica","Resource":"*"} (plus acm-pca:CreateCertificateAuthority so the primary can be created).
3. Create and activate a CA, then call BatchCreateCertificateAuthorityReplica with one entry naming another Region.
4. Observe AccessDenied: the gate asked about acm-pca:BatchCreateCertificateAuthorityReplica, which no statement allows.
5. Replace the statement with {"Action":"acm-pca:BatchCreateCertificateAuthorityReplica"} and repeat: the replicas are created, although the documented permission is absent.
