// SPDX-License-Identifier: CC0-1.0

//! The NAMES a task-definition registration's own members may carry, and what a value
//! outside them is refused for.
//!
//! Two members of a registration are named by the caller and referenced by name from
//! elsewhere — a volume, which a container's `mountPoints` reaches by name, and a port
//! mapping, which a service's Service Connect and VPC Lattice configurations reach by name
//! — so each documents the characters its name admits, and Amazon ECS refuses a
//! registration that names one with anything else BEFORE any revision is minted.
//!
//! Spelled once here for every registration that carries either member, so the names one
//! operation refuses cannot be stored by another.

use super::*;

/// `ClientException$message` for a `Volume$name` carrying a character the member does not
/// admit. Amazon ECS names the member it read, in the `<member>.<member>` form the volume's
/// own name takes, and echoes nothing of the value — the whole sentence is fixed text.
pub const VOLUME_NAME_CHARACTERS_MESSAGE: &str = "volume.name contains invalid characters.";

/// `ClientException$message` for a `ContainerDefinition$name` carrying a character the member
/// does not admit — the same sentence a volume earns, stated for the container's own member
/// as Amazon ECS spells it.
pub const CONTAINER_NAME_CHARACTERS_MESSAGE: &str = "Container.name contains invalid characters.";

/// The refusal a container definition earns for being NAMED something the member does not
/// admit, or `None` when its name is one a container may carry.
///
/// `ContainerDefinition$name`: "Up to 255 letters (uppercase and lowercase), numbers,
/// underscores, and hyphens are allowed" — the same sentence every named resource of this
/// service carries ([`is_valid_name`]). The name is what the other containers of the revision
/// reach this one by (the member's own doc: "the `name` of one container can be entered in the
/// `links` of another container"), so a container named with anything outside it can be
/// reached by nothing.
pub fn container_name_violation(name: &str) -> Option<String> {
    (!is_valid_name(name)).then(|| CONTAINER_NAME_CHARACTERS_MESSAGE.to_string())
}

/// The refusal a registration's `volumes` earn when one of them is NAMED with something the
/// member does not admit, weighed in the order the list declares them — `None` when every
/// name is one a volume may carry.
///
/// `Volume$name`: "Up to 255 letters (uppercase and lowercase), numbers, underscores, and
/// hyphens are allowed", the same sentence every named resource of this service carries
/// ([`is_valid_name`]), so a volume named with anything outside it names nothing a container
/// could mount. A volume that carries NO name is left to the rules about what a volume
/// configuration needs one for: there is no value to read characters out of.
pub fn volume_name_violation(volumes: &[Volume]) -> Option<String> {
    volumes
        .iter()
        .filter_map(|volume| volume.name.as_deref())
        .filter(|name| !name.is_empty())
        .any(|name| !is_valid_name(name))
        .then(|| VOLUME_NAME_CHARACTERS_MESSAGE.to_string())
}

/// The pattern a `PortMapping$name` has to match, as a refusal of one quotes it: the
/// characters the member admits, the one it may not open with and the length it allows, in
/// one regular expression.
///
/// `PortMapping$name`: "The name can include up to 64 characters. The characters can include
/// lowercase letters, numbers, underscores (_), and hyphens (-). The name can't start with a
/// hyphen."
pub const PORT_MAPPING_NAME_PATTERN: &str = r"^[a-z0-9_][a-z0-9_-]{0,63}$";

/// How many characters a `PortMapping$name` may carry — "The name can include up to 64
/// characters", the length [`PORT_MAPPING_NAME_PATTERN`] spells as its first character plus
/// 63 more.
const MAX_PORT_MAPPING_NAME_LENGTH: usize = 64;

/// `ClientException$message` for a port mapping named something the member does not admit:
/// Amazon ECS states the network mode the revision is registered in and the pattern the name
/// has to match, and echoes neither the name nor the container that carried it.
pub fn port_mapping_name_message(network_mode: &str) -> String {
    format!(
        "When networkMode={network_mode}, port mapping name must match the expected \
         pattern {PORT_MAPPING_NAME_PATTERN}"
    )
}

/// Whether `name` is one a port mapping may be named — the characters, the opening
/// character and the length [`PORT_MAPPING_NAME_PATTERN`] spells.
fn is_valid_port_mapping_name(name: &str) -> bool {
    fn is_admitted(character: u8) -> bool {
        character.is_ascii_lowercase() || character.is_ascii_digit() || character == b'_'
    }
    let mut characters = name.bytes();
    characters.next().is_some_and(is_admitted)
        && name.len() <= MAX_PORT_MAPPING_NAME_LENGTH
        && characters.all(|character| is_admitted(character) || character == b'-')
}

/// The refusal a registration earns when a port mapping of one of its containers is NAMED
/// something [`PORT_MAPPING_NAME_PATTERN`] does not admit — `None` when every named mapping
/// carries a name a service could reach it by.
///
/// The name is what a service's Service Connect and VPC Lattice configurations address the
/// mapping by (`PortMapping$name`: "This parameter is the name that you use in the
/// `serviceConnectConfiguration` and the `vpcLatticeConfigurations` of a service"), so a
/// mapping named outside the pattern can be addressed by nothing. A mapping that carries no
/// name is addressed by none of them and is left alone. Weighed over every container of the
/// list, in the order each declares its mappings, and worded with the network mode the
/// revision's task runs in ([`port_mapping_name_message`]).
pub fn port_mapping_name_violation(
    containers: &[ContainerDefinition],
    network_mode: &str,
) -> Option<String> {
    containers
        .iter()
        .flat_map(|container| container.port_mappings.iter().flatten())
        .filter_map(|mapping| mapping.name.as_deref())
        .any(|name| !is_valid_port_mapping_name(name))
        .then(|| port_mapping_name_message(network_mode))
}
