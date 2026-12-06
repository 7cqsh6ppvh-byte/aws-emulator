// SPDX-License-Identifier: CC0-1.0

//! The PROGRAM an image this registry holds declares as its own — what runs in a container
//! of it whose definition names no command.
//!
//! An image declares its program in its CONFIGURATION, and the configuration is a blob of
//! the repository: the Docker image manifest V2 schema 2 and the OCI image manifest both
//! reference it with their `config` descriptor, and that document's `config` object carries
//! the image's `Entrypoint` and `Cmd` (the Docker and OCI image-configuration
//! specifications). So the registry is what can answer the question — it holds the manifest
//! the push stored and the blobs that manifest references — which is why a compute service
//! standing in for a container runtime asks it here rather than reading an image itself.
//!
//! That `config` object is OPTIONAL in both specifications, and so is each of its two
//! members: a configuration document that carries none of them states that the image declares
//! no program at all, exactly as one carrying an empty `config` object does. The document is
//! the image's own and complete account of itself, so there is nothing further to read: an
//! image whose configuration names neither an entry point nor a command carries no program of
//! its own, however the document spells that.
//!
//! Three answers are possible and the third matters as much as the other two
//! ([`ImageProgram`]): a reference this registry resolves no image for, a document that is
//! not an image manifest at all, a manifest whose configuration blob this registry does not
//! hold and bytes that do not read as a configuration DOCUMENT each state NOTHING about what
//! the image declares, so nothing is claimed for them.
//!
//! A READ throughout: deciding this changes nothing a later caller sees.

use super::*;

use super::registry_pull::{self, parse_registry_reference, RegistryReference};

/// What the image a pull reference resolves to declares as its own program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageProgram {
    /// Its configuration states an entry point, a command, or both: the argument vector a
    /// container of it is exec'd as, the entry point first and the command after it — the
    /// order a container runtime passes the two in.
    Declared(Vec<String>),
    /// Its configuration states NEITHER, so the image carries no program of its own: a
    /// container of it has nothing to run unless something else names a program for it.
    Undeclared,
    /// Nothing this registry holds states what this image declares.
    Unknown,
}

/// The members of an image configuration that declare its program, in the order a container
/// runtime exec's them: the entry point, then the command passed to it as its arguments.
///
/// Spelled as the image-configuration specifications spell them — the Docker image
/// specification's `config.Entrypoint` and `config.Cmd`, which the OCI image configuration
/// carries under the same two names.
const PROGRAM_MEMBERS: [&str; 2] = ["Entrypoint", "Cmd"];

/// The program the image the reference `image` resolves to declares, for a reference into
/// THIS registry.
///
/// [`ImageProgram::Unknown`] for every reference this registry does not answer for — one
/// addressing another registry altogether, another account's, a repository this registry does
/// not hold or an identifier no image of it answers to — because nothing of this registry's
/// states anything about such an image.
///
/// Takes this service's lock itself, and nothing else: the answer is read off the stored
/// manifest and the stored blob it references.
pub fn declared_image_program<Eng: Send + Sync + 'static>(
    engine: &Eng,
    image: &str,
) -> ImageProgram {
    let Some((addressed_registry, reference)) = parse_registry_reference(image) else {
        return ImageProgram::Unknown;
    };
    // A registry belongs to ONE account and this emulator serves one account's, so a
    // reference into another's names an image nothing here holds
    // ([`registry_pull::serve_reference_pull`] refuses the pull of one for the same reason).
    if addressed_registry != registry_id() {
        return ImageProgram::Unknown;
    }
    let Some(state) = service_state(engine) else {
        return ImageProgram::Unknown;
    };
    let store = state.lock();
    resolved_image_program(&store, &reference)
}

/// The BASE image the image `image` declares it was built ON, and `None` for an image that
/// declares none and for every reference this registry does not answer for.
///
/// An image built on another is "the base image plus the changes the build made", so what the
/// base provides the derived image provides: its program, and the files it ships. The base is
/// named in the image's own configuration, under the annotation the OCI image specification
/// defines for it ([`BASE_IMAGE_ANNOTATION`], "Base Image Name") — which is what a builder
/// records when it knows the reference its `FROM` named
/// (`service_com_amazonaws_codebuild_codebuild_20161006`'s `container_image` writes it).
///
/// Takes this service's lock itself, and nothing else: the answer is read off the stored
/// manifest and the stored blob it references.
pub fn declared_base_image<Eng: Send + Sync + 'static>(engine: &Eng, image: &str) -> Option<String> {
    let (addressed_registry, reference) = parse_registry_reference(image)?;
    if addressed_registry != registry_id() {
        return None;
    }
    let state = service_state(engine)?;
    let configuration = {
        let store = state.lock();
        stored_configuration(&store, &reference)
    }?;
    configured_base_image(&configuration)
}

/// The annotation an image's configuration names the image it was built ON under: the OCI
/// image specification's `org.opencontainers.image.base.name` ("Base Image Name"), which is
/// where a builder records the reference the document's `FROM` named.
pub const BASE_IMAGE_ANNOTATION: &str = "org.opencontainers.image.base.name";

/// The base image the bytes of an image CONFIGURATION name: the label
/// [`BASE_IMAGE_ANNOTATION`] carries, and `None` for a document that carries none.
fn configured_base_image(configuration: &[u8]) -> Option<String> {
    if configuration.len() > MAX_CONFIGURATION_BYTES {
        return None;
    }
    let document: serde_json::Value = serde_json::from_slice(configuration).ok()?;
    let named = document
        .get("config")?
        .get("Labels")?
        .get(BASE_IMAGE_ANNOTATION)?
        .as_str()?
        .trim();
    (!named.is_empty() && named.len() <= MAX_PROGRAM_WORD_BYTES).then(|| named.to_string())
}

/// The same answer, decided from the stores a caller already holds
/// ([`registry_pull::PullPlane`]), for a compute service that resolves a pod's or a task's
/// pulls through that plane rather than through the engine.
///
/// The same reading [`declared_image_program`] makes, over the same store: a reference this
/// registry does not answer for is [`ImageProgram::Unknown`] here too.
impl registry_pull::PullPlane {
    #[must_use]
    pub fn declared_image_program(&self, image: &str) -> ImageProgram {
        let Some((addressed_registry, reference)) = parse_registry_reference(image) else {
            return ImageProgram::Unknown;
        };
        if addressed_registry != registry_id() {
            return ImageProgram::Unknown;
        }
        let Some(state) = self.registry_store() else {
            return ImageProgram::Unknown;
        };
        // The configuration is taken out of the store and the store is RELEASED: reading what
        // the document declares is a parse of bytes a caller pushed, and no other caller of
        // this registry waits behind it.
        let configuration = {
            let store = state.lock();
            stored_configuration(&store, &reference)
        };
        match configuration {
            Some(configuration) => configured_program(&configuration),
            None => ImageProgram::Unknown,
        }
    }
}

/// The same answer, read out of the store `store` for the resolved reference `reference`.
fn resolved_image_program(
    store: &ComAmazonawsEcrAmazonec2containerregistryV20150921State,
    reference: &RegistryReference,
) -> ImageProgram {
    match stored_configuration(store, reference) {
        Some(configuration) => configured_program(&configuration),
        None => ImageProgram::Unknown,
    }
}

/// The most bytes of an image CONFIGURATION this reading parses.
///
/// A BOUND ON THIS PROCESS rather than a registry limit: the blob is bytes a caller pushed
/// (a repository holds blobs far larger than any configuration document), so a reference is
/// answered as one nothing is known about rather than letting one pushed blob decide what a
/// compute service parses per container it starts. Far above the few kilobytes an image
/// configuration is.
pub const MAX_CONFIGURATION_BYTES: usize = 64 * 1024;

/// The CONFIGURATION blob the image `reference` resolves to, as its own bytes, and `None`
/// where this registry holds nothing that states one — a repository or an identifier it does
/// not answer for, a document that references no configuration, a configuration blob it does
/// not hold, and one past [`MAX_CONFIGURATION_BYTES`].
fn stored_configuration(
    store: &ComAmazonawsEcrAmazonec2containerregistryV20150921State,
    reference: &RegistryReference,
) -> Option<Vec<u8>> {
    let repository = store
        .repository(&reference.region, &reference.repository_name)
        .ok()?;
    let held = repository.lookup_image(&reference.identifier()).ok()?;
    let digest = manifest_config_digest(&held.manifest)?;
    // The manifest references a configuration this repository does not hold, so what the
    // image declares is not here to read.
    let blob = repository.layer_blobs.get(&digest)?;
    (blob.content.len() <= MAX_CONFIGURATION_BYTES).then(|| blob.content.clone())
}

/// The digest of the CONFIGURATION blob `manifest` references, and `None` for a document
/// that references none.
///
/// A manifest LIST references other manifests rather than a configuration of its own, and a
/// document that is not a manifest at all (an artifact this registry stores as pushed)
/// describes no image — so neither states a program, and neither is answered here.
fn manifest_config_digest(manifest: &str) -> Option<String> {
    let document: serde_json::Value = serde_json::from_str(manifest).ok()?;
    if document.get("manifests").is_some() {
        return None;
    }
    document
        .get("config")?
        .get("digest")?
        .as_str()
        .map(ToString::to_string)
}

/// How many words of a declared program this reading takes, and how long one of them may
/// be.
///
/// BOUNDS ON THIS PROCESS, for the same reason [`MAX_CONFIGURATION_BYTES`] is one: the two
/// members are a pushed document's, so a vector past either one states no program this
/// registry answers with rather than one a compute service is made to carry. Far above the
/// handful of words an image's entry point and command are.
pub const MAX_PROGRAM_WORDS: usize = 256;
/// See [`MAX_PROGRAM_WORDS`].
pub const MAX_PROGRAM_WORD_BYTES: usize = 4 * 1024;

/// What the bytes of an image CONFIGURATION declare as the image's program.
///
/// [`ImageProgram::Unknown`] for bytes that do not read as an image configuration DOCUMENT —
/// bytes that are no JSON document at all, a document that is not an object, and one past
/// [`MAX_CONFIGURATION_BYTES`] — because such a blob states nothing about a program;
/// [`ImageProgram::Undeclared`] for a configuration document that names neither member, which
/// is an image carrying no program of its own — the `config` object is optional, so a document
/// that omits it names neither just as an empty one does — and for one whose vector is past the
/// ceilings above.
fn configured_program(configuration: &[u8]) -> ImageProgram {
    if configuration.len() > MAX_CONFIGURATION_BYTES {
        return ImageProgram::Unknown;
    }
    let Ok(document) = serde_json::from_slice::<serde_json::Value>(configuration) else {
        return ImageProgram::Unknown;
    };
    // An image configuration is a JSON OBJECT (the image-configuration specifications state its
    // members as a document's own fields), so bytes that read as anything else are not one and
    // state nothing about the image.
    let Some(document) = document.as_object() else {
        return ImageProgram::Unknown;
    };
    let declared: Vec<String> = document
        .get("config")
        .into_iter()
        .flat_map(|configured| {
            PROGRAM_MEMBERS
                .iter()
                .filter_map(move |member| configured.get(*member))
        })
        .filter_map(serde_json::Value::as_array)
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .take(MAX_PROGRAM_WORDS.saturating_add(1))
        .map(ToString::to_string)
        .collect();
    if declared.len() > MAX_PROGRAM_WORDS
        || declared
            .iter()
            .any(|word| word.len() > MAX_PROGRAM_WORD_BYTES)
    {
        // A vector past this reading's own ceilings names no program it answers with.
        return ImageProgram::Undeclared;
    }
    if declared.is_empty() {
        ImageProgram::Undeclared
    } else {
        ImageProgram::Declared(declared)
    }
}

#[cfg(test)]
mod tests {
    use super::{configured_program, manifest_config_digest, ImageProgram};

    /// RULE: the configuration of an image declares its program in `config.Entrypoint` and
    /// `config.Cmd`, entry point first — and a configuration document that names neither, the
    /// optional `config` object included, declares no program at all, while bytes that do not
    /// read as a configuration document declare nothing either way.
    #[test]
    fn a_configuration_declares_the_program_its_two_members_name() {
        for (case, configuration, expected) in [
            (
                "a configuration naming a command alone",
                r#"{"architecture":"amd64","os":"linux","config":{"Cmd":["nginx","-g","daemon off;"]}}"#,
                ImageProgram::Declared(vec![
                    "nginx".to_string(),
                    "-g".to_string(),
                    "daemon off;".to_string(),
                ]),
            ),
            (
                "a configuration naming an entry point alone",
                r#"{"config":{"Entrypoint":["/usr/bin/app"]}}"#,
                ImageProgram::Declared(vec!["/usr/bin/app".to_string()]),
            ),
            (
                "a configuration naming both, the entry point first",
                r#"{"config":{"Cmd":["--serve"],"Entrypoint":["/app"]}}"#,
                ImageProgram::Declared(vec!["/app".to_string(), "--serve".to_string()]),
            ),
            (
                "a configuration naming neither",
                r#"{"architecture":"amd64","os":"linux","config":{},"rootfs":{"type":"layers"}}"#,
                ImageProgram::Undeclared,
            ),
            (
                "a configuration whose two members are empty vectors",
                r#"{"config":{"Cmd":[],"Entrypoint":[]}}"#,
                ImageProgram::Undeclared,
            ),
            (
                "a configuration document carrying no configuration object",
                r#"{"architecture":"amd64","os":"linux","rootfs":{"type":"layers"}}"#,
                ImageProgram::Undeclared,
            ),
            (
                "a configuration document carrying nothing at all",
                "{}",
                ImageProgram::Undeclared,
            ),
            (
                "a document that is not an object",
                r#"[{"config":{"Cmd":["sh"]}}]"#,
                ImageProgram::Unknown,
            ),
            (
                "bytes that are not a document at all",
                "not json",
                ImageProgram::Unknown,
            ),
        ] {
            assert_eq!(
                configured_program(configuration.as_bytes()),
                expected,
                "case {case:?}: expected {expected:?} from {configuration}"
            );
        }
    }

    /// RULE: the bytes a configuration is read from and the vector its two members name are
    /// a PUSHED document's, so each is bounded here: a blob past the byte ceiling states
    /// nothing this registry answers about, and a vector past the word ceilings is no program
    /// it answers with.
    #[test]
    fn a_configuration_past_this_readings_ceilings_declares_no_program() {
        let long_word = "a".repeat(super::MAX_PROGRAM_WORD_BYTES + 1);
        let many_words: Vec<String> = (0..=super::MAX_PROGRAM_WORDS)
            .map(|index| format!("w{index}"))
            .collect();
        for (case, configuration, expected) in [
            (
                "a word past the per-word ceiling",
                format!(r#"{{"config":{{"Cmd":["{long_word}"]}}}}"#),
                ImageProgram::Undeclared,
            ),
            (
                "more words than the ceiling takes",
                format!(
                    r#"{{"config":{{"Cmd":{}}}}}"#,
                    serde_json::to_string(&many_words).expect("a JSON array")
                ),
                ImageProgram::Undeclared,
            ),
            (
                "a blob past the byte ceiling",
                format!(
                    r#"{{"note":"{}","config":{{"Cmd":["sh"]}}}}"#,
                    "p".repeat(super::MAX_CONFIGURATION_BYTES)
                ),
                ImageProgram::Unknown,
            ),
        ] {
            assert_eq!(
                configured_program(configuration.as_bytes()),
                expected,
                "case {case:?}: expected {expected:?}"
            );
        }
    }

    /// RULE: the configuration a manifest references is its `config` descriptor's digest, and
    /// a document that references none — a manifest list, a document that is not a manifest —
    /// names no configuration.
    #[test]
    fn a_manifest_names_the_configuration_its_descriptor_references() {
        for (case, manifest, expected) in [
            (
                "an image manifest",
                r#"{"schemaVersion":2,"config":{"digest":"sha256:abc"},"layers":[]}"#,
                Some("sha256:abc".to_string()),
            ),
            (
                "a manifest list",
                r#"{"schemaVersion":2,"manifests":[{"digest":"sha256:abc"}]}"#,
                None,
            ),
            (
                "a document referencing no configuration",
                r#"{"schemaVersion":2,"layers":[]}"#,
                None,
            ),
            ("a document that is not a manifest", "{}", None),
        ] {
            assert_eq!(
                manifest_config_digest(manifest),
                expected,
                "case {case:?}: expected {expected:?} from {manifest}"
            );
        }
    }
}
