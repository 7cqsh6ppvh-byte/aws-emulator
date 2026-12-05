Issue-Source: trace-sweep-divergence
Issue-Trace: lambdamicrovms-image-version-status-and-update
Issue-Step: setup#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambdamicrovms-image-version-status-and-update
Issue-Shape-Id: com.amazonaws.lambdamicrovms#LambdaMicrovms
Issue-Key: lambda-microvms|CreateMicrovmImage|2xx->2xx|$.baseImageVersion
Issue-Key: lambda-microvms|UpdateMicrovmImageVersion|2xx->2xx|$.baseImageVersion
Issue-Key: lambda-microvms|UpdateMicrovmImage|2xx->2xx|$.baseImageVersion
Issue-Key: lambda-microvms|GetMicrovmImageVersion|2xx->2xx|$.baseImageVersion
Issue-Key: lambda-microvms|ListMicrovmImageVersions|2xx->2xx|$.items[*]
Issue-Commit: 12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9

# lambda-microvms resolves an unpinned baseImageVersion to the wrong base-image release

> _Note: this issue was identified against the code base at commit `12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMicrovmImage

## Description
One defect, five diverging steps. When a MicroVM-image request pins no `baseImageVersion`, the service supplies the base-image release the build sits on and persists it on the image-version record; every operation that projects that record then reports it. The emulator resolves that release to the WRONG label for the AWS-managed Amazon Linux 2023 base image (`arn:aws:lambda:<region>:aws:microvm-image:al2023-1`), so a single wrong stored value diverges on the create, on both updates, on the version read and on the version listing. All five causes below are closed by correcting that one resolution (and the catalogue data it reads); each is listed separately because each is a separate recorded step that must be re-replayed.

Cause 1 of 5 — CreateMicrovmImage (fixture `lambdamicrovms-image-version-status-and-update`, step `setup#2`, HTTP 201).
AWS: Smithy: CreateMicrovmImage POST /2025-09-09/microvm-images, success code 201; input member `CreateMicrovmImageRequest$baseImageVersion` (target `Version`, @length 1..2048, pattern `^[^\s]+$`, OPTIONAL) is documented "The specific version of the base MicroVM image to use"; output member `CreateMicrovmImageResponse$baseImageVersion` is "The specific version of the base MicroVM image". The model does not state how an omitted value is resolved, so for the rule this is recorded behavior only: with `baseImageArn` naming the managed Amazon Linux 2023 base image and no `baseImageVersion` pinned, AWS answered 201 with `baseImageVersion` = the base image's own release label, recorded as `1.0`. The value is a release label of the managed base-image catalogue, not a per-run value — the recording's other members (imageArn, buildRoleArn, codeArtifact, cpuConfigurations, resources, logging) all matched.
Emulator: answers 201 with `$.baseImageVersion` = `2.0`.
Why: `baseImageVersion` is the build's base-image pedigree. A client that records it to reproduce or re-pin a build (passing the value straight back as `CreateMicrovmImage$baseImageVersion`/`UpdateMicrovmImage$baseImageVersion`) pins a DIFFERENT base release than the one its image was actually built on, and a client that compares the value against the catalogue it discovered via ListManagedMicrovmImages/ListManagedMicrovmImageVersions sees a release that entry never published. The error is silent: status, shape and every other member are correct.
Fix: the service's base-image-release resolution in this service's state, not the handler's serializer: `ComAmazonawsLambdamicrovmsLambdamicrovmsState::resolve_base_image_version` and the catalogue it reads (`latest_managed_base_image_version_label` -> `managed_base_image_release_as_of` -> the release-label column of `MANAGED_BASE_IMAGE_VERSIONS`), whose value the CreateMicrovmImage handler stores on the new `MicrovmImageVersion`. The resolution must yield the label AWS reports for `al2023-1` (`1.0` in the recording) for a create accepted at the recorded instant; the "newest generation published as of now" rule currently in place selects the `2.0` row instead. Because the label is persisted at create time, correcting it at the resolution point fixes every projection below.
Traces: lambdamicrovms-image-version-status-and-update#setup#2.

Cause 2 of 5 — UpdateMicrovmImageVersion (same fixture, step `task#4`, HTTP 200).
AWS: Smithy: UpdateMicrovmImageVersion PATCH /2025-09-09/microvm-images/{imageIdentifier}/versions/{imageVersion}; output member `UpdateMicrovmImageVersionResponse$baseImageVersion` (target `Version`) is "The specific version of the base MicroVM image". Recorded behavior only for the value: the status update re-projects the stored version record unchanged, and AWS answered 200 with `baseImageVersion` `1.0` — the same label the create reported; a status change does not re-resolve the base-image pedigree.
Emulator: answers 200 with `$.baseImageVersion` = `2.0`.
Why: a client that reads the pedigree off the update response (the response that confirms its ACTIVE/INACTIVE transition) is given a base release the image was not built on, and the value disagrees with nothing else in the response, so the client cannot detect it.
Fix: same root cause — the stored `base_image_version` on the version record; this operation's handler only projects it.
Traces: lambdamicrovms-image-version-status-and-update#task#4.

Cause 3 of 5 — UpdateMicrovmImage (same fixture, step `task#5`, HTTP 200).
AWS: Smithy: UpdateMicrovmImage PUT /2025-09-09/microvm-images/{imageIdentifier}, @idempotent, documented "Updates the configuration of a MicroVM image and triggers a new version build"; input `baseImageVersion` is optional, output member `UpdateMicrovmImageResponse$baseImageVersion` is "The specific version of the base MicroVM image". Recorded behavior only: the configuration update pinned no `baseImageVersion` and AWS answered 200 with `1.0` on the newly minted version — the same base release the first version carries, i.e. the resolution a new version gets is the same one the create got.
Emulator: answers 200 with `$.baseImageVersion` = `2.0`.
Why: the newly built version's pedigree is misreported, so the two versions of one image are described as sitting on different base releases than AWS says, and a rebuild driven off this response pins the wrong base release.
Fix: same root cause — the shared base-image-release resolution the version-minting path calls; it must agree with what the create resolved for the same base image ARN.
Traces: lambdamicrovms-image-version-status-and-update#task#5.

Cause 4 of 5 — GetMicrovmImageVersion (same fixture, step `task#6`, HTTP 200).
AWS: Smithy: GetMicrovmImageVersion GET /2025-09-09/microvm-images/{imageIdentifier}/versions/{imageVersion}, @readonly; output member `GetMicrovmImageVersionOutput$baseImageVersion` (target `Version`) is "The specific version of the base MicroVM image". Recorded behavior only: the read reports the version's stored pedigree, recorded as `1.0`.
Emulator: answers 200 with `$.baseImageVersion` = `2.0`.
Why: GetMicrovmImageVersion is the authoritative read a client uses to inspect a version; it reports a base release that no managed catalogue entry corresponds to for this image.
Fix: same root cause — the stored value; the read is a pure projection.
Traces: lambdamicrovms-image-version-status-and-update#task#6.

Cause 5 of 5 — ListMicrovmImageVersions (same fixture, step `task#7`, HTTP 200).
AWS: Smithy: ListMicrovmImageVersions GET /2025-09-09/microvm-images/{imageIdentifier}/versions, @readonly, @paginated(items: items); `items` is @required, member shape `MicrovmImageVersionSummary`, whose `baseImageVersion` (target `Version`) is "The specific version of the base MicroVM image". Recorded behavior only: EVERY summary of the image carries the same base-image release label the per-version read reports, recorded as `1.0` for both listed versions.
Emulator: answers 200 with `$.items[0]` and `$.items[1]` both carrying `baseImageVersion` `2.0`. In the compared item the recorded and served summaries agree on every other member (baseImageArn, buildRoleArn, description, codeArtifact, logging, egressNetworkConnectors, cpuConfigurations, resources, imageArn, imageVersion, state FAILED, status INACTIVE, stateReason "The S3 bucket does not exist."); `baseImageVersion` is the only diverging member. (Per-run values in the item — createdAt/updatedAt and the shaped-not-asserted versionStateTimeBucket — are not part of this finding.)
Why: the listing is how a client enumerates an image's versions and picks one to launch or rebuild from; every row misstates the base release, so the mistake is consistent and therefore invisible to a client cross-checking rows against each other.
Fix: same root cause — the per-version stored `base_image_version` the summary projects; the listing itself is correct.
Traces: lambdamicrovms-image-version-status-and-update#task#7.

Related open issues (neither covers this): `20261129T234806Z-lambda-microvms-runmicrovm-mints-microvmid-in-a-form.md` (RunMicrovm microvmId form) and `20261107T201003Z-lambda-microvms-microvm-endpoint-listener-presents-an-untrusted.md` (endpoint TLS certificate).

## Evidence
Replay of trace set simparity-wire-aws-v1 (13 fixtures, 104 steps, 98 passed, 6 diverged). Five mismatch clusters, all service `lambda-microvms`, fixture `lambdamicrovms-image-version-status-and-update`, all on the same JSON member:

1. setup#2 CreateMicrovmImage — expected 201, got 201; `$.baseImageVersion: value_mismatch (expected '1.0', got '2.0')`. divergence_key: service=lambda-microvms|CreateMicrovmImage|status=201->201|keys=$.baseImageVersion
2. task#4 UpdateMicrovmImageVersion — expected 200, got 200; `$.baseImageVersion: value_mismatch (expected '1.0', got '2.0')`. divergence_key: service=lambda-microvms|UpdateMicrovmImageVersion|status=200->200|keys=$.baseImageVersion
3. task#5 UpdateMicrovmImage — expected 200, got 200; `$.baseImageVersion: value_mismatch (expected '1.0', got '2.0')`. divergence_key: service=lambda-microvms|UpdateMicrovmImage|status=200->200|keys=$.baseImageVersion
4. task#6 GetMicrovmImageVersion — expected 200, got 200; `$.baseImageVersion: value_mismatch (expected '1.0', got '2.0')`. divergence_key: service=lambda-microvms|GetMicrovmImageVersion|status=200->200|keys=$.baseImageVersion
5. task#7 ListMicrovmImageVersions — expected 200, got 200; keys `$.items[0],$.items[1]`. Expected item: {..., 'baseImageArn': 'arn:aws:lambda:us-west-2:aws:microvm-image:al2023-1', 'baseImageVersion': '1.0', 'imageVersion': '2.0', 'state': 'FAILED', 'status': 'INACTIVE', 'stateReason': 'The S3 bucket does not exist.'}; served item identical except 'baseImageVersion': '2.0'. divergence_key: service=lambda-microvms|ListMicrovmImageVersions|status=200->200|keys=$.items[0],$.items[1]

No status code, error code or error message diverges — every one of the five responses has the modeled status and shape, and the single wrong member is `baseImageVersion`.

Model evidence (smithy_query on services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/smithy-model/com-amazonaws-lambdamicrovms-lambdamicrovms.json): `baseImageVersion` is an OPTIONAL input of CreateMicrovmImage/UpdateMicrovmImage (target `Version`, @length 1..2048, pattern ^[^\s]+$) and an output member of CreateMicrovmImageResponse, UpdateMicrovmImageResponse, UpdateMicrovmImageVersionResponse, GetMicrovmImageVersionOutput and MicrovmImageVersionSummary, documented "The specific version of the base MicroVM image". `ManagedMicrovmImageVersion` (ListManagedMicrovmImageVersions) publishes only `imageVersion`, `status`, `supportedCpuConfigurations`, `createdAt`, `updatedAt` — it publishes NO release label, so the label the emulator resolves to is not pinned by any passing step of the corpus.

Emulator source: src/ops/create_microvm_image.rs resolves the member with `input.base_image_version.unwrap_or_else(|| store.resolve_base_image_version(&region, &input.base_image_arn, created_at))` (~line 388) and stores it on the `MicrovmImageVersion` (~line 411), which every projection above clones (e.g. ~line 568). src/state.rs declares `MANAGED_BASE_IMAGE_VERSIONS` with two generations of `al2023-1` shipping release labels `2.0` (generation 1, published_at 1790702978629) and `1.0` (generation 0, published_at 1781715610862), and `managed_base_image_release_as_of` picks the newest generation published at or before the instant. The recorded create instant is 1791829806635 ms, which is AFTER 1790702978629, so that rule selects the `2.0` row — while the recording shows AWS reporting `1.0`.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture `lambdamicrovms-image-version-status-and-update` from trace set simparity-wire-aws-v1.
2. Step setup#2: POST /2025-09-09/microvm-images with `baseImageArn` = arn:aws:lambda:<region>:aws:microvm-image:al2023-1, no `baseImageVersion` pinned, plus the fixture's name/buildRoleArn/codeArtifact. Observe 201 with `baseImageVersion` = '2.0'; the recording has '1.0'.
3. Step task#4: PATCH /2025-09-09/microvm-images/{imageIdentifier}/versions/{imageVersion} with a `status` change. Observe 200 with `baseImageVersion` = '2.0'.
4. Step task#5: PUT /2025-09-09/microvm-images/{imageIdentifier} with the revised configuration and no `baseImageVersion`. Observe 200 with `baseImageVersion` = '2.0'.
5. Step task#6: GET /2025-09-09/microvm-images/{imageIdentifier}/versions/{imageVersion}. Observe 200 with `baseImageVersion` = '2.0'.
6. Step task#7: GET /2025-09-09/microvm-images/{imageIdentifier}/versions. Observe 200 with `items[0].baseImageVersion` and `items[1].baseImageVersion` both '2.0'.
7. After fixing the base-image-release resolution, re-replay all five steps (setup#2, task#4, task#5, task#6, task#7) — the create is what writes the value the other four project, so only re-running all five confirms the fix.
