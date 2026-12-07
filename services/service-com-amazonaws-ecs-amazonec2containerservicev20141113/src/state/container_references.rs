// SPDX-License-Identifier: CC0-1.0

//! The members of ONE container definition that name another part of the SAME registration:
//! the container it mounts volumes from, and the volume one of its mount points mounts.
//!
//! # The rule this module implements
//!
//! `VolumeFrom$sourceContainer` is "the name of another container within the same task
//! definition to mount volumes from" and `MountPoint$sourceVolume` is "the name of the
//! volume to mount", one of the `volumes` the same registration declares
//! (`TaskDefinition$volumes`: "the list of data volume definitions for the task") — so each
//! is a reference RESOLVED inside the registration itself, and a reference naming something
//! the registration does not declare names nothing at all: the container could be given no
//! such volume when its task ran. Amazon ECS therefore refuses the registration, naming what
//! it could not resolve, BEFORE any revision is allocated — so a registration it refuses
//! advances the family's revision counter by nothing. Each of the two members has its own
//! sentence for it ([`unknown_volumes_from_container_message`],
//! [`unknown_mount_point_volume_message`]), and the name the caller wrote is the one value
//! either carries.
//!
//! A reference that carries NO name is left alone: there is nothing to resolve, which is a
//! different condition from a name the registration does not declare.

use super::*;

/// `ContainerDefinition$volumesFrom`, as a refusal of one names the member.
pub const MEMBER_VOLUMES_FROM: &str = "volumesFrom";

/// `ClientException$message` for a `volumesFrom` entry naming a container the registration's
/// own `containerDefinitions` do not describe: Amazon ECS states the MEMBER whose setting is
/// invalid and then the container NAME it could not resolve — the one value of the request it
/// carries.
pub fn unknown_volumes_from_container_message(name: &str) -> String {
    format!("Invalid '{MEMBER_VOLUMES_FROM}' setting. Unknown container: '{name}'.")
}

/// `ClientException$message` for a `mountPoints` entry naming a volume the registration does
/// not declare: Amazon ECS states the volume NAME it could not resolve and nothing else of
/// the request — the member is not named, as the volume list the name was resolved against is
/// the registration's own.
pub fn unknown_mount_point_volume_message(name: &str) -> String {
    format!("Unknown volume '{name}'.")
}

/// The name a reference carries, or `None` when it carries none: an absent or blank value
/// names nothing to resolve, the reading every other name of this registration is read with
/// ([`is_valid_name`]'s callers).
fn referenced(name: Option<&String>) -> Option<&str> {
    name.map(String::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

/// The refusal a registration's container definitions earn when one of them references a
/// container or a volume the registration does not declare — `None` when every reference
/// resolves.
///
/// The containers are walked in the order the request lists them, and each container's
/// members in the order the shape declares them (`volumesFrom` before `mountPoints`), so the
/// refusal a list earns never depends on anything but its values. `volumes` is the
/// registration's own volume list, which is what a mount point's `sourceVolume` is resolved
/// against.
pub fn container_reference_violation(
    containers: &[ContainerDefinition],
    volumes: &[Volume],
) -> Option<String> {
    let declared_containers: HashSet<&str> = containers
        .iter()
        .filter_map(|container| referenced(container.name.as_ref()))
        .collect();
    let declared_volumes: HashSet<&str> = volumes
        .iter()
        .filter_map(|volume| referenced(volume.name.as_ref()))
        .collect();
    for container in containers {
        for mount in container.volumes_from.iter().flatten() {
            let named = referenced(mount.source_container.as_ref());
            if let Some(source) = named.filter(|name| !declared_containers.contains(name)) {
                return Some(unknown_volumes_from_container_message(source));
            }
        }
        for mount in container.mount_points.iter().flatten() {
            let named = referenced(mount.source_volume.as_ref());
            if let Some(source) = named.filter(|name| !declared_volumes.contains(name)) {
                return Some(unknown_mount_point_volume_message(source));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{MountPoint, VolumeFrom};

    /// A container that references nothing: the base each row below adds one reference to.
    fn plain(name: &str) -> ContainerDefinition {
        ContainerDefinition {
            name: Some(name.to_string()),
            ..ContainerDefinition::default()
        }
    }

    /// A container mounting the volumes of `source`, when it names one at all.
    fn mounting_from(name: &str, source: Option<&str>) -> ContainerDefinition {
        ContainerDefinition {
            volumes_from: Some(vec![VolumeFrom {
                source_container: source.map(str::to_string),
                read_only: None,
            }]),
            ..plain(name)
        }
    }

    /// A container mounting the volume `source` at `/data`, when it names one at all.
    fn mounting(name: &str, source: Option<&str>) -> ContainerDefinition {
        ContainerDefinition {
            mount_points: Some(vec![MountPoint {
                source_volume: source.map(str::to_string),
                container_path: Some("/data".to_string()),
                read_only: None,
            }]),
            ..plain(name)
        }
    }

    /// A volume named `name` and nothing else.
    fn volume(name: &str) -> Volume {
        Volume {
            name: Some(name.to_string()),
            ..Volume::default()
        }
    }

    /// RULE: a `volumesFrom` resolves against the registration's own container list, whatever
    /// order the two containers come in, and a name that list does not describe is refused
    /// naming the member and the name.
    #[test]
    fn a_volumes_from_resolves_against_the_container_list() {
        // (case, the container list, the name the refusal names)
        let rows: &[(&str, Vec<ContainerDefinition>, Option<&str>)] = &[
            (
                "the source declared after the mounting container",
                vec![mounting_from("app", Some("data")), plain("data")],
                None,
            ),
            (
                "the source declared before it",
                vec![plain("data"), mounting_from("app", Some("data"))],
                None,
            ),
            (
                "a container the list does not describe",
                vec![mounting_from("app", Some("ghost"))],
                Some("ghost"),
            ),
            (
                "a name differing only in case",
                vec![plain("Data"), mounting_from("app", Some("data"))],
                Some("data"),
            ),
            (
                "no source container at all",
                vec![mounting_from("app", None)],
                None,
            ),
            (
                "a blank source container",
                vec![mounting_from("app", Some("  "))],
                None,
            ),
        ];
        for (case, containers, unknown) in rows {
            let answer = container_reference_violation(containers, &[]);
            assert_eq!(
                answer,
                unknown.map(unknown_volumes_from_container_message),
                "case {case:?}: expected {unknown:?} to be named, got {answer:?}"
            );
        }
    }

    /// RULE: a `mountPoints` entry resolves against the registration's own `volumes`, and a
    /// `sourceVolume` no volume of the registration carries is refused naming the member and
    /// the name.
    #[test]
    fn a_mount_point_resolves_against_the_volume_list() {
        // (case, the volumes the registration declares, the name the refusal names)
        let rows: &[(&str, Vec<Volume>, Option<&str>)] = &[
            ("the volume it names", vec![volume("state")], None),
            (
                "the volume it names beside another",
                vec![volume("scratch"), volume("state")],
                None,
            ),
            ("no volumes at all", vec![], Some("state")),
            (
                "a volume named something else",
                vec![volume("scratch")],
                Some("state"),
            ),
            (
                "a volume named the same but for its case",
                vec![volume("State")],
                Some("state"),
            ),
        ];
        for (case, volumes, unknown) in rows {
            let containers = [mounting("app", Some("state"))];
            let answer = container_reference_violation(&containers, volumes);
            assert_eq!(
                answer,
                unknown.map(unknown_mount_point_volume_message),
                "case {case:?}: expected {unknown:?} to be named, got {answer:?}"
            );
        }
        let unnamed = [mounting("app", None)];
        let answer = container_reference_violation(&unnamed, &[]);
        assert!(
            answer.is_none(),
            "case \"no source volume at all\": expected no refusal, got {answer:?}"
        );
    }
}
