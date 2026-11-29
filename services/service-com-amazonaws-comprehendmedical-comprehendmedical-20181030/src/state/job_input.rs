// SPDX-License-Identifier: CC0-1.0

//! Where an asynchronous job's INPUT is, and whether this account's object storage holds
//! it.
//!
//! # The rule
//!
//! `InputDataConfig` is "the name of the S3 bucket and the path to the files to be
//! analyzed", and its `S3Key` is "the path to the input data FILES in the S3 bucket"
//! (`smithy_query(query="shape",shape="InputDataConfig")`) — a folder holding the
//! documents of the job, not the key of one document. A submission is therefore resolved
//! against that folder before a `JobId` exists: a job reads the documents under it, so a
//! location this account's object storage holds no document under backs no job at all,
//! and the submission is refused with the modelled `ResourceNotFoundException` ("The
//! resource identified by the specified Amazon Resource Name (ARN) was not found")
//! carrying the one sentence this service states for it ([`INPUT_FOLDER_ABSENT`]), with
//! nothing minted and nothing recorded.
//!
//! Read as a FOLDER is what makes the key of a single document a location holding no
//! document: nothing is under `notes/visit.txt/`, so a per-document key is refused while
//! the folder that holds that document starts a job.
//!
//! The question is put to the emulator's OWN Amazon S3 over its OWN in-process callback —
//! the same hop a job's run reads its documents over ([`super::job_run`]) — and only what
//! the object store ANSWERED is refused, so an emulator assembled with no object storage
//! to ask refuses nothing. Awaited with NO store guard held.

use super::*;

/// What a start call reports for an input location this account's object storage holds no
/// document under: the whole sentence, with no variable part. The failure is about the
/// location, and the caller is told which location by the request it sent, so nothing of
/// that request is echoed back.
pub const INPUT_FOLDER_ABSENT: &str = "The input S3 folder specified does not exist";

/// The delimiter an Amazon S3 key path is written with, and so the character that makes a
/// path a folder rather than the name of one object.
const FOLDER_DELIMITER: char = '/';

/// The most keys ONE look at an input location reads: the check reads a single page of the
/// listing, so no submission can make this process hold an unbounded amount of a
/// listing — and a location whose first page holds nothing but directory markers is
/// reported as holding no document.
const INPUT_FOLDER_PAGE: i32 = 1_000;

/// The key prefix the folder `s3_key` names: the submitted path with the delimiter that
/// makes it a folder, and the whole bucket for a submission that named no path at all.
pub fn input_folder_prefix(s3_key: &str) -> String {
    match s3_key {
        "" => String::new(),
        path if path.ends_with(FOLDER_DELIMITER) => path.to_string(),
        path => format!("{path}{FOLDER_DELIMITER}"),
    }
}

/// Whether `key` names a DOCUMENT of the input rather than the folder itself: a key ending
/// at the delimiter is a directory marker, which is what the run's own listing reads it as
/// ([`super::job_run`]).
fn is_a_document(key: &str) -> bool {
    !key.ends_with(FOLDER_DELIMITER)
}

/// Whether this emulator's own Amazon S3 ANSWERED that it holds no document under the
/// input location `input` names.
///
/// `false` — do not refuse — for every answer that is NOT the store saying there is
/// nothing there: an emulator with no object storage mounted to ask, and an answer that
/// could not be read. A refusal has to be grounded in what the owning service said.
pub async fn input_folder_is_absent(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    input: &InputDataConfig,
) -> bool {
    // Built by the one shared constructor every emulated service reaches object storage
    // through, so this hop is configured exactly as the run's is. The transport is
    // in-process: the endpoint it carries is addressing for the emulator's own router.
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);
    let prefix = input_folder_prefix(input.s3_key.as_deref().unwrap_or_default());
    match client
        .list_objects_v2()
        .bucket(input.s3_bucket.as_str())
        .prefix(&prefix)
        .max_keys(INPUT_FOLDER_PAGE)
        .send()
        .await
    {
        Ok(page) => !page
            .contents()
            .iter()
            .any(|object| object.key().is_some_and(is_a_document)),
        // The store answering that it holds no such bucket is the store saying there is
        // nothing at that location; every other failure answers nothing about it.
        Err(error) => matches!(
            ::service_common::s3_object_read::answered_refusal(&error),
            ::service_common::s3_object_read::ObjectRead::Absent
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a submitted input path is read as a FOLDER, however the caller wrote it, and
    /// a submission that named no path at all is the whole bucket.
    #[test]
    fn a_submitted_input_path_is_read_as_a_folder() {
        // (case, the submitted S3Key, the prefix the folder names)
        let rows: &[(&str, &str, &str)] = &[
            ("a path with a trailing delimiter", "input/", "input/"),
            ("a path without one", "input", "input/"),
            ("a nested path", "visits/2024/", "visits/2024/"),
            ("a nested path without a delimiter", "visits/2024", "visits/2024/"),
            (
                "the key of one document",
                "visits/2024/visit.txt",
                "visits/2024/visit.txt/",
            ),
            ("no path at all", "", ""),
        ];
        for (case, s3_key, expected) in rows {
            let actual = input_folder_prefix(s3_key);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a key ending at the delimiter is a directory marker rather than a document,
    /// so a folder holding only markers holds no document.
    #[test]
    fn only_a_key_that_is_not_a_directory_marker_is_a_document() {
        let rows: &[(&str, &str, bool)] = &[
            ("a document under the folder", "input/doc.txt", true),
            ("a document under a nested folder", "input/deeper/doc.txt", true),
            ("the folder's own marker", "input/", false),
            ("a nested folder's marker", "input/deeper/", false),
        ];
        for (case, key, expected) in rows {
            let actual = is_a_document(key);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected document={expected}, got {actual}"
            );
        }
    }
}
