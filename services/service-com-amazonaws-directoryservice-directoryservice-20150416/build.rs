// SPDX-License-Identifier: CC0-1.0

/// This service's own Smithy model: the file this crate is generated from, and the one
/// `service::stated_element_sets` reads its `@required` members out of.
const MODEL: &str = "smithy-model/com-amazonaws-directoryservice-directoryservice-20150416.json";

fn main() {
    emulator_core_build_support::generate(
        "com_amazonaws_directoryservice_directoryservice_20150416",
        MODEL,
        "src",
    );
    // The copy the crate embeds carries the model's WIRE FACTS: the entries that are prose
    // for a human reader of the API, and the ones that are test material for a code
    // generator, have no reader here, and embedding them would put megabytes of text no
    // served request consults into every binary this crate is linked into.
    smithy_model_embed::embed_wire_facts(std::path::Path::new(MODEL));
}
