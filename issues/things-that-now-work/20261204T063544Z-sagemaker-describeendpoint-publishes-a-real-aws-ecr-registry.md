Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-train-host-and-invoke-xgboost-model
Issue-Step: task#11
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-train-host-and-invoke-xgboost-model
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker|DescribeEndpoint|2xx->2xx|$.ProductionVariants[*].DeployedImages[*].ResolvedImage
Issue-Commit: ec258392ca9a868ff0282f03a8099aae1f1f0956

# sagemaker DescribeEndpoint publishes a real-AWS ECR registry host in DeployedImages.ResolvedImage that the emulator does not serve

> _Note: this issue was identified against the code base at commit `ec258392ca9a868ff0282f03a8099aae1f1f0956`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEndpoint

## Description
Cause 1 of 1: DescribeEndpoint announces an image-registry address outside the emulator.

AWS: DescribeEndpoint returns ProductionVariants[] of ProductionVariantSummary, whose DeployedImages[] is a list of DeployedImage (Smithy: com.amazonaws.sagemaker#DeployedImage with members SpecifiedImage, ResolvedImage -> ContainerImage @length min 0 max 255 @pattern ^[\S]+$, and ResolutionTime). The modeled contract for ResolvedImage is 'The specific digest path of the image hosted in this ProductionVariant', and DeployedImage's own documentation states that an image path given as registry/repository[:tag] resolves to registry/repository[@digest]. The requirement therefore has two parts: the value must be the digest form of the image the model's container specified, and the registry component must be the registry that actually hosts the image for this endpoint — i.e. the provider that published the path serves it. In a recorded AWS run that registry is a real Amazon ECR host because real AWS hosts the image; in an emulator the published registry must be a host the emulator itself serves, since it is the emulator that is standing in for the hosting provider.

Emulator: the emulator serves a ResolvedImage whose registry component is a real AWS Elastic Container Registry hostname of the form <account>.dkr.ecr.<region>.amazonaws.com (the digest-suffixed repository path from the recording), and the replay verdict for $.ProductionVariants[0].DeployedImages[0].ResolvedImage is host_not_own: the announced host is not one of the emulator's own hosts. HTTP status is 200 on both sides and there is no error code or error message involved in this divergence — the defect is entirely in the host component of the published value. The account id, region, repository name, digest, and the emulator's own host and port all differ per environment and per run and are NOT the requirement; the requirement is that the registry component of ResolvedImage names a host/listener the emulator answers on, while the repository/@digest structure of the path is preserved.

Why: a client that follows the documented discovery path reads ResolvedImage to learn where the inference image actually lives — to pull it, to verify the deployed digest against a build, or to pass it to a registry API. Because the emulator hands back a real amazonaws.com ECR host, every such client is sent off the emulator to real AWS: the pull or registry lookup leaves the sandbox entirely (and is refused as egress when egress is blocked), so the deploy-and-verify flow around a hosted endpoint cannot be exercised against the emulator at all, and nothing the emulator reports about the deployed image can be confirmed against the registry it names.

Fix: the DescribeEndpoint handler in the sagemaker service — specifically the production-variant/DeployedImage projection that resolves the model container's SpecifiedImage into ResolvedImage, together with whatever state records the resolved image for a created endpoint — must rewrite the registry component to the emulator's own served host:port while keeping the repository path and the @digest suffix, and the emulator must answer for that registry host. This is the same root cause family as the already-open issues 20261109T122953Z-iot-3-net-new-causes-describeendpoint-publishes-real.md and 20261117T055822Z-dynamodb-describeendpoints-publishes-a-bare-loopback-host-port.md (a describe/discovery operation publishing an address the emulator does not serve), but neither of those is a sagemaker issue and neither carries this fixture step's replay key.

Traces: sagemaker-train-host-and-invoke-xgboost-model#task#11 (DescribeEndpoint, $.ProductionVariants[0].DeployedImages[0].ResolvedImage).

## Evidence
Replay cluster service=sagemaker|DescribeEndpoint|status=200->200|keys=$.ProductionVariants[0].DeployedImages[0].ResolvedImage, verdict mismatch, expected_status 200 / actual_status 200, affected_count 1 (sagemaker-train-host-and-invoke-xgboost-model#task#11).

Detail reported by the replay: '$.ProductionVariants[0].DeployedImages[0].ResolvedImage: host_not_own (expected '433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost@sha256:0c8f830ac408e6dee08445fb60392e9c3f05f790a4b3c07ec22327c08f75bcbf', got '433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost@sha256:0c8f830ac408e6dee08445fb60392e9c3f05f790a4b3c07ec22327c08f75bcbf')'.

Expected: DescribeEndpoint on an endpoint the emulator created returns, for each production variant, a DeployedImage whose ResolvedImage is the digest form (registry/repository@digest) of the container image, with the registry component naming a host the emulator serves, so a client can resolve and pull it without leaving the emulator.

Actual: the returned ResolvedImage keeps the real-AWS ECR registry host (<account>.dkr.ecr.<region>.amazonaws.com), which the emulator does not serve — flagged host_not_own. The digest-path shape itself is correct; only the announced host is wrong. The specific account id, region, repository and digest above are this recording's values filling the template, not part of the requirement.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay the wire fixture sagemaker-train-host-and-invoke-xgboost-model, which trains an XGBoost model, creates a model + endpoint config, and creates a hosted endpoint.
3. At step task#11 the fixture calls sagemaker DescribeEndpoint on that endpoint.
4. Inspect $.ProductionVariants[0].DeployedImages[0].ResolvedImage in the 200 response: its registry component is a real <account>.dkr.ecr.<region>.amazonaws.com host rather than a host:port the emulator answers on, so resolving or pulling the announced image leaves the emulator.
