// SPDX-License-Identifier: CC0-1.0

/// This service's own Smithy model: the file this crate is generated from, and the one
/// `service::validation` and `state::payload_size` read their facts out of.
const MODEL: &str = "smithy-model/com-amazonaws-sfn-awsstepfunctions.json";

fn main() {
    emulator_core_build_support::generate("com_amazonaws_sfn_awsstepfunctions", MODEL, "src");
    // The copy the crate embeds carries the facts this crate reads: the examples, the
    // external links and the code generator's test cases have no reader here, and embedding
    // them would put text no served request consults into every binary this crate is linked
    // into. A shape's or member's own `documentation` DOES have a reader
    // (`state::payload_size` reads the unit a `@length` bound counts in off that sentence),
    // so that entry stays.
    smithy_model_embed::embed_wire_facts_and_documentation(std::path::Path::new(MODEL));
}
