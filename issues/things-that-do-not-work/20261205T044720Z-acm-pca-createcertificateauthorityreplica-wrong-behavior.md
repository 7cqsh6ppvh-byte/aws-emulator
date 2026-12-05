Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 86769d610bef8860bce09ff59ebac77a3cc039d2

# CreateCertificateAuthorityReplica never evaluates the acm-pca:CreateCertificateAuthority / acm-pca:TagCertificateAuthority permissions the docs require in the replica Region

_Filed: 2026-12-05T04:47:20Z_
_Operation: CreateCertificateAuthorityReplica | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `86769d610bef8860bce09ff59ebac77a3cc039d2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The operation's documentation states that, in addition to being allowed to call this operation, the caller must hold `acm-pca:CreateCertificateAuthority` in the replica Region, and `acm-pca:TagCertificateAuthority` there when the request tags the replica — because the service creates the replica in that Region with the caller's credentials. The handler takes exactly one authorization decision (`acm-pca:CreateCertificateAuthorityReplica` on the primary CA) and then registers a brand-new private CA record under the replica ARN, with the request's tags attached, without ever asking IAM about those two actions.

So a principal allowed only to replicate can create a CA (and tag it) in another Region through this call, which the documented permission model refuses. The crate already has the machinery: `authorize`/`authorize_with` take an arbitrary action name and resource, `crate::state::replica_arn` computes the replica's ARN, and `IssueCertificate` already takes a second authorization decision for a documented extra permission (`acm-pca:GetCertificate`).

## Evidence

Smithy (`smithy_query(query="doc", shape="CreateCertificateAuthorityReplica")`), copied into the handler's own module doc at services/service-com-amazonaws-acmpca-acmprivateca/src/ops/create_certificate_authority_replica.rs:47-51:

  "Amazon Web Services Private CA creates the replica in its Region with your credentials. To use this operation, you must also have the acm-pca:CreateCertificateAuthority permission in the replica Region, and the acm-pca:TagCertificateAuthority permission there if you tag the replica."

The handler's single decision (create_certificate_authority_replica.rs:177-184):

        crate::state::authorization::authorize(
            &*self.engine,
            ctx,
            Self::NAME,
            &input.certificate_authority_arn,
        )?;

and what it then does unconditionally (same file, 223-232): builds `crate::state::ReplicaRequest { primary_arn, region: input.replica_region, tags: input.tags.unwrap_or_default(), token }` and calls `crate::state::create_replica`, which inserts a full CA record under the replica ARN (src/state/multi_region.rs:295 `state.certificate_authorities.insert(arn.clone(), record);`) carrying those tags (multi_region.rs:382-403 `replica_record(..., tags, ...)`).

The crate's pattern for a documented second permission — src/ops/issue_certificate.rs:254-261 and 306-310:

        if returns_certificate {
            crate::state::authorization::authorize(
                &*self.engine,
                ctx,
                READ_CERTIFICATE_ACTION,
                &input.certificate_authority_arn,
            )?;
        }

The replica's ARN is already derivable for such a decision: `pub fn replica_arn(primary_arn: &str, region: &str) -> Option<String>` (src/state/multi_region.rs:55).

## Steps to Reproduce

1. Mount the emulator with IAM and STS and sign as an IAM role (tests/all/issuance_authorization.rs:76 `router_with_identity`).
2. Give the role a policy allowing only {"Action":["acm-pca:CreateCertificateAuthorityReplica","acm-pca:DescribeCertificateAuthority"],"Resource":"*"} — no acm-pca:CreateCertificateAuthority, no acm-pca:TagCertificateAuthority.
3. Using an administrator credential, create and activate a CA so a replicable primary exists.
4. As the restricted role, call CreateCertificateAuthorityReplica with ReplicaRegion=eu-west-1 and Tags=[{"Key":"owner","Value":"platform"}].
5. Observe a 200 and a new CA record under the replica ARN carrying the tag, although the caller holds neither documented replica-Region permission.
