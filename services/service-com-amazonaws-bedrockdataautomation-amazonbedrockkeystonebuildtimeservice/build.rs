// SPDX-License-Identifier: CC0-1.0

/// This service's own Smithy model: the file this crate is generated from, and the one
/// `service::validation` reads its `@sensitive` members and its shape graph out of.
const MODEL: &str =
    "smithy-model/com-amazonaws-bedrockdataautomation-amazonbedrockkeystonebuildtimeservice.json";

fn main() {
    emulator_core_build_support::generate(
        "com_amazonaws_bedrockdataautomation_amazonbedrockkeystonebuildtimeservice",
        MODEL,
        "src",
    );
    // The copy the crate embeds carries the model's WIRE FACTS: the entries that are prose
    // for a human reader of the API, and the ones that are test material for a code
    // generator, have no reader here, and embedding them would put megabytes of text no
    // served request consults into every binary this crate is linked into.
    smithy_model_embed::embed_wire_facts(std::path::Path::new(MODEL));
}
