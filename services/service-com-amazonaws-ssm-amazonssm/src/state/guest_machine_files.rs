// SPDX-License-Identifier: CC0-1.0

//! The FILES OF THE MACHINE a program the guest's interpreter runs reads and writes.
//!
//! # The rule this module implements
//!
//! A program an interpreter of a guest runs is a program ON that machine: the files it opens
//! are the machine's own, at the paths the commands around it name. "The SSM agent writes the
//! resolved `commands` of an `aws:runShellScript` step into a script file and runs that file
//! with the guest's shell", so the lines of one invocation are one script — a line redirects a
//! command's output into a file, the next line hands that path to the interpreter, and the
//! program reads what the line before it wrote; a file the PROGRAM writes is there for the
//! lines after it and for the next invocation, because it is the machine's storage it was
//! written on. An interpreter whose programs reach no file of the machine implements none of
//! that: the universal shape of an in-guest probe — collect into a file with one command, read
//! it with the next — reads nothing at all.
//!
//! # How it is implemented
//!
//! The one contained Python engine this workspace embeds serves its guest's file calls out of
//! an in-memory filesystem of its own ([`::service_com_amazonaws_lambda_awsgirapiservice::state::execution::python`],
//! whose storage is a Lambda execution environment's `/tmp` for an invocation of a function).
//! A program of a MACHINE is run with that storage served at the machine's own root instead, so
//! every path the program names is a path of the machine — and this module is the two crossings
//! of the boundary between that storage and the SESSION's tree, which is the machine's own
//! ([`::service_common::posix_shell_session::ProgramFiles`], the one seam a program of a
//! session reaches its files through):
//!
//! * what the machine HOLDS is handed to the run before a line of the program is read
//!   ([`held_by_the_machine`]), bounded in how many files, how large a file and how many bytes
//!   one program is handed;
//! * what the program LEFT is kept on the machine afterwards ([`keep_what_was_left`]): the
//!   files it wrote or changed and the ones it removed, which the run reports as the difference
//!   from what it was handed, so what crosses back is what the program really changed and a
//!   file it only read is not rewritten.
//!
//! A file of a machine's storage is BYTES — a program writes an object it fetched, a slice of
//! one, a digest — so both crossings carry the file's own bytes, base64 where a document holds
//! them ([`::service_common::posix_shell_session::ProgramFiles::read_bytes`], the seam that
//! reaches them). Carrying text instead would hand the program a corrupted file and keep a
//! corrupted one: the bytes of an object are not a string.
//!
//! Nothing here opens a host path: both sides are trees this process holds in memory, and a
//! path is a key of one of them.

use ::std::collections::BTreeMap;

use ::service_common::posix_shell_session::ProgramFiles;

/// Where the writable storage of a guest program's run is served: the MACHINE's own root, so a
/// path the program names is the path the commands of the script name.
pub(super) const GUEST_STORAGE_ROOT: &str = "/";

/// How many files of the machine's storage ONE program is handed, how large one of them may be
/// and how many bytes they come to between them.
///
/// EMULATOR ceilings, not a limit of the service: the tree is this process's memory and the
/// crossing is made per invocation of the interpreter, so what one script can make this process
/// copy is bounded here. A file larger than one of them is left out rather than truncated — a
/// program handed half a file would read a file that was never written — and the same bounds are
/// stated to the run for what it hands back.
///
/// The sizes are stated for what a TRANSFER of the guest's own AWS CLI leaves on the machine
/// (`super::guest_aws_cli::MAX_TRANSFERRED_BYTES`, which is the machine's own storage): the
/// universal shape of an in-guest job is a command that fetches an object into a file and a
/// program that then computes over that file, so a ceiling below what such a transfer leaves
/// would hand that program nothing where the command before it had just written the file.
pub(super) const MAX_STORAGE_FILES: usize = 512;

/// See [`MAX_STORAGE_FILES`].
pub(super) const MAX_STORAGE_FILE_BYTES: usize = 4 * 1024 * 1024;

/// See [`MAX_STORAGE_FILES`].
pub(super) const MAX_STORAGE_BYTES: usize = 8 * 1024 * 1024;

/// How deep into the machine's storage the crossing walks.
pub(super) const MAX_STORAGE_DEPTH: usize = 24;

/// What the machine the program runs on HOLDS: the DIRECTORIES of its storage and every file of
/// it, keyed by absolute path and carrying the BYTES that file holds as base64, within the
/// bounds above.
///
/// Read through the session's own seam, which is the one tree the commands of the script read
/// and write, so what the program is handed is what those commands left — as the bytes they are,
/// because that is what a file of that storage holds.
///
/// The directories cross as well as the files: a machine HAS directories of its own, and a
/// program writing `/tmp/manifest.json` on a machine whose `/tmp` is a directory writes a file
/// there rather than failing for a directory nothing holds — an `open` for writing creates the
/// file and never the directories above it.
pub(super) fn held_by_the_machine(files: &dyn ProgramFiles) -> HeldByTheMachine {
    let mut held = HeldByTheMachine::default();
    let mut bytes = 0;
    walked(files, GUEST_STORAGE_ROOT, MAX_STORAGE_DEPTH, &mut held, &mut bytes);
    held
}

/// What the machine holds, as the run is handed it: its directories, and its files by path.
#[derive(Debug, Default)]
pub(super) struct HeldByTheMachine {
    /// Every directory of the machine's storage the walk reached, in path order.
    pub(super) directories: Vec<String>,
    /// Every file it holds, keyed by absolute path, carrying the base64 of its bytes.
    pub(super) files: BTreeMap<String, String>,
}

/// `bytes` as a document carries the content of a file: base64, which is how bytes that are no
/// text at all cross a JSON boundary — through the one encoder this crate already carries.
fn encoded(bytes: &[u8]) -> String {
    ::aws_smithy_types::base64::encode(bytes)
}

/// The bytes `encoded` carries, and none for a value that is no base64 at all.
fn decoded(encoded: &str) -> Option<Vec<u8>> {
    ::aws_smithy_types::base64::decode(encoded).ok()
}

/// Collect what lies under the directory `path` into `held`, with `bytes` as how many bytes its
/// files come to so far and `depth` as how much further the walk may descend.
fn walked(
    files: &dyn ProgramFiles,
    path: &str,
    depth: usize,
    held: &mut HeldByTheMachine,
    bytes: &mut usize,
) {
    if depth == 0 {
        return;
    }
    for name in files.entries_in(path) {
        if held.files.len() >= MAX_STORAGE_FILES
            || held.directories.len() >= MAX_STORAGE_FILES
            || *bytes >= MAX_STORAGE_BYTES
        {
            return;
        }
        let under = format!("{}/{name}", path.trim_end_matches('/'));
        match files.read_bytes(&under) {
            // A file: handed to the program as it stands, unless it is larger than one file of
            // this crossing may be.
            Some(contents) => {
                if contents.len() > MAX_STORAGE_FILE_BYTES {
                    continue;
                }
                *bytes = bytes.saturating_add(contents.len());
                held.files.insert(under, encoded(&contents));
            }
            // Not a file: a directory of the machine, handed over as one and walked for what it
            // holds.
            None => {
                held.directories.push(under.clone());
                walked(files, &under, depth - 1, held, bytes);
            }
        }
    }
}

/// What a program LEFT on the machine's storage, as the run reports it: the files it wrote or
/// changed, and the paths it removed.
#[derive(Debug, Default)]
pub(super) struct LeftOnTheMachine {
    /// The files the program wrote or changed, keyed by absolute path, carrying the base64 of
    /// the bytes it left in them.
    pub(super) written: BTreeMap<String, String>,
    /// The files it removed, which the machine no longer holds.
    pub(super) removed: Vec<String>,
}

impl LeftOnTheMachine {
    /// What the run's answer says the program left, read off the two members the kernel reports
    /// them in — and nothing for an answer that carries neither, which is a run that left the
    /// machine as it was.
    pub(super) fn read(answer: &::serde_json::Value) -> Self {
        let written = answer
            .get("files")
            .and_then(::serde_json::Value::as_object)
            .map(|written| {
                written
                    .iter()
                    .filter_map(|(path, contents)| {
                        Some((path.clone(), contents.as_str()?.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let removed = answer
            .get("removed")
            .and_then(::serde_json::Value::as_array)
            .map(|removed| {
                removed
                    .iter()
                    .filter_map(|path| Some(path.as_str()?.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        Self { written, removed }
    }
}

/// Keep what the program left on the machine's own storage: write every file it wrote or
/// changed, and remove every file it removed.
///
/// A write the machine's storage will not take — a path a program may only read, a path it
/// holds a directory at, or a write past one of its own bounds — is one the program's work did
/// not leave behind, exactly as it is for a write the script's own commands make: the tree's
/// refusal stands, and nothing is reported for it here.
pub(super) fn keep_what_was_left(files: &mut dyn ProgramFiles, left: &LeftOnTheMachine) {
    for (path, contents) in &left.written {
        let Some(contents) = decoded(contents) else {
            continue;
        };
        if files.write_bytes(path, &contents) {
            continue;
        }
        // The directories above it first, for a file the program made in a directory the
        // machine did not hold yet — which is what the shell's own `mkdir -p` does for one.
        if let Some(directory) = ::service_common::posix_shell_volume::parent_path(path) {
            if files.make_directories(&directory) {
                files.write_bytes(path, &contents);
            }
        }
    }
    for path in &left.removed {
        files.remove(path);
    }
}
