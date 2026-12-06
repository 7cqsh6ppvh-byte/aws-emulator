// SPDX-License-Identifier: CC0-1.0

//! WHY this service does not reword the `x-amzn-errortype` response header.
//!
//! A `restJson1` client resolves a failure's error SHAPE from that header, and the
//! framework's renderers write the modelled shape's own name into it — the name every SDK
//! resolves the shape from, and the one this model declares for each of this service's error
//! shapes (`smithy_query(query="shape",shape="ResourceNotFoundException,ValidationException",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`).
//! That is what this service answers with, on every surface, and nothing in this crate
//! overrides it.
//!
//! It is written down here because the question has been asked of this service and has no
//! answer available in this checkout. A replay of the recorded tagging refusals reports this
//! header as differing from the recording while WITHHOLDING the recorded value (it is
//! reported only as a shape, never as a value), and the model states no serialized form for
//! the header at all — it states the shape NAMES, which is what the renderer writes. Several
//! other services of this emulator do carry a qualified form on their own wire, each pinned
//! by a recorded value its fixer could read
//! (`service_common::error_type_locator`, and `SHAPE_NAMESPACE` in
//! `services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/src/service/error_type_locator.rs`);
//! until a recording for THIS service states the form it carries, there is nothing here to
//! derive one from, and a form chosen without one would be an invented wire fact rather than
//! an emulated one. A fixer holding that recorded value adds the qualification through the
//! shared wrappers in that module — not through a second mechanism written here.
