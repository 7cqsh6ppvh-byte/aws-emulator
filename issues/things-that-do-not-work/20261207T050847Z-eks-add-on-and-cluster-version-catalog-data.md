Issue-Source: trace-sweep-divergence
Issue-Trace: eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator eks-catalog-describe-addon-versions-eks-node-monitoring-agent-vpc-cni eks-catalog-describe-cluster-versions eks-efsfips-traj-catalog-and-schema-discovery eks-eks-catalog-read-only-discovery eks-mbes-traj-create-addon-request-mistakes
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks|DescribeAddonVersions|2xx->2xx|$.addons[*]
Issue-Key: eks|DescribeClusterVersions|2xx->2xx|$.clusterVersions[*]
Issue-Key: eks|DescribeAddonConfiguration|2xx->2xx|$.configurationSchema
Issue-Key: eks|DescribeAddonConfiguration|2xx->2xx|$.podIdentityConfiguration[*]
Issue-Key: eks|DescribeAddonVersions|2xx->2xx|$.addons[*].addonVersions[*]
Issue-Commit: cf49605ab458de749af9a6c5eb0ab3f61cffef70

# eks add-on and cluster-version catalog data diverges from AWS across DescribeAddonVersions, DescribeClusterVersions and DescribeAddonConfiguration

> _Note: this issue was identified against the code base at commit `cf49605ab458de749af9a6c5eb0ab3f61cffef70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAddonVersions

## Description
The emulator answers every EKS read-only catalog operation with HTTP 200 and a well-formed body, but the catalog CONTENT it serves is not the catalog AWS serves: whole add-ons are absent from DescribeAddonVersions, DescribeClusterVersions serves none of the cluster versions AWS publishes, DescribeAddonConfiguration serves one version-independent configuration schema per add-on instead of the per-version schema, and the per-add-on version lists are populated with the wrong versions. There are 5 distinct causes in this bundle; all of them are EKS, all are status 200 -> 200 body divergences, and a fixer must close all 5 before submitting.

Cause 1 of 5: DescribeAddonVersions omits add-ons from the served catalog.
AWS: Smithy (com-amazonaws-eks-awswesleyfrontend): DescribeAddonVersions, GET /addons/supported-versions, code 200, paginated {items: addons, inputToken/outputToken: nextToken, pageSize: maxResults}; output member addons -> Addons (list of AddonInfo: addonName, type, addonVersions -> AddonVersionInfo{addonVersion, architecture, computeTypes, compatibilities{clusterVersion, platformVersions, defaultVersion}, requiresConfiguration, requiresIamPermissions}). The set of add-ons returned is catalog data the model does not enumerate, so: recorded behavior only — AWS returns the full supported add-on catalog, filtered only by the request's addonName/types/publishers/owners/kubernetesVersion query parameters, with one AddonInfo per add-on that passes the filter. The recording shows, for the same request, an addons list whose first element is the AWS-published add-on 'adot' (type 'observability') with its full addonVersions history.
Emulator: the response is 200 but the expected element is not present anywhere in the served list ($.addons[0]: missing). The emulator's bundled add-on catalog contains fewer add-ons than AWS's, so entries a client expects to find for a given filter are simply absent. This reproduces across 83 replayed steps of the catalog fixture, i.e. for many different addonName/kubernetesVersion filter combinations, not one request.
Why: a client that enumerates available add-ons before installing one (console-style pickers, Terraform/CDK add-on version resolution, `aws eks describe-addon-versions --addon-name <x>`) concludes the add-on does not exist on this deployment, or picks a different add-on/version than it would against AWS. Because the status is 200 with a valid body, nothing signals the catalog is partial — the client silently takes a wrong decision rather than erroring.
Fix: the DescribeAddonVersions handler's add-on catalog data (the static catalog the operation reads) in the eks service crate, plus the filter/projection step that maps the request's addonName/types/publishers/owners/kubernetesVersion onto it. The catalog must cover the add-ons AWS publishes, not a subset.
Traces: eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator#task#2 (representative; 83 steps in this cluster).

Cause 2 of 5: DescribeClusterVersions serves none of the published cluster versions.
AWS: Smithy: DescribeClusterVersions, GET /cluster-versions, code 200, paginated {items: clusterVersions}; output clusterVersions -> ClusterVersionList, each entry carrying clusterVersion, clusterType, defaultPlatformVersion, defaultVersion, releaseDate, endOfStandardSupportDate, endOfExtendedSupportDate, status (deprecated since 2025-02-15 in favour of versionStatus), versionStatus, kubernetesPatchVersion and controlPlaneScalingTiers. Which versions are listed is catalog data the model does not enumerate: recorded behavior only — AWS returns one entry per supported Kubernetes version for the requested clusterType, with its support-window dates and its control-plane scaling tiers.
Emulator: 200, but every expected entry is missing — the divergence key reports $.clusterVersions[0] through $.clusterVersions[6] all absent, i.e. the emulator serves an empty (or entirely different) clusterVersions list where AWS serves seven versions with versionStatus/status values such as STANDARD_SUPPORT, kubernetesPatchVersion and populated controlPlaneScalingTiers.
Why: any client that discovers which Kubernetes versions it may create or upgrade to reads this operation. An empty list makes every version look unsupported, so cluster creation/upgrade planning fails or falls back to a hard-coded version; the deprecated-vs-current status/versionStatus pair and the end-of-support dates that drive upgrade reminders are unavailable.
Fix: the DescribeClusterVersions handler and the cluster-version catalog it reads in the eks service crate, including the clusterType/defaultOnly/includeAll/clusterVersions/status/versionStatus filtering and the per-version scaling-tier payload.
Traces: eks-catalog-describe-cluster-versions#task#1.

Cause 3 of 5: DescribeAddonConfiguration serves a configurationSchema that is not the requested version's schema, and an incomplete podIdentityConfiguration.
AWS: Smithy: DescribeAddonConfiguration, GET /addons/configuration-schemas, addonName and addonVersion both @required httpQuery members; output addonName, addonVersion, configurationSchema (a String holding the JSON Schema document) and podIdentityConfiguration -> AddonPodIdentityConfigurationList. The schema text is per-add-on AND per-addon-version data the model does not inline: recorded behavior only — AWS returns the JSON Schema that belongs to exactly the (addonName, addonVersion) pair in the request, and the full list of pod-identity configurations for it.
Emulator: 200, but $.configurationSchema does not match the recorded document for that version, and $.podIdentityConfiguration[1] diverges as well. For aws-efs-csi-driver the recorded schema for this version places 'deleteAccessPointRootDir' INSIDE controller.properties (alongside logLevel/nodeSelector/podAnnotations/tolerations), while the emulator serves a different document; the second pod-identity entry AWS returns is not served.
Why: add-on configuration is validated client-side (and by CreateAddon/UpdateAddon callers) against this schema, so a client either rejects a configurationValues document AWS accepts or accepts one AWS rejects. A missing podIdentityConfiguration entry means a caller wiring pod identity provisions fewer service-account/role associations than the add-on needs, and the add-on fails at runtime rather than at the API call.
Fix: the DescribeAddonConfiguration handler in the eks service crate — the schema store must be keyed by (addonName, addonVersion) and return the whole podIdentityConfiguration list, not a single per-add-on document.
Traces: eks-efsfips-traj-catalog-and-schema-discovery#task#1.

Cause 4 of 5: the configurationSchema does not vary with addonVersion.
AWS: same Smithy binding as cause 3; addonVersion is @required precisely because the document differs between versions. Recorded behavior only: for the same add-on, the recording asks for a second addonVersion in the next step and AWS returns a DIFFERENT schema — for that version 'deleteAccessPointRootDir' is a TOP-LEVEL property of the document rather than a member of controller.properties.
Emulator: 200, and $.configurationSchema again diverges from the recorded document for that version. Taken with cause 3 — two different requested versions of one add-on both mismatching — the emulator is serving one version-independent schema per add-on and ignoring the required addonVersion when selecting it. The same cluster reproduces on a second fixture (eks-eks-catalog-read-only-discovery#task#3), so it is not specific to one flow.
Why: a client that pins an older add-on version and validates its configuration against the schema the API hands back is validating against the wrong version's rules, so configuration that is valid for the pinned version is reported invalid (or vice versa) and the error surfaces later, at add-on install time.
Fix: the DescribeAddonConfiguration handler's schema lookup in the eks service crate — select on addonVersion, and keep a schema per published version rather than one per add-on.
Traces: eks-efsfips-traj-catalog-and-schema-discovery#task#2 (cluster also covers eks-eks-catalog-read-only-discovery#task#3).

Cause 5 of 5: the addonVersions list inside a DescribeAddonVersions entry carries the wrong versions.
AWS: Smithy as in cause 1; AddonInfo.addonVersions is the add-on's version list, each AddonVersionInfo carrying addonVersion, architecture, computeTypes and a compatibilities list of {clusterVersion, platformVersions, defaultVersion}. Recorded behavior only — AWS lists the versions actually published for that add-on, newest first, each with the cluster versions it is compatible with and exactly one entry flagged defaultVersion for a given clusterVersion.
Emulator: 200, but $.addons[0].addonVersions[1] is a different release entirely: the recording has 'v1.5.8-eksbuild.1' (computeTypes ['ec2'], compatibilities down to clusterVersion '1.22' with defaultVersion true on 1.22) while the emulator serves 'v3.5.1-eksbuild.1' (computeTypes ['ec2','auto'], compatibilities 1.30-1.37). So the served version history, its compute types and its cluster-version compatibility window are all wrong for that add-on, which also makes the kubernetesVersion filter and the default-version choice wrong.
Why: this is the data a client uses to choose an add-on version for its cluster's Kubernetes version. A client on an older cluster is offered only versions that do not support it (or is handed a version AWS never published), so CreateAddon/UpdateAddon is driven with an unusable addonVersion; defaultVersion resolution picks the wrong release.
Fix: the per-add-on version records behind the DescribeAddonVersions handler in the eks service crate (addonVersions, their computeTypes/architecture, and their compatibilities including the defaultVersion flag), and the kubernetesVersion filtering that reads them.
Traces: eks-mbes-traj-create-addon-request-mistakes#task#7.

No open EKS issue covers this surface: the existing open add-on/catalog-adjacent issues concern CreateAddon request-shape validation and in-cluster add-on effects (e.g. '20261117T115837Z-eks-5-net-new-root-causes-request-shape', '20261205T033635Z-eks-5-net-new-root-causes-no-multi'), not the content of the read-only catalog operations, and a keyword search for 'addon' returns no filed issue.

## Evidence
Replay of trace set simparity-wire-aws-v1: 486 steps, 398 passed, 88 mismatched, 5 divergence clusters, score 81.9%. Emulator up (/__admin/health 200). All five clusters are service=eks, verdict=mismatch, expected_status 200 / actual_status 200 — the divergence is entirely in the response body.

Cause 1 — DescribeAddonVersions, fixture eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator step task#2, divergence_key 'service=eks|DescribeAddonVersions|status=200->200|keys=$.addons[0]', affected_count 83.
  Expected $.addons[0]: {'addonName': 'adot', 'type': 'observability', 'addonVersions': [{'addonVersion': 'v0.156.0-eksbuild.1', 'architecture': ['amd64','arm64'], 'computeTypes': ['ec2','hybrid','fargate','auto'], 'compatibilities': [{'clusterVersion': '1.37', 'platformVersions': ['*'], 'defaultVersion': True}, ... '1.31'], 'requiresConfiguration': False, 'requiresIamPermissions': True}, {'addonVersion': 'v0.151.0-eksbuild.2', ...}, {'addonVersion': 'v0.151.0-eksbuild.1', ...}]}
  Actual: missing — no such element in the served addons list.

Cause 2 — DescribeClusterVersions, fixture eks-catalog-describe-cluster-versions step task#1, divergence_key 'service=eks|DescribeClusterVersions|status=200->200|keys=$.clusterVersions[0],$.clusterVersions[1],$.clusterVersions[2],$.clusterVersions[3],$.clusterVersions[4],$.clusterVersions[5],$.clusterVersions[6]'.
  Expected $.clusterVersions[0]: {'clusterVersion': '1.37', 'clusterType': 'eks', 'defaultPlatformVersion': 'eks.4', 'defaultVersion': False, 'releaseDate': ..., 'endOfStandardSupportDate': ..., 'endOfExtendedSupportDate': ..., 'status': 'STANDARD_SUPPORT', 'versionStatus': 'STANDARD_SUPPORT', 'kubernetesPatchVersion': '1.37.0', 'controlPlaneScalingTiers': [{'tierName': 'tier-xl', 'apiRequestConcurrency': 2000, 'podSchedulingRatePerSecond': 167, 'clusterDatabaseSizeGb': 16, 'controlPlaneComponentConfigOverrides': {...}}, {'tierName': 'tier-2xl', ...}, {'tierName': 'tier-4xl', ...}]}
  Actual: missing — all seven expected entries absent from the served clusterVersions list. (The concrete versions, dates and tier numbers above are one recording's values; the requirement is that the operation serves the supported-version catalog with these members populated, not these literals.)

Cause 3 — DescribeAddonConfiguration, fixture eks-efsfips-traj-catalog-and-schema-discovery step task#1, divergence_key 'service=eks|DescribeAddonConfiguration|status=200->200|keys=$.configurationSchema,$.podIdentityConfiguration[1]'.
  Expected $.configurationSchema (aws-efs-csi-driver): a draft/2019-09 document whose properties are {controller:{additionalProperties:false, properties:{deleteAccessPointRootDir, logLevel, nodeSelector, podAnnotations, tolerations}}, node:{...}, useFIPS:{...}} — note deleteAccessPointRootDir nested under controller.
  Actual: value_mismatch, a different document; $.podIdentityConfiguration[1] also diverges.

Cause 4 — DescribeAddonConfiguration, fixture eks-efsfips-traj-catalog-and-schema-discovery step task#2 (cluster also covers eks-eks-catalog-read-only-discovery#task#3), divergence_key 'service=eks|DescribeAddonConfiguration|status=200->200|keys=$.configurationSchema'.
  Expected $.configurationSchema for the OTHER requested addonVersion of the same add-on: same draft/2019-09 document but with deleteAccessPointRootDir as a TOP-LEVEL property and controller.properties limited to {logLevel, nodeSelector, podAnnotations, tolerations}.
  Actual: value_mismatch — the emulator returns a schema that does not match either requested version, i.e. it does not key the schema on addonVersion.

Cause 5 — DescribeAddonVersions, fixture eks-mbes-traj-create-addon-request-mistakes step task#7, divergence_key 'service=eks|DescribeAddonVersions|status=200->200|keys=$.addons[0].addonVersions[1]'.
  Expected $.addons[0].addonVersions[1]: {'addonVersion': 'v1.5.8-eksbuild.1', 'architecture': ['amd64','arm64'], 'computeTypes': ['ec2'], 'compatibilities': [{'clusterVersion': '1.33', defaultVersion: False} ... {'clusterVersion': '1.22', 'platformVersions': ['*'], 'defaultVersion': True}], 'requiresConfiguration': False, 'requiresIamPermissions': True}
  Actual: {'addonVersion': 'v3.5.1-eksbuild.1', 'architecture': ['amd64','arm64'], 'computeTypes': ['ec2','auto'], 'compatibilities': [{'clusterVersion': '1.37'} ... {'clusterVersion': '1.30'}], 'requiresConfiguration': False, ...} — wrong release, wrong computeTypes, wrong compatibility window.

No cluster carried a stub_path or an owned_by, so none of the five is already filed.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it (health: GET /__admin/health -> 200).
2. Replay trace set simparity-wire-aws-v1 (58 fixtures, 486 steps). 88 steps mismatch in 5 clusters, all service=eks.
3. Cause 1: replay fixture 'eks-catalog-describe-addon-versions-accuknox-kubearmor-eg-innovations-eg-universal-agent-operator', step task#2 — i.e. GET /addons/supported-versions with the step's addonName/kubernetesVersion query filters. The response is 200 but the expected AddonInfo (addonName 'adot') is absent from $.addons. 83 steps of that fixture diverge the same way.
4. Cause 2: replay fixture 'eks-catalog-describe-cluster-versions', step task#1 — GET /cluster-versions. Response is 200 with no entry matching any of the seven expected $.clusterVersions elements.
5. Cause 3: replay fixture 'eks-efsfips-traj-catalog-and-schema-discovery', step task#1 — GET /addons/configuration-schemas?addonName=aws-efs-csi-driver&addonVersion=<first recorded version>. Compare $.configurationSchema and $.podIdentityConfiguration against the recorded response.
6. Cause 4: replay the same fixture's step task#2 — the same add-on at a DIFFERENT addonVersion. The emulator returns the same schema as step task#1 instead of that version's document; the cluster also covers 'eks-eks-catalog-read-only-discovery#task#3'.
7. Cause 5: replay fixture 'eks-mbes-traj-create-addon-request-mistakes', step task#7 — GET /addons/supported-versions for that step's add-on, and compare $.addons[0].addonVersions[1] with the recorded entry.
8. Each cause is closed when the replayed step passes against the recorded body; all five must pass before submitting.
