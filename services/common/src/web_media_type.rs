// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of "which media type does a static file's extension name", for every
//! emulated data plane that SERVES deployed files.
//!
//! A plane that hands a browser the bytes of a built site has to say what they are: a
//! root document served as `application/octet-stream` is downloaded rather than
//! rendered, and a stylesheet served as text is ignored. The file's own name is all such
//! a plane has to go on, so the reading is extension -> media type, and it lives here so
//! two planes cannot answer one extension differently.
//!
//! This is NOT the same reading as mapping an extension onto a value of some service's
//! MODELLED enumeration (`services/service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice`
//! answers `FileType` that way): there the answer must be one of the values the model
//! lists, whatever the extension means, while here the answer is the HTTP `Content-Type`
//! a browser needs.
//!
//! The catalogue is deliberately the one a built web app carries, and it is what a plane
//! SERVING files answers from: an extension it does not list is served as
//! [`GENERIC_MEDIA_TYPE`], which says only "these are bytes" rather than claiming a type
//! the file is not.
//!
//! A caller that has to know whether an extension names a media type AT ALL — rather than
//! what to serve bytes as — asks [`media_type_named_by_path`], which answers `None` for a
//! path with no extension and reaches past the catalogue above into the registry's own
//! extension table (`mime_guess`) for an extension a built web app does not carry.

/// What a file whose extension names no media type is served as: the generic binary
/// type, which claims nothing about the content.
pub const GENERIC_MEDIA_TYPE: &str = "application/octet-stream";

/// The media type the extension of `path` names, or [`GENERIC_MEDIA_TYPE`] when it names
/// none.
///
/// The extension is the text after the last `.` of the path's own last segment, read
/// case-insensitively (a file may be named `INDEX.HTML`). A path with no `.` after its
/// last separator has no extension at all.
#[must_use]
pub fn media_type_of_path(path: &str) -> &'static str {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let Some((_, extension)) = file_name.rsplit_once('.') else {
        return GENERIC_MEDIA_TYPE;
    };
    media_type_of_extension(&extension.to_ascii_lowercase())
}

/// The media type `extension` (already lowercased, without its `.`) names, or
/// [`GENERIC_MEDIA_TYPE`].
///
/// Every entry is the media type the IANA registry publishes for that file suffix; the
/// set is the one a built web app deploys — markup, styles, scripts, data, images,
/// fonts, and the two binaries a site commonly carries.
#[must_use]
pub fn media_type_of_extension(extension: &str) -> &'static str {
    published_media_type_of_extension(extension).unwrap_or(GENERIC_MEDIA_TYPE)
}

/// The media type the extension of `path` names, or `None` when it names none.
///
/// The question a caller asks when the ABSENCE of a media type is an answer of its own —
/// a plane that reports what a stored file IS, and falls back to something of its own for
/// a file whose name says nothing — where [`media_type_of_path`] answers what to SERVE
/// bytes as and so always answers something.
///
/// The extension is read as [`media_type_of_path`] reads one: the text after the last `.`
/// of the path's own last segment, case-insensitively. A name that is all extension
/// (`.gitignore`) carries none. The catalogue above answers first, so one extension cannot
/// mean two things across this tree; beyond it the registry's own extension table
/// (`mime_guess`) answers, rather than a second list written out here.
#[must_use]
pub fn media_type_named_by_path(path: &str) -> Option<String> {
    let file_name = path.rsplit('/').next()?;
    let (stem, extension) = file_name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    let extension = extension.to_ascii_lowercase();
    if let Some(published) = published_media_type_of_extension(&extension) {
        return Some(published.to_string());
    }
    ::mime_guess::from_ext(&extension)
        .first()
        .map(|guessed| guessed.essence_str().to_string())
}

/// The media type the catalogue of a built web app's extensions carries for `extension`
/// (already lowercased, without its `.`), or `None` when it carries none.
///
/// Every entry is the media type the IANA registry publishes for that file suffix; the
/// set is the one a built web app deploys — markup, styles, scripts, data, images,
/// fonts, and the two binaries a site commonly carries.
#[must_use]
fn published_media_type_of_extension(extension: &str) -> Option<&'static str> {
    let published = match extension {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" | "map" | "webmanifest" => "application/json",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/vnd.microsoft.icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => return None,
    };
    Some(published)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paths_extension_names_its_media_type() {
        // The rows span what the reading generalises over: a root document, a nested
        // asset, an upper-case extension, a dotted file name, a path whose directories
        // carry dots, an extension nothing publishes, and a file with no extension.
        let cases: &[(&str, &str)] = &[
            ("index.html", "text/html"),
            ("assets/styles/main.css", "text/css"),
            ("INDEX.HTM", "text/html"),
            ("app.min.js", "text/javascript"),
            ("v1.2/data.json", "application/json"),
            ("fonts/inter.woff2", "font/woff2"),
            ("download.bin", GENERIC_MEDIA_TYPE),
            ("LICENSE", GENERIC_MEDIA_TYPE),
            ("archive.v2/README", GENERIC_MEDIA_TYPE),
            ("", GENERIC_MEDIA_TYPE),
        ];
        for (path, expected) in cases {
            let answered = media_type_of_path(path);
            assert_eq!(
                answered, *expected,
                "case {path:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    #[test]
    fn a_path_that_names_no_media_type_answers_none() {
        // The rows span what the Option-returning reading generalises over: an extension
        // the catalogue above carries, one only the registry's table carries, an
        // upper-case extension, a dotted name, a name that is all extension, a name with
        // no extension at all, and an extension nothing publishes.
        let cases: &[(&str, Option<&str>)] = &[
            ("index.html", Some("text/html")),
            ("notes/guide.md", Some("text/markdown")),
            ("DATA.JSON", Some("application/json")),
            ("app.min.js", Some("text/javascript")),
            ("docs/.gitignore", None),
            ("docs/README", None),
            ("", None),
            ("payload.not-an-extension", None),
        ];
        for (path, expected) in cases {
            let answered = media_type_named_by_path(path);
            assert_eq!(
                answered.as_deref(),
                *expected,
                "case {path:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }
}
