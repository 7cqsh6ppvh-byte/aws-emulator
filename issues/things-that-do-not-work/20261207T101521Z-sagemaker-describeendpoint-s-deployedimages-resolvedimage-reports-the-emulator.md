Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sagemaker.sagemaker-endpoint-prediction-is-deterministic-and-ordered-in-its-input
Issue-Key: sagemaker.sagemaker-endpoint-prediction-is-deterministic-and-ordered-in-its-input|run#58|AssertionError|assert deployed["ResolvedImage"].startswith(image_uri.rsplit(":", 1)[0] + "@sha256:"), (
Issue-Commit: 780a9e67c2e7faead07d3cdfd31c58b498da2298

# sagemaker: DescribeEndpoint's DeployedImages.ResolvedImage reports the emulator's internal registry host instead of the specified image's registry/repository with a digest

> _Note: this issue was identified against the code base at commit `780a9e67c2e7faead07d3cdfd31c58b498da2298`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEndpoint

## Description
Cause 1 of 1: DescribeEndpoint reports, for each production variant, the image the variant is actually running in ProductionVariants[].DeployedImages[]. The emulator echoes SpecifiedImage correctly but synthesizes ResolvedImage from its own internal container-registry address rather than from the specified image's registry/repository path, so the resolved path names a different repository than the one the model was created with.

AWS: Smithy (service-com-amazonaws-sagemaker-sagemaker) documents DeployedImage as "Gets the Amazon EC2 Container Registry path of the docker image of the model that is hosted in this ProductionVariant. If you used the registry/repository[:tag] form to specify the image path of the primary container when you created the model hosted in this ProductionVariant, the path resolves to a path of the form registry/repository[@digest]"; DeployedImage.ResolvedImage is "The specific digest path of the image hosted in this ProductionVariant." So for a model whose PrimaryContainer.Image is <registry>/<repository>:<tag>, DescribeEndpoint must return SpecifiedImage = that exact string and ResolvedImage = <registry>/<repository>@sha256:<digest> — the SAME registry and repository as the request, with the mutable tag replaced by the immutable digest that was pulled. Only the digest is emulator/state-derived; the registry and repository components are values taken from the CreateModel request.

Emulator: ResolvedImage is returned with the emulator's own registry host:port substituted for the specified registry, e.g. ResolvedImage '127.0.0.1:34151/xgboost@sha256:0c8f830ac408e6dee08445fb60392e9c3f05f790a4b3c07ec22327c08f75bcbf' for SpecifiedImage '433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost:1'. The '@sha256:<64 hex>' suffix shape is right; the registry/repository prefix is not derived from the request at all. (The host and port themselves are environment-specific and are not the requirement — the requirement is that the prefix equal the specified image's registry/repository.)

Why: a client that pins or audits deployed images compares ResolvedImage against the repository it asked for — stripping the tag off SpecifiedImage and expecting ResolvedImage to start with that repository plus '@sha256:' is the standard way to confirm the endpoint pulled the intended image by digest. Against the emulator that comparison always fails, and any tooling that feeds ResolvedImage back to ECR (DescribeImages, image-scan lookups, re-deploys) is handed a path that does not exist in the account's registry.

Fix: in the sagemaker crate, the endpoint/production-variant state that records DeployedImages at endpoint creation (and the DescribeEndpoint response builder that serializes it) must build ResolvedImage by taking the registry/repository portion of the model's PrimaryContainer.Image (everything before the ':<tag>') and appending '@sha256:<digest>', rather than formatting the internal registry address it pulled from.

Traces: sagemaker.sagemaker-endpoint-prediction-is-deterministic-and-ordered-in-its-input (assertion at check line 369 on variant["DeployedImages"][0]["ResolvedImage"]); the same check's preceding SpecifiedImage and ResolutionTime assertions pass, so the divergence is isolated to ResolvedImage's prefix.

## Evidence
Failing check sagemaker.sagemaker-endpoint-prediction-is-deterministic-and-ordered-in-its-input, [mismatch]:

  File "check_sagemaker_sagemaker_endpoint_prediction_is_deterministic_and_ordered_in_its_input.py", line 369, in run
    assert deployed["ResolvedImage"].startswith(image_uri.rsplit(":", 1)[0] + "@sha256:")
  AssertionError: the endpoint must record the immutable DIGEST it actually pulled, not just the mutable tag it was given: '127.0.0.1:34151/xgboost@sha256:0c8f830ac408e6dee08445fb60392e9c3f05f790a4b3c07ec22327c08f75bcbf' for specified '433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost:1'

Expected (AWS): DescribeEndpoint -> ProductionVariants[0].DeployedImages[0] = {SpecifiedImage: "<registry>/<repository>:<tag>" as given to CreateModel, ResolvedImage: "<same registry>/<same repository>@sha256:<64-hex digest>", ResolutionTime: <timestamp>} — i.e. ResolvedImage.startswith(SpecifiedImage.rsplit(':',1)[0] + "@sha256:") holds.
Actual (emulator): ResolvedImage = "<emulator registry host:port>/<repository>@sha256:<digest>"; the registry component of SpecifiedImage is discarded. HTTP 200 in both cases; no error code involved.

## Steps to Reproduce
1. Boot the emulator and point a sagemaker client at it in us-west-2.
2. CreateModel with PrimaryContainer.Image = "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost:1" (any <registry>/<repository>:<tag> path) and a trained model artifact.
3. CreateEndpointConfig with one serverless ProductionVariant for that model, then CreateEndpoint and wait for InService.
4. Call DescribeEndpoint and read ProductionVariants[0].DeployedImages[0].
5. Observe SpecifiedImage echoes the request, but ResolvedImage begins with the emulator's internal registry address instead of "433757028032.dkr.ecr.us-west-2.amazonaws.com/xgboost@sha256:".
