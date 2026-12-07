// SPDX-License-Identifier: CC0-1.0

//! The FILES an image this registry holds carries — the filesystem a container of that image
//! starts with.
//!
//! # The rule this module implements
//!
//! An image IS a filesystem. The Docker image manifest V2 schema 2 and the OCI image manifest
//! both describe an image as a configuration blob and an ordered list of LAYERS, and each layer
//! is "a changeset of the filesystem" — a tar archive of the files that layer adds, with the
//! later layers written over the earlier ones. The layers are blobs of the repository, so the
//! registry is what can answer which files an image carries: it holds the manifest the push
//! stored and the blobs that manifest references. That is why a compute service standing in for
//! a container runtime asks it here rather than reading an image itself, exactly as it asks what
//! the image declares as its program ([`super::image_program`]).
//!
//! What a container of such an image starts with is therefore what the answer here is for: the
//! document a static server of that image serves, the script its program runs, the page a health
//! check of `/` finds — all of them are bytes somebody PUT IN the image, and nothing else in the
//! emulator holds them.
//!
//! Nothing is claimed for an image this registry does not hold: a reference it resolves no image
//! for, a document that is not an image manifest, and a layer blob it does not hold each state
//! NOTHING about the filesystem, so the answer for them is no file at all rather than an empty
//! filesystem.
//!
//! # Bounds
//!
//! A layer is bytes a caller pushed, compressed, so the work one read of it costs is bounded
//! here and not by what the client sent: how many layers are read
//! ([`MAX_READ_IMAGE_LAYERS`]), how many decompressed bytes of one
//! ([`super::MAX_SCANNED_LAYER_BYTES`]), how many entries of one
//! ([`super::MAX_SCANNED_LAYER_ENTRIES`]), how many files are kept ([`MAX_IMAGE_FILES`]), how
//! long one path may be ([`MAX_IMAGE_PATH_BYTES`]) and how many bytes one file keeps
//! ([`MAX_IMAGE_FILE_BYTES`]) — and how many bytes they keep between them
//! ([`MAX_IMAGE_FILESYSTEM_BYTES`]). A member past one of those bounds is left out; what was
//! read still stands.
//!
//! Only the TEXT files of a layer keep their bytes: what a container does with the files of its
//! image here is read and serve them ([`::service_common::posix_shell_files`] holds text), so a
//! member whose bytes are not text is a file this emulator holds nothing readable for — while the
//! PATH it occupies is still one the image carries, which is what a runtime exec'ing the program
//! an image declares asks about ([`carried_image_paths`]).
//!
//! A READ throughout: deciding this changes nothing a later caller sees.

use super::*;

use super::registry_pull::{self, parse_registry_reference, RegistryReference};

/// How many LAYERS of one image are read. An image carries a handful; a manifest declaring
/// more than this is read up to here. THIS NUMBER IS THE EMULATOR'S.
pub const MAX_READ_IMAGE_LAYERS: usize = 32;

/// How many FILES of one image are kept, for the reason this module's header gives.
pub const MAX_IMAGE_FILES: usize = 256;

/// How long one kept path may be.
pub const MAX_IMAGE_PATH_BYTES: usize = 1_024;

/// How many bytes of ONE file are kept.
pub const MAX_IMAGE_FILE_BYTES: u64 = 256 * 1024;

/// How many bytes the files of one image keep between them.
pub const MAX_IMAGE_FILESYSTEM_BYTES: usize = 4 * 1024 * 1024;

/// The prefix a layer marks a DELETED path with: the "whiteout" convention the OCI image
/// specification states ("a whiteout file is an empty file with a special filename that
/// signifies a path should be deleted"), which is how a later layer removes a file an earlier
/// one carried.
const WHITEOUT_PREFIX: &str = ".wh.";

/// The PATHS the image the reference `image` resolves to carries a member at, in path order —
/// every file member of its layers, whether or not its bytes are text — and an empty list for
/// every reference this registry does not answer for.
///
/// The other half of the same reading as [`carried_image_files`], for a caller that asks whether
/// the image PROVIDES a path rather than what the file there holds: a container runtime exec'ing
/// the program an image's configuration declares needs the file to be there, and an executable
/// is not text ([`layer_entries`] keeps the bytes of the text members alone). An empty list is
/// therefore no claim that the image carries nothing: it is what this registry answers for an
/// image it holds no layer of, exactly as it is for the files.
///
/// Takes this service's lock itself, and nothing else: the answer is read off the stored
/// manifest and the stored blobs it references.
pub fn carried_image_paths<Eng: Send + Sync + 'static>(engine: &Eng, image: &str) -> Vec<String> {
    let Some((addressed_registry, reference)) = parse_registry_reference(image) else {
        return Vec::new();
    };
    if addressed_registry != registry_id() {
        return Vec::new();
    }
    let Some(state) = service_state(engine) else {
        return Vec::new();
    };
    let layers = {
        let store = state.lock();
        stored_layers(&store, &reference)
    };
    paths_in_layers(&layers)
}

/// The files the image the reference `image` resolves to carries, by ABSOLUTE path, in path
/// order — and an empty list for every reference this registry does not answer for.
///
/// Takes this service's lock itself, and nothing else: the answer is read off the stored
/// manifest and the stored blobs it references.
pub fn carried_image_files<Eng: Send + Sync + 'static>(
    engine: &Eng,
    image: &str,
) -> Vec<(String, String)> {
    let Some((addressed_registry, reference)) = parse_registry_reference(image) else {
        return Vec::new();
    };
    // A registry belongs to ONE account and this emulator serves one account's, so a reference
    // into another's names an image nothing here holds.
    if addressed_registry != registry_id() {
        return Vec::new();
    }
    let Some(state) = service_state(engine) else {
        return Vec::new();
    };
    // The blobs are taken out of the store and the store is RELEASED: reading a layer is a walk
    // over bytes a caller pushed, and no other caller of this registry waits behind it.
    let layers = {
        let store = state.lock();
        stored_layers(&store, &reference)
    };
    files_in_layers(&layers)
}

impl registry_pull::PullPlane {
    /// The same answer, decided from the stores a caller already holds, for a compute service
    /// that resolves a task's pulls through that plane rather than through the engine.
    #[must_use]
    pub fn carried_image_files(&self, image: &str) -> Vec<(String, String)> {
        let Some((addressed_registry, reference)) = parse_registry_reference(image) else {
            return Vec::new();
        };
        if addressed_registry != registry_id() {
            return Vec::new();
        }
        let Some(state) = self.registry_store() else {
            return Vec::new();
        };
        let layers = {
            let store = state.lock();
            stored_layers(&store, &reference)
        };
        files_in_layers(&layers)
    }
}

/// The LAYER blobs of the image `reference` resolves to, in the order the manifest lists them —
/// base layer first — and an empty list where this registry holds nothing that states them.
fn stored_layers(
    store: &ComAmazonawsEcrAmazonec2containerregistryV20150921State,
    reference: &RegistryReference,
) -> Vec<Vec<u8>> {
    let Ok(repository) = store.repository(&reference.region, &reference.repository_name) else {
        return Vec::new();
    };
    let Ok(held) = repository.lookup_image(&reference.identifier()) else {
        return Vec::new();
    };
    manifest_layer_digests(&held.manifest)
        .into_iter()
        .take(MAX_READ_IMAGE_LAYERS)
        // A layer the manifest references and the repository does not hold contributes no
        // file, exactly as one carrying none does.
        .filter_map(|digest| repository.layer_blobs.get(&digest))
        .map(|blob| blob.content.clone())
        .collect()
}

/// The digests of the layers `manifest` references, in document order, and none for a document
/// that references no layer.
///
/// A manifest LIST references other manifests rather than layers of its own, and a document
/// that is not a manifest at all (an artifact this registry stores as pushed) describes no
/// image — so neither states a filesystem, exactly as neither states a program
/// ([`super::image_program`]).
fn manifest_layer_digests(manifest: &str) -> Vec<String> {
    let Ok(document) = serde_json::from_str::<serde_json::Value>(manifest) else {
        return Vec::new();
    };
    if document.get("manifests").is_some() {
        return Vec::new();
    }
    document
        .get("layers")
        .and_then(serde_json::Value::as_array)
        .map(|layers| {
            layers
                .iter()
                .filter_map(|layer| layer.get("digest")?.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The filesystem `layers` come to, as the text files it holds: each layer's own entries
/// written over the ones before it, with the paths that layer whites out removed from the
/// layers BENEATH it, by absolute path.
///
/// A member whose bytes are not text is a file this emulator holds nothing readable for, so it
/// carries no contents here — while the path it occupies is still a path the image carries
/// ([`paths_in_layers`]).
fn files_in_layers(layers: &[Vec<u8>]) -> Vec<(String, String)> {
    tree_in_layers(layers)
        .into_iter()
        .filter_map(|(path, contents)| contents.map(|contents| (path, contents)))
        .collect()
}

/// The PATHS that same filesystem holds a member at, text or not, in path order.
fn paths_in_layers(layers: &[Vec<u8>]) -> Vec<String> {
    tree_in_layers(layers).into_keys().collect()
}

/// The filesystem `layers` come to: each layer's own entries written over the ones before it,
/// with the paths that layer whites out removed from the layers BENEATH it, by absolute path —
/// each with the bytes its member carries, and `None` for a member whose bytes are not text.
///
/// The OCI image specification reads a filesystem as the union of its layers, and a whiteout
/// member "signifies a path should be deleted" — from the lower layers, not from the additions
/// of the layer carrying the marker — so each layer's markers are applied to what the layers
/// before it came to and its own entries are written over the result. That is what makes the
/// answer independent of the order a layer's archive happens to list its members in.
fn tree_in_layers(layers: &[Vec<u8>]) -> ::std::collections::BTreeMap<String, Option<String>> {
    let mut tree: ::std::collections::BTreeMap<String, Option<String>> =
        ::std::collections::BTreeMap::new();
    let mut held: usize = 0;
    for layer in layers {
        let entries = layer_entries(layer);
        // The markers first, against what the layers beneath this one came to.
        for removed in entries
            .iter()
            .filter_map(|(path, _contents)| whiteout_target(path))
        {
            match removed.as_str() {
                // An opaque marker at the root: everything the layers beneath came to is gone.
                "/" => tree.clear(),
                removed => {
                    let under = format!("{removed}/");
                    tree.retain(|path, _| path != removed && !path.starts_with(&under));
                }
            }
            held = tree
                .iter()
                .map(|(path, contents)| path.len().saturating_add(carried_bytes(contents)))
                .sum();
        }
        // Then what this layer ADDS, written over what is left.
        for (path, contents) in entries
            .into_iter()
            .filter(|(path, _contents)| whiteout_target(path).is_none())
        {
            let added = path.len().saturating_add(carried_bytes(&contents));
            let replaced = tree
                .get(&path)
                .map_or(0, |held| path.len().saturating_add(carried_bytes(held)));
            if tree.len() >= MAX_IMAGE_FILES && !tree.contains_key(&path) {
                continue;
            }
            if held.saturating_sub(replaced).saturating_add(added) > MAX_IMAGE_FILESYSTEM_BYTES {
                continue;
            }
            held = held.saturating_sub(replaced).saturating_add(added);
            tree.insert(path, contents);
        }
    }
    tree
}

/// How many bytes one member keeps, which is none for a member whose bytes are not text.
fn carried_bytes(contents: &Option<String>) -> usize {
    contents.as_deref().unwrap_or_default().len()
}

/// The file members one layer's archive carries, by absolute path: its entries, read through
/// the bounds this module states — each with the bytes it holds, and `None` for a member whose
/// bytes are not text.
///
/// A layer is a tar archive, gzip compressed in both media types in common use and plain where
/// the image declares an uncompressed layer, so the bytes are decompressed when they carry the
/// gzip magic and then walked as a tar — the same reading a scan of a layer makes
/// ([`super::scan_layer_filesystem`]). Bytes that are not a readable archive carry no file.
fn layer_entries(blob: &[u8]) -> Vec<(String, Option<String>)> {
    use ::std::io::Read as _;

    let decompressed: Box<dyn ::std::io::Read> = if blob.starts_with(&[0x1f, 0x8b]) {
        Box::new(::flate2::read::GzDecoder::new(blob))
    } else {
        Box::new(blob)
    };
    let mut archive = ::tar::Archive::new(decompressed.take(MAX_SCANNED_LAYER_BYTES));
    let Ok(entries) = archive.entries() else {
        return Vec::new();
    };
    let mut carried: Vec<(String, Option<String>)> = Vec::new();
    for entry in entries.take(MAX_SCANNED_LAYER_ENTRIES) {
        // A member this archive cannot read is where the archive ends: what was read before it
        // still stands.
        let Ok(entry) = entry else {
            break;
        };
        // Only the FILES of the archive carry bytes; a directory member states the tree a file
        // sits in, which the paths themselves already say.
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let Ok(path) = entry.path() else {
            continue;
        };
        let path = absolute_entry_path(&path.to_string_lossy());
        if path.len() > MAX_IMAGE_PATH_BYTES {
            continue;
        }
        let mut contents = String::new();
        // A member whose bytes are not text is a file nothing here holds readable bytes for —
        // the path it occupies is still the image's.
        let read = entry
            .take(MAX_IMAGE_FILE_BYTES)
            .read_to_string(&mut contents)
            .is_ok();
        carried.push((path, read.then_some(contents)));
        if carried.len() >= MAX_IMAGE_FILES {
            break;
        }
    }
    carried
}

/// `path` as the filesystem addresses it: absolute, with the leading `./` or `/` an archive may
/// list a member under normalised away and the trailing `/` of a directory member removed.
///
/// A layer built by one tool lists `etc/os-release` and one built by another `./etc/os-release`
/// for the same file, which is the same normalisation a scan of a layer makes
/// ([`super::scan_layer_filesystem`]).
fn absolute_entry_path(path: &str) -> String {
    let trimmed = path
        .trim()
        .trim_start_matches("./")
        .trim_start_matches('/')
        .trim_end_matches('/');
    format!("/{trimmed}")
}

/// The path a WHITEOUT member removes, and `None` for every other member: `.wh.<name>` in a
/// directory marks `<name>` in that directory as deleted, and the opaque marker
/// `.wh..wh..opq` marks the whole directory's inherited contents as deleted — which, for a
/// filesystem read as the union of its layers, is the directory itself.
///
/// An opaque marker at the filesystem's ROOT names the root, so what it removes is everything
/// the layers beneath it came to; the empty directory such a member reads as is answered as
/// that root rather than as a path of its own.
fn whiteout_target(path: &str) -> Option<String> {
    let (directory, name) = path.rsplit_once('/')?;
    let marked = name.strip_prefix(WHITEOUT_PREFIX)?;
    if marked.starts_with(WHITEOUT_PREFIX) {
        return Some(match directory.is_empty() {
            true => "/".to_string(),
            false => directory.to_string(),
        });
    }
    Some(format!("{directory}/{marked}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One layer's bytes: a tar archive of `files`, gzip compressed when `compressed`.
    fn layer(files: &[(&str, &str)], compressed: bool) -> Vec<u8> {
        let mut builder = ::tar::Builder::new(Vec::new());
        for (path, contents) in files {
            let mut header = ::tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_cksum();
            builder
                .append_data(&mut header, path, contents.as_bytes())
                .expect("the test archive is well formed");
        }
        let archive = builder.into_inner().expect("the test archive closes");
        if !compressed {
            return archive;
        }
        use ::std::io::Write as _;
        let mut encoder =
            ::flate2::write::GzEncoder::new(Vec::new(), ::flate2::Compression::fast());
        encoder
            .write_all(&archive)
            .expect("the test archive compresses");
        encoder.finish().expect("the test archive compresses")
    }

    /// A layer whose bytes stop inside its one member's own data: what a layer whose upload was
    /// interrupted carries. A tar header is 512 bytes, so [`TRUNCATED_LAYER_BYTES`] keeps the
    /// header and part of the data.
    fn truncated_layer() -> Vec<u8> {
        let content = "x".repeat(4_096);
        let archive = layer(&[("www/big", content.as_str())], false);
        archive
            .iter()
            .take(TRUNCATED_LAYER_BYTES)
            .copied()
            .collect()
    }

    /// How many bytes of that archive are kept.
    const TRUNCATED_LAYER_BYTES: usize = 1_000;

    /// The bytes the member of [`truncated_layer`] therefore carries: what was in the archive
    /// past its header, and nothing beyond it.
    fn truncated_content() -> String {
        "x".repeat(TRUNCATED_LAYER_BYTES - 512)
    }

    /// A member path longer than the longest this reading keeps ([`MAX_IMAGE_PATH_BYTES`]).
    fn long_path() -> String {
        format!("www/{}", "a".repeat(MAX_IMAGE_PATH_BYTES))
    }

    /// A member carrying more bytes than one file keeps ([`MAX_IMAGE_FILE_BYTES`]).
    fn oversized() -> String {
        "b".repeat(MAX_IMAGE_FILE_BYTES as usize + 4_096)
    }

    #[test]
    fn an_images_files_are_its_layers_entries_written_over_each_other() {
        // RULE: the filesystem an image carries is its layers' tar entries, by absolute path,
        // each later layer written over the ones before it and a whiteout member removing the
        // path it marks from the layers BENEATH it. The rows span the entry spellings an
        // archive lists a member under, the two layer encodings in use, a file a later layer
        // REPLACES, a file and a directory a later layer REMOVES, a marker listed before the
        // addition that replaces it, an opaque marker at the root, and the bounds this reading
        // holds a caller-pushed layer to: bytes that are no archive, an archive that stops part
        // way through a member, a path longer than one it keeps and a member carrying more
        // bytes than one file keeps.
        for (case, layers, expected) in [
            (
                "one plain layer, the spellings an archive lists a member under",
                vec![layer(
                    &[
                        ("www/index.html", "served"),
                        ("./etc/motd", "hello"),
                        ("srv/app/page", "page"),
                    ],
                    false,
                )],
                vec![
                    ("/etc/motd", "hello"),
                    ("/srv/app/page", "page"),
                    ("/www/index.html", "served"),
                ],
            ),
            (
                "one gzip-compressed layer",
                vec![layer(&[("www/index.html", "served")], true)],
                vec![("/www/index.html", "served")],
            ),
            (
                "a later layer replacing a file of an earlier one",
                vec![
                    layer(&[("www/index.html", "first")], true),
                    layer(&[("www/index.html", "second")], true),
                ],
                vec![("/www/index.html", "second")],
            ),
            (
                "a later layer whiting out a file of an earlier one",
                vec![
                    layer(&[("www/index.html", "first"), ("www/keep", "kept")], true),
                    layer(&[("www/.wh.index.html", "")], true),
                ],
                vec![("/www/keep", "kept")],
            ),
            (
                "a later layer whiting out a whole directory",
                vec![
                    layer(&[("www/index.html", "first"), ("etc/motd", "hello")], true),
                    layer(&[("www/.wh..wh..opq", "")], true),
                ],
                vec![("/etc/motd", "hello")],
            ),
            (
                "a marker a layer lists BEFORE the file it adds under that very name, which \
                 removes what the layers beneath carried and keeps the addition",
                vec![
                    layer(&[("www/index.html", "first")], true),
                    layer(
                        &[("www/.wh.index.html", ""), ("www/index.html", "second")],
                        true,
                    ),
                ],
                vec![("/www/index.html", "second")],
            ),
            (
                "an opaque marker at the ROOT, which removes everything beneath it",
                vec![
                    layer(&[("www/index.html", "first"), ("etc/motd", "hello")], true),
                    layer(&[(".wh..wh..opq", ""), ("www/index.html", "second")], true),
                ],
                vec![("/www/index.html", "second")],
            ),
            (
                "bytes that are no archive at all",
                vec![b"not an archive".to_vec()],
                vec![],
            ),
            (
                "an archive whose bytes stop part way through a member, which carries what was \
                 there and nothing beyond it",
                vec![truncated_layer()],
                vec![("/www/big", truncated_content().as_str())],
            ),
            (
                "a member whose path is longer than one this reading keeps",
                vec![layer(
                    &[(long_path().as_str(), "served"), ("www/keep", "kept")],
                    true,
                )],
                vec![("/www/keep", "kept")],
            ),
            (
                "a member carrying more bytes than one file keeps, which is read up to the \
                 bound and no further",
                vec![layer(&[("www/big", oversized().as_str())], true)],
                vec![("/www/big", &oversized()[..MAX_IMAGE_FILE_BYTES as usize])],
            ),
        ] {
            let read = files_in_layers(&layers);
            let reported: Vec<(&str, &str)> = read
                .iter()
                .map(|(path, contents)| (path.as_str(), contents.as_str()))
                .collect();
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the image to carry {expected:?}, got {reported:?}"
            );
        }
    }

    /// A layer carrying ONE member whose bytes are NOT text, which is what an executable in an
    /// image is.
    fn binary_layer(path: &str, bytes: &[u8]) -> Vec<u8> {
        let mut builder = ::tar::Builder::new(Vec::new());
        let mut header = ::tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_mtime(0);
        header.set_cksum();
        builder
            .append_data(&mut header, path, bytes)
            .expect("the test archive is well formed");
        builder.into_inner().expect("the test archive closes")
    }

    /// Bytes that are not text: an ELF header's magic, which is what the program an image's
    /// configuration declares is made of.
    const PROGRAM_BYTES: &[u8] = &[0x7f, b'E', b'L', b'F', 0x02, 0x01, 0x01, 0x00, 0xff, 0xfe];

    #[test]
    fn an_images_paths_are_every_member_its_layers_carry() {
        // RULE: the paths an image carries are the FILE members of its layers, whether or not a
        // member's bytes are text, read as the same union of layers the files are — so a program
        // an image declares is a path that image carries even where this registry holds no
        // readable bytes for it, while an image this registry holds no layer of carries no path
        // at all rather than an empty filesystem. The rows span a member whose bytes are not
        // text beside one whose are, a marker removing such a member, and bytes that are no
        // archive.
        for (case, layers, expected) in [
            (
                "a layer carrying a text member and one whose bytes are not text",
                vec![
                    layer(&[("etc/motd", "hello")], true),
                    binary_layer("usr/bin/app", PROGRAM_BYTES),
                ],
                vec!["/etc/motd", "/usr/bin/app"],
            ),
            (
                "a later layer whiting out the member whose bytes are not text",
                vec![
                    binary_layer("usr/bin/app", PROGRAM_BYTES),
                    layer(&[("usr/bin/.wh.app", "")], true),
                ],
                vec![],
            ),
            (
                "bytes that are no archive at all, which carry no path",
                vec![b"not an archive".to_vec()],
                vec![],
            ),
        ] {
            let read = paths_in_layers(&layers);
            let reported: Vec<&str> = read.iter().map(String::as_str).collect();
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the image to carry the paths {expected:?}, got \
                 {reported:?}"
            );
        }
    }

    /// RULE: a member whose bytes are not text keeps no bytes here, so the FILES an image
    /// carries are its text members alone even though the path of such a member is one the
    /// image carries.
    #[test]
    fn a_member_whose_bytes_are_not_text_carries_no_file() {
        let layers = vec![
            layer(&[("etc/motd", "hello")], true),
            binary_layer("usr/bin/app", PROGRAM_BYTES),
        ];
        let read = files_in_layers(&layers);
        let reported: Vec<(&str, &str)> = read
            .iter()
            .map(|(path, contents)| (path.as_str(), contents.as_str()))
            .collect();
        assert_eq!(
            reported,
            vec![("/etc/motd", "hello")],
            "expected only the text member to carry bytes, got {reported:?}"
        );
    }

    #[test]
    fn a_member_is_addressed_by_the_absolute_path_it_names() {
        // RULE: a member is addressed by its absolute path, whichever of the spellings an
        // archive lists it under it carries — a bare relative name, a `./` prefix, a leading
        // `/`, and a directory member's trailing `/`.
        for (listed, expected) in [
            ("www/index.html", "/www/index.html"),
            ("./www/index.html", "/www/index.html"),
            ("/www/index.html", "/www/index.html"),
            ("www/", "/www"),
            ("  etc/motd  ", "/etc/motd"),
        ] {
            let addressed = absolute_entry_path(listed);
            assert_eq!(
                addressed, expected,
                "case {listed:?}: expected {expected:?}, got {addressed:?}"
            );
        }
    }

    #[test]
    fn a_manifest_states_the_layers_of_an_image_and_nothing_else() {
        // RULE: the layers read are the ones the image manifest lists, in its own order; a
        // manifest LIST and a document that is not a manifest state none.
        for (case, manifest, expected) in [
            (
                "an image manifest listing two layers",
                r#"{"config":{"digest":"sha256:c"},"layers":[{"digest":"sha256:a"},
                   {"digest":"sha256:b"}]}"#,
                vec!["sha256:a", "sha256:b"],
            ),
            (
                "a manifest list, which references manifests rather than layers",
                r#"{"manifests":[{"digest":"sha256:a"}]}"#,
                vec![],
            ),
            (
                "a document that is not a manifest",
                r#"{"artifactType":"application/vnd.example"}"#,
                vec![],
            ),
            ("bytes that are no document at all", "not json", vec![]),
        ] {
            let read = manifest_layer_digests(manifest);
            assert_eq!(
                read, expected,
                "case {case:?}: expected the layers {expected:?}, got {read:?}"
            );
        }
    }
}
