Issue-Source: trace-sweep-divergence
Issue-Trace: eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator eks-catalog-describe-addon-versions-eks-node-monitoring-agent-vpc-cni eks-catalog-describe-cluster-versions eks-efsfips-traj-catalog-and-schema-discovery eks-eks-catalog-read-only-discovery eks-ekscc-traj-version-and-support-mistakes eks-mbes-traj-create-addon-request-mistakes
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks|DescribeAddonVersions|2xx->2xx|$.addons[*]
Issue-Key: eks|DescribeClusterVersions|2xx->2xx|$.clusterVersions[*]
Issue-Key: eks|DescribeAddonConfiguration|2xx->2xx|$.configurationSchema
Issue-Key: eks|DescribeAddonConfiguration|2xx->2xx|$.podIdentityConfiguration[*]
Issue-Key: eks|DescribeClusterVersions|2xx->2xx|$.clusterVersions[*].controlPlaneComponentConfig.kubeControllerManagerConfig.horizontalPodAutoscalerControllerConfig.horizontalPodAutoscalerSyncPeriod.constraints.min
Issue-Key: eks|DescribeClusterVersions|2xx->2xx|$.clusterVersions[*].controlPlaneComponentConfig.kubeControllerManagerConfig.podGcControllerConfig.terminatedPodGcThreshold.constraints.min
Issue-Key: eks|DescribeAddonVersions|2xx->2xx|$.addons[*].addonVersions[*]
Issue-Commit: 97617084dc08820c199a20ca08f1c2c17ed2605b

# eks published catalog reads serve emulator-authored add-on, cluster-version and configuration-schema data (6 causes)

> _Note: this issue was identified against the code base at commit `97617084dc08820c199a20ca08f1c2c17ed2605b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAddonVersions

## Description
EKS has three purely static, account-independent reference reads: DescribeAddonVersions (GET /addons/supported-versions), DescribeClusterVersions (GET /cluster-versions) and DescribeAddonConfiguration (GET /addons/configuration-schemas). None of them depends on any state a client created, so every byte they answer is a requirement: AWS publishes one add-on catalogue, one Kubernetes-version support catalogue and one JSON-Schema document per (addonName, addonVersion) pair. The emulator answers all three from its own locally-minted tables, so the catalogue it publishes is not the catalogue AWS publishes. Six distinct causes, all HTTP 200 with a correct envelope and divergent content.

Cause 1 of 6 — DescribeAddonVersions: the catalogue holds no entry at all for whole add-on names (largest cluster: 83 steps).
  AWS: Smithy: DescribeAddonVersions, input addonName/types/publishers/owners/kubernetesVersion all @httpQuery filters, output addons: Addons, paginated(items=addons, pageSize=maxResults). AWS answers 200 with one AddonInfo per add-on matching the filters, including marketplace/third-party publishers (recorded behavior: the recordings cover AWS-published add-ons such as 'adot' and third-party ones from publishers accuknox, eg-innovations and similar). An add-on that exists in the catalogue is never silently omitted; a name that does not exist yields an empty addons list, not a short one.
  Emulator: the response's addons list is missing its elements entirely — $.addons[0] is absent where the recording carries the full AddonInfo for 'adot' (type 'observability', addonVersions v0.156.0-eksbuild.1, v0.151.0-eksbuild.2, v0.151.0-eksbuild.1, each with architecture, computeTypes and per-clusterVersion compatibilities). 83 replayed steps across the catalogue fixture diverge the same way, so the emulator's table covers only a fraction of the published add-on namespace.
  Why: a client that discovers installable add-ons through this API sees an empty or truncated menu, so CreateAddon is never attempted for the add-on it wanted, and installers that resolve 'the default version for my cluster version' from this list find no candidate and fail with a 'no such add-on' of their own making.
  Fix: the DescribeAddonVersions handler's add-on catalogue data (the static AddonInfo table it filters), not the serializer — the envelope and status are already right.
  Traces: eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator#task#2 (representative; 83 steps affected, task#2..task#26 and onward).

Cause 2 of 6 — DescribeClusterVersions: the whole clusterVersions list is empty.
  AWS: Smithy: DescribeClusterVersions, output clusterVersions: ClusterVersionList, paginated(items=clusterVersions). AWS answers 200 with one ClusterVersion per supported Kubernetes version, each carrying clusterVersion, clusterType, defaultPlatformVersion, defaultVersion, releaseDate, endOfStandardSupportDate, endOfExtendedSupportDate, status/versionStatus and controlPlaneScalingTiers (recorded behavior: 7 versions in the recording, the newest being 1.37 with clusterType 'eks', defaultPlatformVersion 'eks.4', versionStatus 'STANDARD_SUPPORT').
  Emulator: every element is missing — $.clusterVersions[0] through $.clusterVersions[6] are absent, i.e. an unfiltered DescribeClusterVersions answers 200 with no versions at all.
  Why: version-support discovery is how a client decides which Kubernetes version to create or upgrade to and when a cluster leaves standard support. With an empty list, upgrade planners conclude no version is supported and either refuse to act or pick a hard-coded version.
  Fix: the DescribeClusterVersions handler's cluster-version catalogue data.
  Traces: eks-catalog-describe-cluster-versions#task#1.

Cause 3 of 6 — DescribeAddonConfiguration: the configuration schema served for an add-on version is not the published schema, and podIdentityConfiguration has an extra/divergent element.
  AWS: Smithy: DescribeAddonConfiguration, required @httpQuery addonName and addonVersion, output configurationSchema: String plus podIdentityConfiguration: AddonPodIdentityConfigurationList. The schema is the add-on version's published JSON Schema (recorded behavior: a draft 2019-09 document for aws-efs-csi-driver whose properties place deleteAccessPointRootDir UNDER controller for this version, alongside controller/node/useFIPS).
  Emulator: $.configurationSchema is a different document from the recorded one, and $.podIdentityConfiguration[1] diverges as well.
  Why: the schema is what a client validates its CreateAddon/UpdateAddon configurationValues against before sending them. A schema that places a property at the wrong level, or omits it, makes a valid configuration look invalid (client-side rejection) or lets an invalid one through to be refused by the add-on. The podIdentityConfiguration list is what tells the client which service accounts and recommended managed policies an add-on's pod identity association needs, so a wrong element provisions the wrong role.
  Fix: the DescribeAddonConfiguration handler's per-(addonName, addonVersion) configuration-schema and pod-identity-configuration data.
  Traces: eks-efsfips-traj-catalog-and-schema-discovery#task#1.

Cause 4 of 6 — DescribeAddonConfiguration: the schema does not vary per addonVersion, so a second version of the same add-on is answered with the wrong document.
  AWS: Smithy: addonVersion is a REQUIRED input member of DescribeAddonConfiguration, so the schema is keyed by (addonName, addonVersion) and legitimately differs between versions of one add-on (recorded behavior: for this aws-efs-csi-driver version the published schema places deleteAccessPointRootDir at the TOP level, as a sibling of controller/node/useFIPS — the opposite nesting from cause 3's version).
  Emulator: $.configurationSchema is again a document other than the recorded one for this addonVersion; the same mismatch recurs in a second fixture, which is the signature of one schema being served regardless of the addonVersion asked for.
  Why: a client that pins an add-on version and validates its configuration against the schema for that version gets the other version's rules, so version-specific configuration keys are reported unknown (or accepted at the wrong nesting) and the add-on install fails on configurationValues.
  Fix: the DescribeAddonConfiguration handler's schema lookup and its per-version schema data — the request's addonVersion must select the document.
  Traces: eks-efsfips-traj-catalog-and-schema-discovery#task#2; eks-eks-catalog-read-only-discovery#task#3.

Cause 5 of 6 — DescribeClusterVersions: the control-plane scaling-tier constraint bounds are reported with min holding the low end of the range instead of the published minimum (min/max inverted or defaulted).
  AWS: Smithy: DescribeClusterVersions output ClusterVersion carries controlPlaneComponentConfig with kubeControllerManagerConfig.podGcControllerConfig.terminatedPodGcThreshold and horizontalPodAutoscalerControllerConfig.horizontalPodAutoscalerSyncPeriod, each a {defaultValue, constraints{min,max}} triple. Recorded behavior: for this cluster version AWS reports terminatedPodGcThreshold.constraints.min = 12500 and horizontalPodAutoscalerSyncPeriod.constraints.min = '15s' — i.e. for this tier the lower bound equals the tier's own floor, not the catalogue-wide floor.
  Emulator: $.clusterVersions[0].controlPlaneComponentConfig.kubeControllerManagerConfig.podGcControllerConfig.terminatedPodGcThreshold.constraints.min is 10000 (expected 12500) and ...horizontalPodAutoscalerControllerConfig.horizontalPodAutoscalerSyncPeriod.constraints.min is '10s' (expected '15s'). The two values the emulator serves are the catalogue-wide minima, which is why both members are low by exactly the same step. Hypothesis: the handler emits one shared constraint pair for every scaling tier instead of the tier's published bounds.
  Why: these constraints are what a client validates a control-plane component override against before calling UpdateClusterConfig. Reporting a lower min than AWS enforces makes the client offer, and accept from its user, a value AWS will refuse — the refusal then surfaces at update time instead of at validation time.
  Fix: the DescribeClusterVersions handler's control-plane component-config constraint data (per scaling tier), not the serializer.
  Traces: eks-ekscc-traj-version-and-support-mistakes#task#8.

Cause 6 of 6 — DescribeAddonVersions: an add-on's addonVersions list carries the wrong versions, and does not honour the kubernetesVersion filter.
  AWS: Smithy: DescribeAddonVersions input kubernetesVersion is an @httpQuery filter; each AddonInfo.addonVersions element carries addonVersion, architecture, computeTypes and per-clusterVersion compatibilities. AWS lists the versions of that add-on that are compatible with the requested filters (recorded behavior: the first element is v1.5.9-eksbuild.1, computeTypes ['ec2'], compatibilities spanning clusterVersions 1.33 down to 1.23 with defaultVersion false throughout).
  Emulator: $.addons[0].addonVersions[0] is v3.5.2-eksbuild.1 with computeTypes ['ec2','auto'] and compatibilities for clusterVersions 1.37..1.30 with defaultVersion true, and $.addons[0].addonVersions[1] likewise diverges — a newer, differently-shaped version set than the one requested, i.e. the handler serves its own newest-version rows and ignores the requested compatibility window.
  Why: this is the list a client uses to pick an add-on version for its cluster's Kubernetes version. Being handed versions compatible only with newer clusters means CreateAddon is called with an addonVersion the cluster cannot run, and the defaultVersion flags point at the wrong default.
  Fix: the DescribeAddonVersions handler's per-add-on version rows and its kubernetesVersion/compatibility filtering.
  Traces: eks-mbes-traj-create-addon-request-mistakes#task#7.

Related but NOT covering any of the above: 20261128T001129Z-eks-describeaddonversions-refuses-an-out-of-range-maxresults.md (open) concerns DescribeAddonVersions' maxResults validation, not catalogue content; 20261128T224025Z-eks-cluster-kubernetesnetworkconfig-serviceipv4cidr-default-is-hard-coded.md owns the three serviceIpv4Cidr divergences in this replay, which are deliberately excluded here.

## Evidence
Replay of trace set simparity-wire-aws-v1 (58 fixtures, 486 steps, 390 passed, 93 mismatched, score 80.2%). All six causes answer HTTP 200 where 200 was expected — the divergence is response CONTENT. Per cause:

1) eks / DescribeAddonVersions, fixture eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator step task#2, expected 200 / actual 200, affected_count 83.
   detail: "$.addons[0]: missing (expected {'addonName': 'adot', 'type': 'observability', 'addonVersions': [{'addonVersion': 'v0.156.0-eksbuild.1', 'architecture': ['amd64','arm64'], 'computeTypes': ['ec2','hybrid','fargate','auto'], 'compatibilities': [{'clusterVersion': '1.37', 'platformVersions': ['*'], 'defaultVersion': True}, ... ], 'requiresConfiguration': False, 'requiresIamPermissions': True}, {'addonVersion': 'v0.151.0-eksbuild.2', ...}, {'addonVersion': 'v0.151.0-eksbuild.1', ...}]})"
   divergence_key: service=eks|DescribeAddonVersions|status=200->200|keys=$.addons[0]

2) eks / DescribeClusterVersions, fixture eks-catalog-describe-cluster-versions step task#1, expected 200 / actual 200.
   detail: "$.clusterVersions[0]: missing (expected {'clusterVersion': '1.37', 'clusterType': 'eks', 'defaultPlatformVersion': 'eks.4', 'defaultVersion': False, 'releaseDate': 1790812800.0, 'endOfStandardSupportDate': 1827619200.0, 'endOfExtendedSupportDate': 1859241600.0, 'status': 'STANDARD_SUPPORT', 'versionStatus': 'STANDARD_SUPPORT', 'kubernetesPatchVersion': '1.37.0', 'controlPlaneScalingTiers': [{'tierName': 'tier-xl', ...}, {'tierName': 'tier-2xl', ...}, {'tierName': 'tier-4xl', ...}]})"
   divergence_key keys list: $.clusterVersions[0] .. $.clusterVersions[6] — all seven elements missing.
   (The absolute releaseDate/endOfSupport epoch values above are that recording's data, not a requirement; the requirement is that the seven versions are present with these members populated.)

3) eks / DescribeAddonConfiguration, fixture eks-efsfips-traj-catalog-and-schema-discovery step task#1, expected 200 / actual 200.
   detail: "$.configurationSchema: value_mismatch (expected '{"$schema":"https://json-schema.org/draft/2019-09/schema","additionalProperties":false,"description":"Configurable parameters for the aws-efs-csi-driver","properties":{"controller":{...,"properties":{"deleteAccessPointRootDir":{...},"logLevel":{...},...}},"node":{...},"useFIPS":{...}},"type":"object"}', got '{"$schema":"https://json-schema.org/draft/2019-09/schema...')"
   divergence_key keys: $.configurationSchema, $.podIdentityConfiguration[1]

4) eks / DescribeAddonConfiguration, fixture eks-efsfips-traj-catalog-and-schema-discovery step task#2, expected 200 / actual 200, affected also eks-eks-catalog-read-only-discovery#task#3.
   detail: "$.configurationSchema: value_mismatch (expected '{..."properties":{"controller":{..."properties":{"logLevel":...}},"deleteAccessPointRootDir":{"description":"For dynamic provisioning, control whether the access point directory is deleted on unmount","type":"boolean"},"node":{...},"useFIPS":{...}}}', got '{"$schema":"https://json-schema.org/draft/2019-09/schema...')"
   Note the contrast with cause 3: here deleteAccessPointRootDir is a TOP-level property, there it is nested under controller — two addonVersions of one add-on, two schemas.

5) eks / DescribeClusterVersions, fixture eks-ekscc-traj-version-and-support-mistakes step task#8, expected 200 / actual 200.
   detail: "$.clusterVersions[0].controlPlaneComponentConfig.kubeControllerManagerConfig.podGcControllerConfig.terminatedPodGcThreshold.constraints.min: value_mismatch (expected 12500, got 10000)" and "$.clusterVersions[0].controlPlaneComponentConfig.kubeControllerManagerConfig.horizontalPodAutoscalerControllerConfig.horizontalPodAutoscalerSyncPeriod.constraints.min: value_mismatch (expected '15s', got '10s')"

6) eks / DescribeAddonVersions, fixture eks-mbes-traj-create-addon-request-mistakes step task#7, expected 200 / actual 200.
   detail: "$.addons[0].addonVersions[0]: missing (expected {'addonVersion': 'v1.5.9-eksbuild.1', 'architecture': ['amd64','arm64'], 'computeTypes': ['ec2'], 'compatibilities': [{'clusterVersion': '1.33', ..., 'defaultVersion': False} ... {'clusterVersion': '1.23', ..., 'defaultVersion': False}], 'requiresConfiguration': False, 'requiresIamPermissions': True}, got {'addonVersion': 'v3.5.2-eksbuild.1', 'architecture': ['amd64','arm64'], 'computeTypes': ['ec2','auto'], 'compatibilities': [{'clusterVersion': '1.37', ..., 'defaultVersion': True} ... {'clusterVersion': '1.30', ..., 'defaultVersion': True}], ...})"; "$.addons[0].addonVersions[1]: missing".

Model evidence (Smithy, services/service-com-amazonaws-eks-awswesleyfrontend): DescribeAddonVersions GET /addons/supported-versions, httpQuery filters kubernetesVersion/addonName/types/publishers/owners, maxResults @range(1..100), paginated items=addons; DescribeClusterVersions GET /cluster-versions, httpQuery clusterType/defaultOnly/includeAll/clusterVersions/status(deprecated since 2025-02-15)/versionStatus, paginated items=clusterVersions; DescribeAddonConfiguration GET /addons/configuration-schemas with REQUIRED httpQuery addonName and addonVersion, output configurationSchema + podIdentityConfiguration.

## Steps to Reproduce
Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1; each cause is one GET against the EKS endpoint.

Cause 1: replay fixture eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator, step task#2 — GET /addons/supported-versions with the fixture's addonName/publishers/owners filters. Observe 200 with an addons list whose elements are absent; AWS returns the full AddonInfo for each matching add-on. 83 steps of this fixture reproduce it.

Cause 2: replay fixture eks-catalog-describe-cluster-versions, step task#1 — GET /cluster-versions with no filters. Observe 200 with no clusterVersions elements; AWS returns the seven supported versions.

Cause 3: replay fixture eks-efsfips-traj-catalog-and-schema-discovery, step task#1 — GET /addons/configuration-schemas?addonName=aws-efs-csi-driver&addonVersion=<the fixture's version>. Compare $.configurationSchema and $.podIdentityConfiguration against the recording: the schema document differs and podIdentityConfiguration[1] differs.

Cause 4: replay the same fixture's step task#2 (and eks-eks-catalog-read-only-discovery#task#3) — the SAME addonName with a DIFFERENT addonVersion. Observe the configurationSchema is again not the recorded one; diff it against cause 3's response to confirm the served document does not change with addonVersion (deleteAccessPointRootDir must be top-level for one version and nested under controller for the other).

Cause 5: replay fixture eks-ekscc-traj-version-and-support-mistakes, step task#8 — GET /cluster-versions for the fixture's version/tier, then read $.clusterVersions[0].controlPlaneComponentConfig.kubeControllerManagerConfig: terminatedPodGcThreshold.constraints.min is 10000 (expected 12500) and horizontalPodAutoscalerSyncPeriod.constraints.min is '10s' (expected '15s').

Cause 6: replay fixture eks-mbes-traj-create-addon-request-mistakes, step task#7 — GET /addons/supported-versions with the fixture's addonName and kubernetesVersion. Observe addonVersions[0] is v3.5.2-eksbuild.1 (compatibilities 1.37..1.30, defaultVersion true) where the recording has v1.5.9-eksbuild.1 (compatibilities 1.33..1.23, defaultVersion false), i.e. the kubernetesVersion filter did not select the version set.

After fixing, re-replay all six fixture#step bindings listed in this issue — the 83-step cluster of cause 1 included — before closing it.

## Status after the fix of 2026-12 (what this report still leaves open)

Causes 5 and 6 are closed; causes 1, 2, 3 and 4 are NOT, and the residue below is
what a later sweep should re-file rather than re-derive.

- Cause 6 — CLOSED at the rule level, both root causes fixed: a
  `kubernetesVersion`-narrowed listing selects WHICH builds it reports and
  reports each kept build exactly as the unfiltered catalog does (its whole
  published `compatibilities` set), and `defaultVersion` names the add-on's
  DEFAULT BUILD — the newest the catalog publishes — on every row that build
  carries and on no row of any other. `eks-mbes-traj-create-addon-request-mistakes#task#7`
  matched `addonVersions[0]` after the change (it diverged at `[0]` and `[1]`
  before). Its `addonVersions[1]` still differs on a member of one published
  build row that the replay withholds; the compatibility window was ruled out by
  experiment and the build's version string is confirmed published (the
  configuration-schema read of the `efsfips` trajectory resolves it).
- Cause 5 — CLOSED (the two constraint keys report `fixed`, and
  `eks-ekscc-traj-version-and-support-mistakes` passes end to end).
- Cause 2 — OPEN, narrowed: the per-tier overrides now publish only the
  controller-manager windows a provisioned control plane widens, and the
  published pod-scheduling rates are the tier table's own. What still diverges
  inside every row is published per-tier data the replay withholds — the two
  larger tiers' cluster-database sizes and whatever override figures they carry
  of their own.
- Cause 1 — OPEN: every member of the recorded `addons[0]` record this report
  quotes is now served exactly (name, type, the three build strings, their
  architectures, compute types, flags and compatibility runs). Three experiments
  left the step unchanged and rule out: dropping `publisher`/`owner`/
  `defaultNamespace` (which proved the recording DOES carry them for an Amazon
  EKS-owned add-on), the `kubernetesVersion` filter, and a narrower window on the
  add-on's older builds. The residue is a published build row or member value the
  replay withholds.
- Causes 3 and 4 — OPEN: these ask for the add-on version's own published
  JSON-Schema document and its second pod-identity entry. The document is opaque
  per-build vendor data — no rule derives its property descriptions and
  constraints — and the replay withholds it, so it cannot be authored from this
  checkout. The keying the issue describes (the document varies per
  `addonVersion`) is already in place.
