// SPDX-License-Identifier: CC0-1.0

//! What a bundle an asset's content arrives as says about the asset itself.
//!
//! A skill is a BUNDLE: an entry point beside the reference files it points at, and
//! the entry point carries the skill's own description as a YAML front-matter block.
//! So a create that supplies the bundle has already named the skill, and the name is
//! read out of the bundle here rather than required of the request a second time.
//!
//! Reading YAML is the `yaml-rust2` crate's job; what this module owns is WHERE the
//! description lives (the entry point, and the front-matter block at the head of it)
//! and WHICH member of it names the item.

use std::collections::BTreeMap;

use super::{body_content, AssetFileRecord};

/// The file a skill bundle's entry point is stored at: the document that describes
/// the skill and points at the reference files beside it.
pub const SKILL_BUNDLE_ENTRY_POINT: &str = "SKILL.md";

/// The front-matter member that names the item the bundle describes, and the
/// metadata member the item carries that name as.
pub const BUNDLE_NAME_MEMBER: &str = "name";

/// The line that opens and closes a front-matter block at the head of a document.
const FRONT_MATTER_FENCE: &str = "---";

/// The longest front-matter block this service reads out of a bundle's entry point.
///
/// CHOSEN: the entry point is caller content, so the block the YAML reader is handed
/// is bounded rather than however many bytes the file happens to carry ahead of its
/// closing fence. Far above any plausible description of an item, while the work one
/// bundle can ask for stays bounded.
const MAX_FRONT_MATTER_BYTES: usize = 4096;

/// The name the bundle `files` describes its item by, when it carries one.
///
/// The entry point's front matter is the item's own description, so the name is the
/// `name` member of it. A bundle with no entry point, an entry point with no front
/// matter, a block that is not a set of members, or one that names no `name` describes
/// no name: `None`, and nothing is invented for it.
pub fn bundle_described_name(files: &BTreeMap<String, AssetFileRecord>) -> Option<String> {
    let entry_point = files.get(SKILL_BUNDLE_ENTRY_POINT)?;
    let text = std::str::from_utf8(body_content(&entry_point.body)).ok()?;
    let name = front_matter_member(text, BUNDLE_NAME_MEMBER)?;
    (!name.is_empty()).then_some(name)
}

/// The value `member` takes in the front-matter block at the head of `document`, when
/// the document opens with one and it names that member as a scalar.
///
/// A front-matter block is the text between a fence line at the very head of the
/// document and the next fence line, and it is YAML, so it is read with this tree's
/// YAML reader rather than scanned for the member by hand. What reaches that reader is
/// bounded twice: to [`MAX_FRONT_MATTER_BYTES`] of text, and to a block that carries no
/// ALIAS ([`block_uses_aliases`]), so a small block cannot expand into this process.
fn front_matter_member(document: &str, member: &str) -> Option<String> {
    let after_fence = document.strip_prefix(FRONT_MATTER_FENCE)?;
    let rest = after_fence
        .strip_prefix("\r\n")
        .or_else(|| after_fence.strip_prefix('\n'))?;
    let mut block = String::new();
    for line in rest
        .lines()
        .take_while(|line| line.trim_end() != FRONT_MATTER_FENCE)
    {
        if block.len().saturating_add(line.len()) > MAX_FRONT_MATTER_BYTES {
            return None;
        }
        block.push_str(line);
        block.push('\n');
    }
    if block_uses_aliases(&block) {
        return None;
    }
    let documents = ::yaml_rust2::YamlLoader::load_from_str(&block).ok()?;
    let described = documents.first()?.as_hash()?;
    let value = described.get(&::yaml_rust2::Yaml::String(member.to_string()))?;
    match value {
        ::yaml_rust2::Yaml::String(text) | ::yaml_rust2::Yaml::Real(text) => Some(text.clone()),
        ::yaml_rust2::Yaml::Integer(number) => Some(number.to_string()),
        ::yaml_rust2::Yaml::Boolean(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Whether `block` carries a YAML alias.
///
/// An alias is read from the event stream rather than from a loaded tree, so the block
/// is never expanded to find one: an aliased block describes no name, which is what
/// keeps a block that fits the bound above from expanding into more memory than it
/// occupies.
fn block_uses_aliases(block: &str) -> bool {
    #[derive(Default)]
    struct AliasDetector {
        found: bool,
    }

    impl ::yaml_rust2::parser::EventReceiver for AliasDetector {
        fn on_event(&mut self, event: ::yaml_rust2::parser::Event) {
            if matches!(event, ::yaml_rust2::parser::Event::Alias(_)) {
                self.found = true;
            }
        }
    }

    let mut detector = AliasDetector::default();
    // A parse failure is not an alias; the load below is what reports a block this
    // service cannot read.
    let _ = ::yaml_rust2::parser::Parser::new_from_str(block).load(&mut detector, true);
    detector.found
}
