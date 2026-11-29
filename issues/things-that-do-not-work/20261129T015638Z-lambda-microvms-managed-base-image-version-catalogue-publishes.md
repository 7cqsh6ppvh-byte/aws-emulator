Issue-Source: trace-sweep-divergence
Issue-Trace: lambdamicrovms-managed-image-catalog
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambdamicrovms-managed-image-catalog
Issue-Shape-Id: com.amazonaws.lambdamicrovms#LambdaMicrovms
Issue-Key: lambda-microvms|ListManagedMicrovmImageVersions|2xx->2xx|$.items[*]
Issue-Commit: 7042c264aa3b603187531e209351381f28d09a03

# lambda-microvms managed base-image version catalogue publishes every modelled CPU architecture instead of the architectures AWS publishes

> _Note: this issue was identified against the code base at commit `7042c264aa3b603187531e209351381f28d09a03`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListManagedMicrovmImageVersions

## Description
ONE root cause, observed on replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up true, "/__admin/health answered 200 and the :41349 data listener accepts"; 13 fixtures replayed, 104 steps, 96 passed, 8 mismatched, 0 errored, 0 blocked, score 92.3%, 8 divergence clusters, bootstrap_signal false). The replay reports this cluster with an EMPTY stub_path and an EMPTY owned_by, so no filed issue carries its replay key. It is the lambda-microvms-token half of the same catalogue defect the companion issue filed for service token "lambda" describes on fixture lambda-microvms-managed-images-catalog#task#2; the two are filed separately because an issue carries one service token.

Cause 1 of 1: every generation of the AWS-managed MicroVM base image is published as supporting EVERY architecture this API models, instead of the architecture set AWS actually publishes for that base image.

Fixture lambdamicrovms-managed-image-catalog, step task#2 (ListManagedMicrovmImageVersions, HTTP 200 on both sides, affected_count 1).

AWS: Smithy ListManagedMicrovmImageVersions is GET /2025-09-09/managed-microvm-images/{imageIdentifier}/versions -> 200, @readonly, @paginated(items=items); output items is @required ManagedMicrovmImageVersionList of ManagedMicrovmImageVersion, whose supportedCpuConfigurations is an optional CpuConfigurationList of CpuConfiguration{architecture @required Architecture}, and Architecture is an enum with values ARM_64 and X86_64. Errors: AccessDeniedException 403, InternalServerException 500, ResourceNotFoundException 404, ThrottlingException 429, ValidationException 400. The model does NOT bind an architecture set to any particular managed image — that is per-image published catalogue metadata — so this is recorded behavior only: for the AWS-managed base image arn:aws:lambda:us-west-2:aws:microvm-image:al2023-1 the recording reports supportedCpuConfigurations as exactly [{'architecture': 'ARM_64'}] for BOTH published generations ('1' and '0'). The requirement is that a row report the architecture set the NAMED base-image generation actually publishes.

Emulator: the step answers 200 and every row carries one architecture too many. Replay detail: "$.items[0]: missing (expected {... 'imageVersion': '1', 'status': 'AVAILABLE', 'supportedCpuConfigurations': [{'architecture': 'ARM_64'}] ...}, got {... 'supportedCpuConfigurations': [{'architecture': 'ARM_64'}, {'architecture': 'X86_64'}], 'createdAt': 1790702978.629, 'updatedAt': 1790702978.629})" and the same for $.items[1] (generation '0'). Every other member of both rows (imageArn, imageVersion, status AVAILABLE, the publication instants) matches, so the ONLY diverging member is supportedCpuConfigurations, by the extra X86_64 entry on each row. The value is catalogue data, not a handler choice: MANAGED_BASE_IMAGE_VERSIONS (services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/src/state.rs:629-635) records both al2023-1 generations with ARCHITECTURE_VALUES — the full value list of the modelled Architecture enum — as their supported-architecture column, and the table's doc comment states that intent outright ("the catalogue's images support every architecture this API models (ARCHITECTURE_VALUES...)", state.rs:607-610). managed_base_image_supported_architectures (state.rs:667-679) projects that column into CpuConfiguration structures, and the handler copies it verbatim (ops/list_managed_microvm_image_versions.rs:262-267), so the projection is faithful and the wrong SET enters upstream of it.

Why: supportedCpuConfigurations is how a client picks a base image and generation for the architecture it will build and run on — the reason the managed catalogue is discovered before CreateMicrovmImage. A client that filters the catalogue for X86_64 is offered al2023-1 on x86 in emulation and builds or runs on an architecture AWS never publishes for it; an architecture-compatibility gate or a capability snapshot that diffs the catalogue records a capability that does not exist, so the branch that would select another base image (or refuse) is never exercised. The failure surfaces only live.

Fix: the managed base-image catalogue data in the service state — the architecture column of MANAGED_BASE_IMAGE_VERSIONS, which managed_base_image_supported_architectures projects — must publish the architecture set AWS publishes for the named base-image generation rather than the modelled enum's value list, held per (image id, generation) in that one table so the version listing, the image-level catalogue listing and the base-image resolution cannot disagree. Do NOT filter inside the ListManagedMicrovmImageVersions projection: it is a faithful echo, and rewriting it there would split one published capability into several answers.

Traces: lambdamicrovms-managed-image-catalog#task#2 (ListManagedMicrovmImageVersions, 200 vs 200).

Related, NOT covering this cause: open 20261125T223148Z-lambda-microvms-mints-a-microvmid-form-and-resolves.md owns the microvmId form and the unpinned baseImageVersion resolution of the same table's RELEASE column, and this replay reports THIS cluster with an empty owned_by, so closing it re-replays nothing here. The resolved issues 20261111T173255Z-lambda-microvms-managed-base-image-catalogue-reports-emulator.md (the same table's publication instants) and 20261030T024426Z-lambda-microvms-managed-microvm-image-catalog-is-synthesized.md cover nothing: the architecture set is live on this checkout.

Not claimed: the recorded createdAt/updatedAt instants are recorded as shaped, non-asserted values for these rows and already match; the emulator's loopback host and ephemeral port are per-run values.

## Evidence
Wire replay of trace set simparity-wire-aws-v1 (emulator_up true, emulator_detail "/__admin/health answered 200 and the :41349 data listener accepts"; fixtures_replayed 13, steps_total 104, steps_passed 96, steps_mismatched 8, steps_errored 0, steps_blocked 0, not_implemented 0, divergence_count 8, score_pct 92.3, bootstrap_signal false). Expected = recorded AWS response, Actual = emulator response.

Cluster: fixture_id lambdamicrovms-managed-image-catalog, step_key task#2, service lambda-microvms, operation ListManagedMicrovmImageVersions, verdict mismatch, expected_status 200, actual_status 200, affected ['lambdamicrovms-managed-image-catalog#task#2'] (affected_count 1), stub_path EMPTY, owned_by EMPTY.
divergence_key: service=lambda-microvms|ListManagedMicrovmImageVersions|status=200->200|keys=$.items[0],$.items[1]
detail:
  $.items[0]: missing (expected {'createdAt': '<shaped-not-asserted>', 'imageArn': 'arn:aws:lambda:us-west-2:aws:microvm-image:al2023-1', 'imageVersion': '1', 'status': 'AVAILABLE', 'supportedCpuConfigurations': [{'architecture': 'ARM_64'}], 'updatedAt': '<shaped-not-asserted>'}, got {'imageArn': 'arn:aws:lambda:us-west-2:aws:microvm-image:al2023-1', 'imageVersion': '1', 'status': 'AVAILABLE', 'supportedCpuConfigurations': [{'architecture': 'ARM_64'}, {'architecture': 'X86_64'}], 'createdAt': 1790702978.629, 'updatedAt': 1790702978.629})
  $.items[1]: missing (expected {'createdAt': '<shaped-not-asserted>', 'imageArn': 'arn:aws:lambda:us-west-2:aws:microvm-image:al2023-1', 'imageVersion': '0', 'status': 'AVAILABLE', 'supportedCpuConfigurations': [{'architecture': 'ARM_64'}], 'updatedAt': '<shaped-not-asserted>'}, got {'imageArn': 'arn:aws:lambda:us-west-2:aws:microvm-image:al2023-1', 'imageVersion': '0', 'status': 'AVAILABLE', 'supportedCpuConfigurations': [{'architecture': 'ARM_64'}, {'architecture': 'X86_64'}], 'createdAt': 1781715610.862, 'updatedAt': 1781715610.862})

The rows are reported whole because a list element cannot be matched; member by member, imageArn, imageVersion, status and both publication instants agree on both rows, and supportedCpuConfigurations is the only member that differs — expected [{'architecture': 'ARM_64'}], served [{'architecture': 'ARM_64'}, {'architecture': 'X86_64'}]. The identical cluster is reported for the other catalogue fixture under service token "lambda" (lambda-microvms-managed-images-catalog#task#2), which is filed as its own issue.

Model grounding (services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/smithy-model/com-amazonaws-lambdamicrovms-lambdamicrovms.json, restJson1, sigv4):
- ListManagedMicrovmImageVersions — GET /2025-09-09/managed-microvm-images/{imageIdentifier}/versions -> 200, @readonly, @paginated(inputToken nextToken, outputToken nextToken, pageSize maxResults, items items); input imageIdentifier @required MicrovmImageIdentifier @httpLabel @length 1..256, maxResults @httpQuery @range 1..50, nextToken @httpQuery; output items @required ManagedMicrovmImageVersionList, nextToken String.
- ManagedMicrovmImageVersion — imageArn @required NonBlankString @length 1..2048 pattern ^[^\s]+$, imageVersion @required NonBlankString, status ManagedMicrovmImageVersionStatus (AVAILABLE|DEPRECATED|RECALLED), supportedCpuConfigurations CpuConfigurationList, createdAt @required Timestamp, updatedAt Timestamp.
- CpuConfiguration — architecture @required Architecture; Architecture enum values: ARM_64, X86_64. No trait binds an architecture set to a particular managed image.

Code sightings (orientation only, this checkout):
- src/state.rs:629-635 — MANAGED_BASE_IMAGE_VERSIONS: ("al2023-1", "1", "2.0", 1_790_702_978_629, ARCHITECTURE_VALUES) and ("al2023-1", "0", "1.0", 1_781_715_610_862, ARCHITECTURE_VALUES).
- src/state.rs:607-610 — the table's doc: "the catalogue's images support every architecture this API models (ARCHITECTURE_VALUES ...)".
- src/state.rs:667-679 — managed_base_image_supported_architectures projects that column per (image id, generation).
- src/ops/list_managed_microvm_image_versions.rs:262-267 — the handler copies entry.supported_cpu_configurations verbatim into each row.

## Steps to Reproduce
1. Boot the emulator from this checkout; mvm = client('lambda-microvms') against the data listener.
2. base = ListManagedMicrovmImages()['items'][0]['imageArn']  (arn:aws:lambda:<region>:aws:microvm-image:al2023-1).
3. rows = ListManagedMicrovmImageVersions(imageIdentifier=base)['items'] — two rows, generations '1' and '0'.
4. Inspect [r['supportedCpuConfigurations'] for r in rows]:
   AWS: exactly the architecture set that generation publishes — for this base image, the single entry [{'architecture': 'ARM_64'}] on every row.
   Emulator: [{'architecture': 'ARM_64'}, {'architecture': 'X86_64'}] on every row, for every generation and every managed base image, because the catalogue's architecture column is the modelled Architecture enum's value list.
5. Assert the SET per (base image id, generation), not one run's ordering.
6. Re-replay fixture lambdamicrovms-managed-image-catalog step task#2 — both $.items rows must match including supportedCpuConfigurations — and re-replay lambda-microvms-managed-images-catalog#task#2 (the same catalogue read under the "lambda" service token, filed as the companion issue) plus the ListManagedMicrovmImages steps of both fixtures, which currently pass: the image-level entry and the version rows read the one table and must not be made to disagree.
7. Do NOT attempt to reproduce the recorded createdAt/updatedAt literals: the corpus records them as shaped, non-asserted values and the emulator already matches them.
