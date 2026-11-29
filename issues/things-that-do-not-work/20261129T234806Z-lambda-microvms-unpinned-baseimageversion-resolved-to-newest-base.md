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
Issue-Commit: 126b773721e3b56e1f1b8b765fcdcac75db07ca9

# lambda-microvms unpinned baseImageVersion resolved to newest base-image release

> _Note: this issue was identified against the code base at commit `126b773721e3b56e1f1b8b765fcdcac75db07ca9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMicrovmImage

## Description
FIVE causes, all one root fault: the base-image PEDIGREE (`baseImageVersion`) this emulator records for an image version whose create pinned no `baseImageVersion` is the release label of the NEWEST generation its managed base-image catalogue publishes, instead of the label AWS records for that base image. The wrong label is written once onto the version record, so every operation that reports a version repeats it. One fix (the resolution of an unpinned pedigree) closes all five, but all five must be re-replayed: each is a separate response that carries the value.

Cause 1 of 5: CreateMicrovmImage (fixture lambdamicrovms-image-version-status-and-update, step setup#2, HTTP 201 both sides).
AWS: Smithy CreateMicrovmImage$baseImageVersion is an OPTIONAL input member (target Version, @length 1..2048, pattern ^[^\s]+$) documented "The specific version of the base MicroVM image to use", and `baseImageVersion` is echoed on CreateMicrovmImageResponse (same target/constraints). The model fixes NO default, so this is recorded behavior only: for a create against the Lambda-managed base image `arn:aws:lambda:<region>:aws:microvm-image:al2023-1` that pins no `baseImageVersion`, the recorded 201 carries baseImageVersion "1.0". The label is a `major.minor` release label of the base image, not the plain integer generation counter ListManagedMicrovmImageVersions serves as `imageVersion`.
Emulator: returns baseImageVersion "2.0" — the release label of the newest catalogue generation as of the request instant.
Why: a client that reads back which base-image release its build sits on (to decide whether to rebuild, to pin a reproducible build, or to key a cache on the pedigree) is told a release AWS never placed the build on, and a rebuild pinned on the reported label produces a different image than the original.
Fix: the base-image pedigree resolution behind CreateMicrovmImage's handler and the catalogue table it reads in this service's state — the unpinned pedigree must resolve to the label AWS records for the named base image, and the release labels the catalogue table carries per generation must be the ones AWS publishes. A pinned `baseImageVersion` is still recorded verbatim (that path is unaffected).

Cause 2 of 5: UpdateMicrovmImageVersion (same fixture, step task#4, HTTP 200 both sides). AWS: UpdateMicrovmImageVersionResponse$baseImageVersion reports the pedigree stored on the addressed version; recorded response carries "1.0". Emulator: "2.0". Why/Fix: as cause 1 — this operation sets `status` only and must echo the stored pedigree unchanged.

Cause 3 of 5: UpdateMicrovmImage (same fixture, step task#5, HTTP 200 both sides). AWS: the configuration update mints a further version of the image and reports its pedigree; recorded response carries baseImageVersion "1.0" for an update that pins none. Emulator: "2.0". Why/Fix: as cause 1 — the newly minted version's unpinned pedigree is resolved by the same code path, so an update repeats the create's error.

Cause 4 of 5: GetMicrovmImageVersion (same fixture, step task#6, HTTP 200 both sides). AWS: GetMicrovmImageVersionOutput$baseImageVersion reports the pedigree persisted on the version; recorded "1.0". Emulator: "2.0". Why/Fix: as cause 1 — a read must return the stored value, so this is the stored value being wrong rather than a serializer fault.

Cause 5 of 5: ListMicrovmImageVersions (same fixture, step task#7, HTTP 200 both sides). AWS: ListMicrovmImageVersionsOutput$items carries one MicrovmImageVersionSummary per version, each with its own `baseImageVersion`; the recorded page reports "1.0" on both rows (the row for imageVersion "2.0" and the row for the first version). Emulator: both rows carry "2.0". The replay reports the whole `$.items[0]`/`$.items[1]` objects as the diverging keys because the comparison is per item; within each item the diverging member is `baseImageVersion` (the recording's explicit nulls for unset members — additionalOsCapabilities, environmentVariables, hooks, kmsKeyArn, tags — are accepted as absent elsewhere in the same fixture, e.g. cause 4, which flagged `$.baseImageVersion` alone). Why/Fix: as cause 1.

Note: the open issue 20261129T015638Z-lambda-microvms-managed-base-image-version-catalogue-publishes concerns a DIFFERENT member of the same managed base-image catalogue (the CPU architectures a generation publishes) and does not cover the release label an unpinned build is resolved to; it carries no replay key for any of the five steps above.

## Evidence
Replay of trace set simparity-wire-aws-v1 (score 91.3%, 9/104 steps diverged) reports five mismatch clusters on service lambda-microvms, all in fixture lambdamicrovms-image-version-status-and-update, all with matching HTTP status:
- setup#2 CreateMicrovmImage, 201 -> 201: "$.baseImageVersion: value_mismatch (expected '1.0', got '2.0')"
- task#4 UpdateMicrovmImageVersion, 200 -> 200: "$.baseImageVersion: value_mismatch (expected '1.0', got '2.0')"
- task#5 UpdateMicrovmImage, 200 -> 200: "$.baseImageVersion: value_mismatch (expected '1.0', got '2.0')"
- task#6 GetMicrovmImageVersion, 200 -> 200: "$.baseImageVersion: value_mismatch (expected '1.0', got '2.0')"
- task#7 ListMicrovmImageVersions, 200 -> 200: "$.items[0]: missing" — expected item {... 'baseImageArn': 'arn:aws:lambda:us-west-2:aws:microvm-image:al2023-1', 'baseImageVersion': '1.0', 'imageVersion': '2.0' ...} vs actual item with the same baseImageArn and imageVersion but 'baseImageVersion': '2.0'; keys reported as $.items[0],$.items[1].

No status, error code or error message diverges in any of the five; only the base-image release label does. Expected (AWS, recorded): baseImageVersion "1.0" for a build on al2023-1 that pins none. Actual (emulator): "2.0" on the create and on every subsequent read of the same version.

Source of the emulator value (file/line citations only, no patch): services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/src/ops/create_microvm_image.rs:388-390 resolves an absent input member via store.resolve_base_image_version(...); services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/src/state.rs:754-756 (latest_managed_base_image_version_label -> managed_base_image_release_as_of(id, now)) and state.rs:631-649 (MANAGED_BASE_IMAGE_VERSIONS: generation "1" of al2023-1 ships release "2.0", generation "0" ships "1.0"), so the as-of-now resolution yields "2.0".

## Steps to Reproduce
1. Boot the emulator and replay fixture lambdamicrovms-image-version-status-and-update of trace set simparity-wire-aws-v1 (replay_wire_corpus).
2. Equivalently, by hand against the lambda-microvms endpoint:
   a. POST /2025-09-09/microvm-images with baseImageArn=arn:aws:lambda:<region>:aws:microvm-image:al2023-1, a buildRoleArn, a codeArtifact and a name, and NO baseImageVersion member. Observe `baseImageVersion` in the 201 body: the emulator reports "2.0", the recording reports "1.0".
   b. Wait for the build to settle, then PATCH /2025-09-09/microvm-images/{imageIdentifier}/versions/{imageVersion} with a status, PUT /2025-09-09/microvm-images/{imageIdentifier} (a configuration update, again pinning no baseImageVersion), GET /2025-09-09/microvm-images/{imageIdentifier}/versions/{imageVersion} and GET /2025-09-09/microvm-images/{imageIdentifier}/versions.
   c. Every one of those responses repeats baseImageVersion "2.0" where the recording carries "1.0" (the listing on every row of the page).
3. A create that DOES pin baseImageVersion is recorded verbatim and must stay that way after the fix.
