Issue-Source: trace-sweep-divergence
Issue-Trace: braket-search-and-inspect-devices
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: braket-search-and-inspect-devices
Issue-Shape-Id: com.amazonaws.braket#Braket
Issue-Key: braket|GetDevice|2xx->2xx|$.deviceCapabilities
Issue-Commit: 86958af9bcc2d99243150b3bbb8351bdac8d4053

# Braket GetDevice deviceCapabilities publishes an un-fingerprinted deviceDocumentation.imageUrl

> _Note: this issue was identified against the code base at commit `86958af9bcc2d99243150b3bbb8351bdac8d4053`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDevice

## Description
Cause 1 of 1: GetDevice on the Amazon Braket state-vector simulator (arn:aws:braket:::device/quantum-simulator/amazon/sv1) answers HTTP 200, as recorded, but the deviceCapabilities JSON document it carries is still not byte-equal to the document Amazon Braket publishes for that catalog row. Replay reports `$.deviceCapabilities: value_mismatch` with expected status 200 and actual status 200: the envelope, the status, every other output member, the whole `service` section apart from one URL, the `action` entries, the pragma lists and the paradigm section now agree. The ONE remaining value-level delta is `service.deviceDocumentation.imageUrl`, which the emulator publishes WITHOUT the asset content-fingerprint segment the published catalog entry carries.

AWS: Smithy (services/service-com-amazonaws-braket-braket/smithy-model/com-amazonaws-braket-braket.json) models GetDevice as GET /device/{deviceArn} -> GetDeviceResponse, whose `deviceCapabilities` member is a **required** `JsonValue` with `@mediaType("application/json")`; its documentation says only "Details about the capabilities of the device", so the document's CONTENT is **recorded behavior only**. The recorded 200 response is a Braket device-capability document (the `service` section declaring braketSchemaHeader.name = braket.device_schema.device_service_properties, version "1") in which `service.deviceDocumentation.imageUrl` is the catalog row's published asset URL, and that URL carries the asset's content-fingerprint segment between the asset's name and its `.png` extension — `https://d1.awsstatic.com/about-aws/whats-new/lpm-assets/services/SiteMerch_Qx_Editorial-reInvent.<asset-fingerprint>.png`. The fixed text of that URL is the host, the asset path, the asset name and the extension; the variable part is the fingerprint segment, which is a property OF THE PUBLISHED CATALOG ROW (identical for every caller, every account and every run — it is not a per-run, per-environment or per-account value, and it changes only when AWS republishes the asset). The requirement is therefore that a device row publish the catalog's `imageUrl` verbatim, fingerprint segment included, rather than a path reassembled from the asset's bare name. No error code or message is involved: both sides are 200 successes.

Emulator: the document is not stored, it is GENERATED per request from the fixed device catalog in `crate::state` (`DEVICE_SEEDS` -> `capabilities_document`), and GetDevice returns that string verbatim. The SV1 seed row carries `image_url: "https://d1.awsstatic.com/about-aws/whats-new/lpm-assets/services/SiteMerch_Qx_Editorial-reInvent.png"` — the bare asset path, no fingerprint segment — above a comment that explicitly decides to omit it on the grounds that the digest is "taken over bytes this emulator neither serves nor holds". `capabilities_document()` copies `seed.image_url` straight into `service.deviceDocumentation.imageUrl`, so the emitted document differs from the recorded one in exactly that member. (The two other deltas the resolved issue 20261128T191634Z-braket-getdevice-devicecapabilities-diverges-from-the-published-device.md reported alongside it — the alphabetical `braket_noise_*` ordering in `forbiddenPragmas`, and the missing sixth `selection` entry in `forbiddenArrayOperations` — ARE corrected in this checkout: NOISE_PRAGMAS is now in published order and FORBIDDEN_ARRAY_OPERATIONS carries `selection`. The imageUrl delta survived that fix, which is why the step still mismatches.)

Why: `deviceCapabilities` is the published catalog document a Braket client deserialises — the Braket SDK and the console surface `deviceDocumentation.imageUrl` to users, and catalog caches and device-inventory syncs diff the document. A client given the un-fingerprinted path resolves a different (or missing) asset, and any consumer that compares or diffs the capability document against the published one sees a catalog entry that differs from AWS's on every read, i.e. a change nobody made.

Fix: the Braket device-inventory STATE and its capability-document builder, not the GetDevice handler — the handler returns the stored `device.device_capabilities` unchanged and is correct. The per-device `image_url` field of the seeded catalog row must carry the published URL as published (fingerprint segment included), and `capabilities_document` must keep copying it verbatim rather than composing an asset path; a row whose published asset URL carries no fingerprint keeps its plain path.

Traces: fixture `braket-search-and-inspect-devices`, step `task#2` (GetDevice on the SV1 simulator) — the only replayed step that reads this document.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator up; /__admin/health answered 200 and the :36611 data listener accepts): 39 steps total, 37 passed, 2 mismatched, 0 errored, 0 blocked, score 94.9%, 1 reported divergence cluster (the other mismatched step is already owned/filed and is skipped).

Cluster: fixture `braket-search-and-inspect-devices`, step `task#2`, operation GetDevice, service braket, verdict mismatch, expected_status 200, actual_status 200, affected_count 1 (`braket-search-and-inspect-devices#task#2`).
  divergence_key: `service=braket|GetDevice|status=200->200|keys=$.deviceCapabilities`
  detail: `$.deviceCapabilities: value_mismatch`

Expected (recorded) document, as the replay printed it (prefix, fingerprint shown as <asset-fingerprint>):
`{"service": {"braketSchemaHeader": {"name": "braket.device_schema.device_service_properties", "version": "1"}, "executionWindows": [{"executionDay": "Everyday", "windowStartHour": "00:00:00", "windowEndHour": "23:59:59"}], "shotsRange": [0, 100000], "deviceCost": {"price": 0.075, "unit": "minute"}, "deviceDocumentation": {"imageUrl": "https://d1.awsstatic.com/about-aws/whats-new/lpm-assets/services/SiteMerch_Qx_Editorial-reInvent.<asset-fingerprint>.png", "summary": "Amazon Braket state vector simulator", "externalDocumentationUrl": "https://docs.aws.amazon.com/braket/latest/developerguide/braket-devices.html#choose-a-simulator"}, "updatedAt": "2022-06-22T10:18:00"}, "action": {"braket.ir.openqasm.program": {"version": ["1.0"], "actionType": "braket.ir.openqasm.program", "supportedOperations": [... "z", "zz", "gpi", "gpi2", "ms"], "supportedPragmas": ["braket_unitary_matrix", "braket_basis_rotation", "braket_result_type_sample", ...], "forbiddenPragmas": ["braket_result_type_state_vector", "braket_result_type_density_matrix", "braket_noise_amplitude_damping", "braket_noise_bit_flip", "braket_noise_depolarizing", "braket_noise_kraus", "braket_noise_pauli_channel", "braket_noise_generalized_amplitude_damping", "braket_noise_phase_flip", "braket_noise_phase_damping", "braket_noise_two_qubit_dephasing", "braket_noise_two_qubit_depolarizing"], "maximumQubitArrays": 1, "maximumClassicalArrays": 1, "forbiddenArrayOperations": ["concatenation", "negativeIndex", "range", "rangeWithStep", "slicing", "sel…` (the replay detail is clipped there; the recorded sixth entry is the `selection` form).

Actual, as the emulator generates it in this checkout:
* services/service-com-amazonaws-braket-braket/src/state.rs:1260 — the SV1 `DeviceSeed` row (`arn: "arn:aws:braket:::device/quantum-simulator/amazon/sv1"`) sets `image_url: "https://d1.awsstatic.com/about-aws/whats-new/lpm-assets/services/SiteMerch_Qx_Editorial-reInvent.png"`, with the comment at lines 1255-1259 stating the fingerprint is deliberately omitted because the digest is over bytes the emulator does not hold.
* services/service-com-amazonaws-braket-braket/src/state.rs:1639-1665 — `capabilities_document()` copies `seed.image_url` straight into `service.deviceDocumentation.imageUrl`.
* services/service-com-amazonaws-braket-braket/src/ops/get_device.rs:241-250 — `GetDevice::handle` returns `device.device_capabilities` verbatim, so nothing in the handler alters the document.

Corroboration that the other two previously-reported deltas are no longer the cause: services/service-com-amazonaws-braket-braket/src/state.rs:979-990 now lists NOISE_PRAGMAS in the published (non-alphabetical) order `amplitude_damping, bit_flip, depolarizing, kraus, pauli_channel, …`, and lines 954-961 now carry six FORBIDDEN_ARRAY_OPERATIONS entries ending in `selection`, both matching the recording. The `service` section's shotsRange [0, 100000], deviceCost {0.075, "minute"}, updatedAt 2022-06-22T10:18:00, the `#choose-a-simulator` anchor, `supportedOperations` (GATE_MODEL_OPERATIONS, ending gpi/gpi2/ms) and the top-level section order all match the emulator and are not part of this finding.

Not covered by an open issue: the only open braket issue, 20261119T014646Z-braket-204-no-content-answers-omit-the-content.md, is the 204 `content-length` framing fault on TagResource/UntagResource and does not touch this document. The issues that previously carried this replay key (20261124T121559Z-… and 20261128T191634Z-…) are RESOLVED, and a resolved issue covers nothing; replay reports this cluster with empty `owned_by` and empty `stub_path`.

## Steps to Reproduce
1. git clone the repository and boot the emulator built from that checkout.
2. Replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus).
3. Fixture `braket-search-and-inspect-devices`, step `task#2`: GET /device/arn%3Aaws%3Abraket%3A%3A%3Adevice%2Fquantum-simulator%2Famazon%2Fsv1 (GetDevice on the Amazon Braket state-vector simulator). boto3 equivalent: `braket.get_device(deviceArn="arn:aws:braket:::device/quantum-simulator/amazon/sv1")`.
4. The response is 200, as recorded. Parse the `deviceCapabilities` member (a JSON string) and read `service.deviceDocumentation.imageUrl`.
5. Observe the emulator serves `https://d1.awsstatic.com/about-aws/whats-new/lpm-assets/services/SiteMerch_Qx_Editorial-reInvent.png`, where the recorded catalog entry publishes the same asset URL with its content-fingerprint segment before the `.png` extension — so the whole document compares unequal (`$.deviceCapabilities: value_mismatch`).
6. Re-replay `braket-search-and-inspect-devices#task#2` to confirm a fix: the step must pass with the document equal, member for member, to the recorded one.
