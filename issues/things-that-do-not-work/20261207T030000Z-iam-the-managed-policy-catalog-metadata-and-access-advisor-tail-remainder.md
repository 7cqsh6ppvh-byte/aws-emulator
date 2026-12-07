Issue-Source: trace-sweep-divergence
Issue-Trace: iam-catalog-list-policies
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iam-catalog-list-policies iam-service-access-analysis-and-role-template-reports
Issue-Shape-Id: com.amazonaws.iam#AWSIdentityManagementV20100508
Issue-Key: iam|ListPolicies|2xx->2xx|$.ListPoliciesResponse.ListPoliciesResult.Policies.member[*].PolicyId
Issue-Key: iam|ListPolicies|2xx->2xx|$.ListPoliciesResponse.ListPoliciesResult.Policies.member[*].DefaultVersionId
Issue-Key: iam|ListPolicies|2xx->2xx|$.ListPoliciesResponse.ListPoliciesResult.Policies.member[*].CreateDate
Issue-Key: iam|ListPolicies|2xx->2xx|$.ListPoliciesResponse.ListPoliciesResult.Policies.member[*].UpdateDate
Issue-Key: iam|GetServiceLastAccessedDetails|2xx->2xx|$.GetServiceLastAccessedDetailsResponse.GetServiceLastAccessedDetailsResult.ServicesLastAccessed.member[*].ServiceName
Issue-Key: iam|GetServiceLastAccessedDetails|2xx->2xx|$.GetServiceLastAccessedDetailsResponse.GetServiceLastAccessedDetailsResult.ServicesLastAccessed.member[*].ServiceNamespace
Issue-Commit: 7739fecc7d7daf2f6bc6a6a679d540e774ba745f

# iam: the bundled AWS-managed-policy catalog still carries unpublished metadata for the entries no evidence in this repository names, and the Access Advisor report's tail still diverges

> _Note: this cause was identified against the code base at commit `7739fecc7d7daf2f6bc6a6a679d540e774ba745f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

> _Provenance: this is the UNFIXED remainder of `20261205T134130Z-iam-the-bundled-aws-managed-policy-and-service.md`. That report's rule is now implemented and asserted — every catalog entry carries its own id, version and two instants, an entry at `v1` reports its creation instant as its `UpdateDate`, a family's instants are per policy, and the Access Advisor report enumerates only the prefixes last-accessed data covers — and every published value that report quotes was applied, so it now sits under `issues/things-that-now-work/`. What that change could NOT close is re-filed here so it is not recorded as working. The original report carries the per-ARN `Issue-Key` enumeration (about 1140 lines of it); the keys above are the same divergences stated per member rather than per ARN, so one key stands for the whole class the remainder covers. Read the original for the per-ARN list._

## Operation
ListPolicies (also GetPolicy and GetAccountAuthorizationDetails, which project the same catalog entry), GetServiceLastAccessedDetails

## Description
Two remainders, both of them CATALOG DATA rather than logic. Neither is a refusal: every call answers 200 with its record, and the rule each catalog is read through is already the right one.

=== Remainder 1 of 2: the published metadata of the catalog entries no evidence in this repository names ===
AWS: Smithy (`com.amazonaws.iam#AWSIdentityManagementV20100508`) `ListPolicies` output `Policies` -> `policyListType` (list of `Policy`); `Policy$PolicyId` -> `idType` (@length 16..128, @pattern `^[\w]+$`), "the stable and unique string identifying the policy"; `Policy$DefaultVersionId` -> `policyVersionIdType` (@pattern `^v[1-9][0-9]*(\.[A-Za-z0-9-]*)?$`); `Policy$CreateDate` and `Policy$UpdateDate` -> `dateType`. For a policy in AWS's own namespace (`arn:aws:iam::aws:policy/...`) these four members are published, account-independent facts of the global catalog, so the same ARN always answers with the same values.

Emulator: `AWS_MANAGED_POLICIES` in `services/service-com-amazonaws-iam-awsidentitymanagementv20100508/src/state/managed_policy_catalog/published_policies.rs` carries the published values for the entries some evidence in this repository states (the predecessor's fix applied every one it quotes, and `tests/all/published_catalog_revision_data.rs`, `tests/all/published_catalog_constants.rs` and `tests/all/published_catalog_membership.rs` pin them literally). For every OTHER entry the four members still stand for the FORM AWS publishes them in, exactly as that file's own header says they do — an `ANPA` id out of the id space, a version number consistent with whether the entry has been revised, instants no later than the revision they name — rather than being that ARN's published values. So the entries a recorded page reads and no evidence here quotes still report an id, a version or an instant that is not AWS's.

Why: `PolicyId` is the stable handle clients key a managed policy by, so an id that is not AWS's never matches an inventory or an IaC state file; `DefaultVersionId` is what `GetPolicyVersion` is called with, so a wrong one sends a client to a version read that cannot succeed; and a `CreateDate`/`UpdateDate` that moves relative to AWS breaks "has this managed policy changed since I last looked".

THE ONE BLOCKER, for whoever picks this up: the values themselves. They are external reference data — AWS's published catalog for several hundred ARNs — and nothing inside this repository carries them. The predecessor report's prose quotes about fifteen values and all of them are applied; its remaining `Issue-Key` lines name the diverging MEMBER per ARN but never its expected value; `replay_issue_units` withholds recorded values for a wire step; and the corpus the keys come from is not in the checkout. Minting a plausible value for an entry is what this issue is ABOUT, so guessing is not a fix. What is needed first is the published catalog snapshot itself (one coherent snapshot, as the predecessor states), after which the work in this crate is one table edit per entry and nothing else: every reader already projects one entry through `AwsManagedPolicy::record`.

Separately, and tracked by its own reports rather than here: about 370 of the predecessor's keys are whole members the catalog does not CARRY at all (the `/aws-service-role/` and `/service-role/` ARNs a recorded page lists that `AWS_MANAGED_POLICIES` has no entry for). That is catalog MEMBERSHIP, which the predecessor scoped out and assigned to `20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md` and `20261130T145441Z-iam-managed-policy-attach-and-detach-answer-404.md`.

Traces: iam-catalog-list-policies#task#1 through #task#4.

=== Remainder 2 of 2: the Access Advisor report's tail, from member 116 on ===
AWS: Smithy `GetServiceLastAccessedDetails` output `ServicesLastAccessed` -> `ServicesLastAccessed` (list of `ServiceLastAccessed`), required; `ServiceLastAccessed$ServiceNamespace` -> `serviceNamespaceType`, required, @length 1..64, @pattern `^[\w-]*$`; `$ServiceName` -> `serviceNameType`, required. Recorded behavior only for the list's membership, order and names: the report enumerates the Access Advisor service catalog ordered by `ServiceNamespace`, so entry N's namespace and its human `ServiceName` are a fixed pairing and a namespace's POSITION is decided by the catalog's contents.

Emulator: `PUBLISHED_SERVICES` in `src/state/reported_services.rs` now agrees with the recorded report from member 0 through member 115 — the predecessor's fix marked the covered subset correctly over that range (`aws-marketplace`, `b2bi`, `ds-data`, `ebs`, `ec2-instance-connect` and `eks-auth` are reported as prefixes last-accessed data covers no entry for) and corrected two display names. From member 116 on the list still diverges: the first wrong position carries a namespace the recorded report does not hold there, which shifts every later entry, and the cluster's key set runs to member 199.

Why: the report is consumed positionally and by namespace. A client pages it and looks a namespace up to decide whether a permission was ever exercised before pruning it, so a list whose membership differs from AWS's makes a reported namespace look absent and reports namespaces AWS does not.

THE ONE BLOCKER, for whoever picks this up: the same shape of missing evidence. The replay reports WHICH position differs but never what the recording holds there, so the subset can only be found by elimination, and at member 116 the candidates run out: the predecessor tried marking the two EMR deployment prefixes (`emr-containers`, `emr-serverless`) uncovered and adding the four AWS Elemental prefixes (`elemental-activations`, `elemental-appliances-software`, `elemental-support-cases`, `elemental-support-content`), and none of them is what the report carries at that position — every one of those attempts was reverted, so only evidence-backed rows are in the catalog today. What is needed is the namespace set and the names the Access Advisor report actually enumerates; the projection that reads them (`last_accessed_services`) is already right.

Traces: iam-service-access-analysis-and-role-template-reports#task#4.

## Evidence
Replay of the two fixtures against the emulator built from the predecessor's fix:

Remainder 1 - ListPolicies, fixture iam-catalog-list-policies, steps task#1..task#4, verdict mismatch, expected_status 200, actual_status 200. The first divergence of the page is `$...Policies.member[Arn="arn:aws:iam::aws:policy/aws-service-role/APIGatewayServiceRolePolicy"].PolicyId`, `.DefaultVersionId` and `.UpdateDate`, and the same three or four members diverge on the other entries of the page whose published values no evidence here states. The entries the predecessor corrected no longer diverge.

Remainder 2 - GetServiceLastAccessedDetails, fixture iam-service-access-analysis-and-role-template-reports, step task#4, 200 vs 200. The first diverging position moved from member 33 to member 116 as the covered subset was corrected (33 -> 102 -> 104 -> 105 -> 110 -> 114 -> 116, one step per correction); members 0..115 now match, `member[116].ServiceNamespace` and `.ServiceName` diverge, and the shift runs to member 199.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout.
2. Replay the wire fixture corpus simparity-wire-aws-v1 (replay_wire_corpus).
3. Remainder 1: replay fixture iam-catalog-list-policies, steps task#1 (/aws-service-role/), task#2 (/job-function/), task#3 (/root-task/) and task#4 (/service-role/) — each calls ListPolicies with Scope=AWS and that PathPrefix. For an ARN whose published values this repository does not state, compare `Policy.PolicyId`, `.DefaultVersionId`, `.CreateDate` and `.UpdateDate` against the published ones.
4. Remainder 2: replay fixture iam-service-access-analysis-and-role-template-reports up to step task#4 — GenerateServiceLastAccessedDetails then GetServiceLastAccessedDetails for the job id. Walk `ServicesLastAccessed` and diff it against the report AWS serves: members 0..115 agree, member 116 onward names a different service.
5. Both close once the catalogs carry AWS's own data for the entries named above; no logic in either projection needs to change.
