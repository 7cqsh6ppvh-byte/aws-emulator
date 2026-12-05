Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: a7c683f6f4ba74d1774c379f522983621a577107

# State the pod-identity association eligibility rule once: the two registration seams carry two copies of it

_Filed: 2026-12-01T19:25:53Z_
_Operation: AssumeRoleForPodIdentity | Class: maintainability_

> _Note: this issue was identified against the code base at commit `a7c683f6f4ba74d1774c379f522983621a577107`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The state module the `AssumeRoleForPodIdentity` handler resolves every exchange against has two registration seams, and the rule that decides whether an association entry may be recorded at all — "a `roleArn` that is an IAM role ARN, a namespace that is a Kubernetes DNS label, a service account that is a DNS subdomain" — is written out twice, once per seam, instead of being stated once and called twice.

`ComAmazonawsEksauthEksauthfrontendState::associate_pod_identity` spells the rule as three sequential refusal branches, each mapped to its own `AssociationRefusal` variant. `ComAmazonawsEksauthEksauthfrontendState::program_pod_identity_associations` spells the SAME three predicates again, this time `&&`-joined inside an iterator `filter`, and its own documentation asserts the two are the same rule ("on the same rules as the other seam"). Nothing links the two copies: a fourth condition added to one seam, or a predicate swapped in one of them, silently leaves the other seam admitting entries its twin refuses, and what the operation then reports in `podIdentityAssociation` / `assumedRoleUser` / `credentials` depends on which seam the control plane happened to drive.

This is the same pair of seams whose invariants have already drifted once (the fixed issue `20261124T153948Z-eks-auth-assumeroleforpodidentity-wrong-behavior`, filed for exactly "program_pod_identity_associations breaks the two association invariants its sibling seam states"), which is what makes the remaining duplicated rule worth collapsing.

The fix is a single private predicate (e.g. `fn association_refusal(namespace, service_account, role_arn) -> Option<AssociationRefusal>`) that `associate_pod_identity` returns as its `Err` and `program_pod_identity_associations` filters on. Every response and both pinning tests stay exactly as they are.

## Evidence

Copy 1 — `services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:281-289` (inside `associate_pod_identity`):
```
        if !is_role_arn(role_arn) {
            return Err(AssociationRefusal::RoleArn);
        }
        if !is_dns_label(namespace) {
            return Err(AssociationRefusal::Namespace);
        }
        if !is_dns_subdomain(service_account) {
            return Err(AssociationRefusal::ServiceAccount);
        }
```

Copy 2 — `services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:335-339` (inside `program_pod_identity_associations`):
```
        for association in programmed.iter().filter(|association| {
            is_role_arn(&association.role_arn)
                && is_dns_label(&association.namespace)
                && is_dns_subdomain(&association.service_account)
        }) {
```

The crate itself states the two are one rule — `services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:314-315`:
```
    /// identity or IAM role could be is skipped, on the same rules as the other seam.
```
and `state.rs:267-270` for the sibling:
```
    /// Refused with the reason the EKS control plane refuses on: an unregistered cluster,
    /// a `roleArn` that is not an IAM role ARN, or a namespace or service account name
    /// Kubernetes would not accept.
```

The three predicates both copies call are each defined once — `is_dns_label` (`state.rs:784`), `is_dns_subdomain` (`state.rs:803`), `is_role_arn` (`state.rs:811`) — so it is the RULE that is duplicated, not the helpers.

Test coverage (both copies are pinned, so a collapse is verifiable and changes no response):
- copy 1: `tests/all/assume_role_for_pod_identity.rs:714` `the_registration_seam_refuses_what_eks_refuses`, over the rows at `:751-752` ("Associations: each row is refused for the reason EKS refuses it for") asserting each `AssociationRefusal` variant;
- copy 2: `tests/all/assume_role_for_pod_identity.rs:1502` `a_programmed_cluster_holds_one_association_per_pair`, whose cases include `:1471` "an ineligible entry for a pair an eligible entry states" and `:1479` "an ineligible entry stated before the eligible one" — rows built on `("Default", "my-sa", ..)`, described at `:1416-1418` as "an entry no Kubernetes identity could be (a namespace must be a DNS label), so it is skipped rather than held".

## Steps to Reproduce

1. Open `services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs` and read `associate_pod_identity` (lines 271-299) and `program_pod_identity_associations` (lines 328-387) side by side.
2. Observe the three-predicate eligibility rule written out at lines 281-289 and again at lines 335-339, with no call from one to the other, while the second seam's doc at line 314-315 claims it skips entries "on the same rules as the other seam".
3. Simulate a drift: add a fourth condition to `associate_pod_identity` (for example refusing a `role_arn` whose account is not the emulator's) and observe that `program_pod_identity_associations` keeps recording exactly the entries the sibling now refuses, and that `AssumeRoleForPodIdentity` then vends credentials against an association the other seam would never have stored.
4. Confirm the collapse is behaviour-preserving: extract one predicate returning `Option<AssociationRefusal>`, call it from both seams, and re-run `the_registration_seam_refuses_what_eks_refuses` and `a_programmed_cluster_holds_one_association_per_pair` — both must pass unchanged.
