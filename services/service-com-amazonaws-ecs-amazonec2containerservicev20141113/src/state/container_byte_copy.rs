// SPDX-License-Identifier: CC0-1.0

//! The utilities a container's program ALLOCATES and MOVES bytes with: `dd`, and the two that
//! set a file's size.
//!
//! # The rule this module implements
//!
//! A container definition's `command` is "the command that's passed to the container", so what
//! the container's program does is what that program's own utilities do
//! ([`super::container_shell`]). One of the things a containerised program routinely does is
//! ALLOCATE a block of bytes in its own filesystem: a payload to hand on, a file of a stated
//! size to read back, or a BALLAST — a file written to the container's shared-memory filesystem
//! so the container occupies the memory a workload under test is supposed to occupy. The
//! utilities a program does that with are the copy (`dd`, "copy a file, converting and
//! formatting according to the operands") and the two that SET a file's size (`truncate`,
//! "shrink or extend the size of each FILE to the specified size", and `fallocate`, which
//! "allocates ... blocks ... to a file"), and each of them leaves those bytes in the
//! container's own filesystem, reports what it moved and answers success — so the commands a
//! program chains AFTER the allocation (`allocate && report`) are commands that run.
//!
//! A container whose session performed none of them would answer such a program the status of a
//! utility it has no program for, and every command chained after the allocation would be a
//! command that never ran: the container would write nothing, and its log stream — which the
//! driver creates whatever the program then does
//! ([`super::container_logs`]) — would stay empty.
//!
//! # One reading of the copy, not two
//!
//! `dd` is NOT read a second time here. The one reading of that utility in this workspace is
//! the one an Amazon EC2 guest's copies take
//! ([`::service_com_amazonaws_ec2_amazonec2::state::guest_disk_io::copy_over_files`]) — its
//! operands, the character devices it reads (`/dev/zero` and the random sources) and writes
//! (`/dev/null`), the bytes it moves, and the transfer report it writes to standard error — and
//! what this module adds is the TREE those bytes land in: the container's own filesystem
//! ([`super::container_filesystem`]), reached through the one seam a program of a session reaches
//! a session's files through. A container addresses no block device of its own, so the copy is
//! performed over its files and nothing else.
//!
//! # Bounds
//!
//! Nothing here opens a path of the host: every byte lands in the in-memory filesystem of the
//! container it was written for, which refuses a write past its own ceiling
//! ([`super::container_filesystem::CONTAINER_LAYER_LIMITS`], and past what the layers of the
//! whole store may hold at once) and makes such an allocation the SHORT one a filesystem with no
//! room answers.
//!
//! The bytes one RUN may allocate are bounded on top of that, and as a TOTAL rather than per
//! command ([`MAX_RUN_ALLOCATED_BYTES`], [`ContainerAllocations`]): one record of what a run has
//! allocated is held for the whole run and charged by every one of these utilities, so what a
//! program can make this process materialise does not grow with the number of commands it
//! writes. A size past what is left of it is answered the way a filesystem with no room is
//! ([`NO_SPACE`]), and the per-file ceiling is [`MAX_ALLOCATED_FILE_BYTES`].

use ::service_com_amazonaws_ec2_amazonec2::state::guest_disk_io::GuestDisks;
use ::service_common::posix_shell_files::ShellFiles;
use ::service_common::posix_shell_session::ProgramFiles;

use super::container_filesystem::ContainerFilesystem;

/// The utility that COPIES bytes: `dd`, named by the one reading of it this workspace has.
pub const COPY_BYTES_COMMAND: &str =
    ::service_com_amazonaws_ec2_amazonec2::state::guest_disk_io::COPY_PROGRAM;

/// The utility that sets a file's size: "truncate — shrink or extend the size of each FILE to
/// the specified size".
pub const TRUNCATE_COMMAND: &str = "truncate";

/// The utility that ALLOCATES a file's blocks: `fallocate`, which "is used to manipulate the
/// allocated disk space for a file ... for the byte range starting at offset and continuing for
/// length bytes". Growing a file to a length is the one of its forms a program allocating a
/// ballast writes, and it is the same effect as the size above.
pub const FALLOCATE_COMMAND: &str = "fallocate";

/// How the two utilities above are given the size they set: `truncate -s SIZE` ("set or adjust
/// the file size by SIZE bytes") and `fallocate -l LENGTH` ("the length of the range ... in
/// bytes").
const SIZE_OPTION: &str = "-s";
const LENGTH_OPTION: &str = "-l";

/// The longest file either of those two utilities may size. THIS NUMBER IS THE EMULATOR'S, not
/// a limit of the utility: the bytes are materialised in this process, so a size a
/// caller-supplied program states is bounded here — and it is stated as what the container's own
/// filesystem will hold anyway
/// ([`super::container_filesystem::CONTAINER_LAYER_LIMITS`]), so no size that filesystem has
/// room for is refused by this bound, and a larger one is refused the way the filesystem refuses
/// it.
pub const MAX_ALLOCATED_FILE_BYTES: usize =
    super::container_filesystem::CONTAINER_LAYER_LIMITS.bytes;

/// How many bytes ONE container's run may allocate through these utilities in TOTAL, over every
/// command of its program. THIS NUMBER IS THE EMULATOR'S, under [`MAX_ALLOCATED_FILE_BYTES`]'
/// rule applied to the RUN rather than to one file: a program may write as many of these commands
/// as its step budget allows ([`super::container_shell::MAX_COMMANDS_PER_RUN`]), so without a
/// total the bytes one run could make this process materialise would be the PRODUCT of its
/// commands and that per-file ceiling. One file's worth, so the one ballast a container's program
/// legitimately allocates is performed whole and a program that asks for ballast after ballast is
/// answered the way a filesystem with no room is.
pub const MAX_RUN_ALLOCATED_BYTES: usize = MAX_ALLOCATED_FILE_BYTES;

/// What a utility of this module reports for a file it has no room for, in the words a filesystem
/// with none answers a write with.
const NO_SPACE: &str = "No space left on device";

/// ... and for a size past what one file may be at all, in the words the system answers such a
/// request with.
const FILE_TOO_LARGE: &str = "File too large";

/// The byte the utilities that SIZE a file extend one with: a file "extended ... the extended
/// part reads as zero bytes".
const ZERO_BYTE: char = '\0';

/// The status one of these utilities exits with when it did what it was asked: "exit status 0 if
/// OK", which is what the copy's own answer is read against.
const SUCCEEDED_STATUS: i32 = 0;

/// What performing one of these utilities produced: the status it answers and what it wrote on
/// each of its streams, which the session carrying it then plumbs through its own redirections.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovedBytes {
    /// Whether the utility did what it was asked.
    pub succeeded: bool,
    /// What it wrote to standard output.
    pub output: String,
    /// What it wrote to standard error — the transfer report a copy writes there, and the
    /// diagnostic of one that could not be performed.
    pub errors: String,
}

/// What ONE container's run has ALLOCATED so far, and what it may still allocate
/// ([`MAX_RUN_ALLOCATED_BYTES`]).
///
/// Held for the whole run by the session performing its program and charged by every one of these
/// utilities, so the bound is on the run's TOTAL and not on each of its commands. It is the same
/// record a guest's own copies are charged against — one reading of that budget, as the copy
/// itself is one reading of the utility — minted here with the total a container's run is given
/// rather than a machine's.
#[derive(Debug, Clone)]
pub struct ContainerAllocations {
    /// The record the shared reading of the copy charges, and which the sizes below charge too.
    budget: GuestDisks,
}

impl Default for ContainerAllocations {
    fn default() -> Self {
        Self::new()
    }
}

impl ContainerAllocations {
    /// The budget of a run that has allocated nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self {
            budget: GuestDisks::none().with_transfer_budget(MAX_RUN_ALLOCATED_BYTES),
        }
    }

    /// How many bytes this run may still allocate.
    #[must_use]
    pub fn left(&self) -> usize {
        self.budget.allowance()
    }
}

/// Whether `name` is one of the utilities this module performs.
#[must_use]
pub fn allocates_bytes(name: &str) -> bool {
    name == COPY_BYTES_COMMAND || name == TRUNCATE_COMMAND || name == FALLOCATE_COMMAND
}

/// Whether a `dd` invocation reads its STANDARD INPUT: one that names no input file does, "read
/// from FILE instead of stdin" being what naming one changes.
#[must_use]
pub fn reads_standard_input(name: &str, arguments: &[String]) -> bool {
    name == COPY_BYTES_COMMAND
        && !arguments
            .iter()
            .any(|argument| argument.starts_with("if="))
}

/// Perform the utility `name` with `arguments` over `filesystem`, charged against `allocations`
/// — what the RUN this command belongs to has allocated so far — and `None` for an invocation
/// none of them performs: an operand form they do not read, which is a command the container has
/// no program for.
///
/// `standard_input` is what the stage before the command wrote, for a copy that reads it.
pub fn moved_bytes(
    allocations: &ContainerAllocations,
    name: &str,
    arguments: &[String],
    standard_input: Option<&str>,
    filesystem: &mut ContainerFilesystem,
) -> Option<MovedBytes> {
    match name {
        COPY_BYTES_COMMAND => {
            let mut files = SessionFiles { filesystem };
            let streams = ::service_com_amazonaws_ec2_amazonec2::state::guest_disk_io::copy_over_files(
                &allocations.budget,
                arguments,
                standard_input,
                &mut files,
            )?;
            Some(MovedBytes {
                succeeded: streams.status == SUCCEEDED_STATUS,
                output: joined(&streams.output),
                errors: joined(&streams.errors),
            })
        }
        TRUNCATE_COMMAND => {
            sized_file(allocations, TRUNCATE_COMMAND, SIZE_OPTION, arguments, filesystem)
        }
        FALLOCATE_COMMAND => sized_file(
            allocations,
            FALLOCATE_COMMAND,
            LENGTH_OPTION,
            arguments,
            filesystem,
        ),
        _ => None,
    }
}

/// The lines `lines` are as one stream's text: each line and the newline that ended it.
fn joined(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<Vec<String>>()
        .concat()
}

/// Perform `name`, the utility that SETS the size of the file its operand names, reading that
/// size from the option `option` — and `None` for an invocation it does not read: one naming no
/// size, no file, more than one file, or an option outside the one above.
///
/// A file EXTENDED to the size reads as zero bytes over the part that was added ("if a FILE is
/// larger than the specified size, the extra data is lost; if a FILE is shorter, it is extended
/// and the sparse extended part reads as zero bytes"), and one SHRUNK to it holds its first
/// `size` bytes. A size past the per-file ceiling, past what is left of the RUN's own allocation
/// total, or a file the container's filesystem will not take, is the failure the utility reports
/// on standard error. What the file comes to is charged against that total, so the bytes the
/// commands of one run allocate are bounded together rather than one at a time.
fn sized_file(
    allocations: &ContainerAllocations,
    name: &str,
    option: &str,
    arguments: &[String],
    filesystem: &mut ContainerFilesystem,
) -> Option<MovedBytes> {
    let mut words = arguments.iter();
    let mut size: Option<usize> = None;
    let mut path: Option<&str> = None;
    while let Some(word) = words.next() {
        if word == option {
            size = Some(byte_count(words.next()?)?);
            continue;
        }
        if let Some(joined) = word.strip_prefix(option) {
            size = Some(byte_count(joined)?);
            continue;
        }
        if word.starts_with('-') || path.is_some() {
            // An option this utility does not read, or a second file: a form the container has
            // no program for rather than one performed over the first file alone.
            return None;
        }
        path = Some(word.as_str());
    }
    let (size, path) = (size?, path?);
    if size > MAX_ALLOCATED_FILE_BYTES {
        return Some(size_refused(name, path, size, FILE_TOO_LARGE));
    }
    if size > allocations.left() {
        // The run has allocated as much as it may ([`MAX_RUN_ALLOCATED_BYTES`]), which is what a
        // filesystem with no room left answers a write with.
        return Some(size_refused(name, path, size, NO_SPACE));
    }
    let mut contents = filesystem.read(path).unwrap_or_default();
    if contents.len() > size {
        // "if a FILE is larger than the specified size, the extra data is lost": the file keeps
        // its first `size` bytes, cut on a character boundary so what is left is still text.
        let mut at = size;
        while at > 0 && !contents.is_char_boundary(at) {
            at -= 1;
        }
        contents.truncate(at);
    }
    if contents.len() < size {
        // "... if a FILE is shorter, it is extended and the extended part reads as zero bytes".
        contents.extend(::std::iter::repeat_n(ZERO_BYTE, size - contents.len()));
    }
    match filesystem.write(path, &contents, false) {
        Ok(()) => {
            // The bytes the file came to are the bytes this run allocated.
            allocations.budget.charge(size);
            Some(MovedBytes {
                succeeded: true,
                ..MovedBytes::default()
            })
        }
        Err(refusal) if refusal.message() == NO_SPACE => {
            Some(size_refused(name, path, size, NO_SPACE))
        }
        Err(refusal) => Some(open_refused(name, path, refusal.message())),
    }
}

/// What one of those utilities writes about a SIZE it could not set, in the wording each of them
/// reports one with: `truncate` names the file and the size it was asked for ("truncate: failed
/// to truncate 'f' at 64 bytes: File too large") while `fallocate` names its own call
/// ("fallocate: fallocate failed: No space left on device").
fn size_refused(name: &str, path: &str, size: usize, why: &str) -> MovedBytes {
    let said = if name == FALLOCATE_COMMAND {
        format!("{name}: {name} failed: {why}\n")
    } else {
        format!("{name}: failed to truncate '{path}' at {size} bytes: {why}\n")
    };
    MovedBytes {
        succeeded: false,
        output: String::new(),
        errors: said,
    }
}

/// ... and about a file it could not OPEN at all, which is the other failure either of them
/// reports: "truncate: cannot open 'f' for writing: Is a directory".
fn open_refused(name: &str, path: &str, why: &str) -> MovedBytes {
    MovedBytes {
        succeeded: false,
        output: String::new(),
        errors: format!("{name}: cannot open '{path}' for writing: {why}\n"),
    }
}

/// The byte count `value` states, in the multiplicative suffixes these utilities read ("SIZE ...
/// may be followed by one of the following multiplicative suffixes", `truncate(1)`), and `None`
/// for a value that states none.
///
/// NOT read a second time here: it is the same table the copy reads its own sizes with, and the
/// one reading of it this workspace has.
fn byte_count(value: &str) -> Option<usize> {
    ::service_com_amazonaws_ec2_amazonec2::state::guest_disk_io::block_bytes(value)
}

/// The container's filesystem as the PROGRAM of a session reaches it
/// ([`ProgramFiles`]): the one seam the shared reading of the copy reads and writes a session's
/// files through, so the bytes a copy moves land in the container's own layer or in the volume
/// its path lies in, exactly as the bytes a redirection of the same program writes do.
#[derive(Debug)]
struct SessionFiles<'a> {
    /// The filesystem of the container whose program is being performed.
    filesystem: &'a mut ContainerFilesystem,
}

impl ProgramFiles for SessionFiles<'_> {
    /// What reading `path` answers, and `None` for a path this filesystem holds nothing at.
    fn read(&self, path: &str) -> Option<String> {
        self.filesystem.read(path).ok()
    }

    /// Write `contents` at `path`, replacing what is there — `false` for a write this
    /// filesystem refused, which is what makes a copy into a tree with no room a short one.
    fn write(&mut self, path: &str, contents: &str) -> bool {
        self.filesystem.write(path, contents, false).is_ok()
    }

    /// Remove the file at `path`, answering whether there was one to remove.
    fn remove(&mut self, path: &str) -> bool {
        self.filesystem.remove_file(path).is_ok()
    }

    /// The names directly under the directory `path`, which is the container's own listing of
    /// it.
    fn entries_in(&self, path: &str) -> Vec<String> {
        self.filesystem.entry_names(path)
    }

    /// Make `path` a directory of the container's filesystem, with every directory above it.
    fn make_directories(&mut self, path: &str) -> bool {
        ShellFiles::make_directories(self.filesystem, path).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A filesystem of a container nothing has run in yet, which is what the utilities below
    /// work over.
    fn filesystem() -> ContainerFilesystem {
        ContainerFilesystem::new(None, Vec::new())
    }

    /// The allocation record of a run that has allocated nothing yet.
    fn allocations() -> ContainerAllocations {
        ContainerAllocations::new()
    }

    /// RULE: a copy from the zero device ALLOCATES the bytes it was asked for in the container's
    /// own filesystem and answers success — over a table of sizes, block sizes and sources, so
    /// what is asserted is the rule and not one invocation.
    #[test]
    fn a_copy_allocates_the_bytes_it_was_asked_for() {
        // (case, the words after the utility's name, the bytes the file holds afterwards)
        let rows: [(&str, &[&str], usize); 5] = [
            (
                "one block of a kibibyte",
                &["if=/dev/zero", "of=/dev/shm/ballast", "bs=1K", "count=1"],
                1024,
            ),
            (
                "many blocks",
                &["if=/dev/zero", "of=/dev/shm/ballast", "bs=4K", "count=16"],
                64 * 1024,
            ),
            (
                "the default block size",
                &["if=/dev/zero", "of=/dev/shm/ballast", "count=2"],
                1024,
            ),
            (
                "a mebibyte-sized ballast",
                &["if=/dev/zero", "of=/dev/shm/ballast", "bs=1M", "count=2"],
                2 * 1024 * 1024,
            ),
            (
                "the random source, with the report suppressed",
                &[
                    "if=/dev/urandom",
                    "of=/dev/shm/ballast",
                    "bs=512",
                    "count=4",
                    "status=none",
                ],
                2048,
            ),
        ];
        for (case, words, expected) in rows {
            let words: Vec<String> = words.iter().map(|word| (*word).to_string()).collect();
            let mut files = filesystem();
            let moved = moved_bytes(&allocations(), COPY_BYTES_COMMAND, &words, None, &mut files)
                .unwrap_or_else(|| panic!("case {case:?}: the copy was performed by nothing"));
            assert!(
                moved.succeeded,
                "case {case:?}: expected the copy to succeed, got {moved:?}"
            );
            let held = files
                .read("/dev/shm/ballast")
                .unwrap_or_else(|_| panic!("case {case:?}: the allocated file was not written"));
            assert_eq!(
                held.len(),
                expected,
                "case {case:?}: expected {expected} bytes allocated, got {}",
                held.len()
            );
            assert!(
                moved.output.is_empty(),
                "case {case:?}: a copy into a file writes nothing on standard output, got {:?}",
                moved.output
            );
        }
    }

    /// RULE: the copy REPORTS what it moved on standard error, in the utility's own form, unless
    /// the invocation asked for no report.
    #[test]
    fn the_copy_reports_the_records_it_moved() {
        let words: Vec<String> = ["if=/dev/zero", "of=/dev/shm/ballast", "bs=1K", "count=8"]
            .iter()
            .map(|word| (*word).to_string())
            .collect();
        let mut files = filesystem();
        let moved = moved_bytes(&allocations(), COPY_BYTES_COMMAND, &words, None, &mut files)
            .expect("the copy was performed by nothing");
        assert!(
            moved.errors.contains("8+0 records in") && moved.errors.contains("8+0 records out"),
            "expected the record counts the copy moved, got {:?}",
            moved.errors
        );
        assert!(
            moved.errors.contains("8192 bytes"),
            "expected the bytes the copy moved, got {:?}",
            moved.errors
        );
        let quiet: Vec<String> = words
            .iter()
            .cloned()
            .chain(["status=none".to_string()])
            .collect();
        let silent = moved_bytes(
            &allocations(),
            COPY_BYTES_COMMAND,
            &quiet,
            None,
            &mut filesystem(),
        )
        .expect("the copy was performed by nothing");
        assert!(
            silent.errors.is_empty(),
            "expected no report where the invocation suppressed it, got {:?}",
            silent.errors
        );
    }

    /// RULE: the utilities that SET a file's size extend it to that size with zero bytes, shrink
    /// a longer one to it, and read the size in the multiples they publish.
    #[test]
    fn a_sized_file_holds_exactly_that_many_bytes() {
        // (case, the utility, the words after its name, the bytes the file holds afterwards)
        let rows: [(&str, &str, &[&str], usize); 5] = [
            ("a size in bytes", TRUNCATE_COMMAND, &["-s", "64", "/tmp/f"], 64),
            (
                "a size in kibibytes",
                TRUNCATE_COMMAND,
                &["-s", "2K", "/tmp/f"],
                2048,
            ),
            (
                "the size joined to its option",
                TRUNCATE_COMMAND,
                &["-s4K", "/tmp/f"],
                4096,
            ),
            (
                "a length in mebibytes",
                FALLOCATE_COMMAND,
                &["-l", "1M", "/tmp/f"],
                1024 * 1024,
            ),
            (
                "a length in decimal kilobytes",
                FALLOCATE_COMMAND,
                &["-l", "3KB", "/tmp/f"],
                3000,
            ),
        ];
        for (case, name, words, expected) in rows {
            let words: Vec<String> = words.iter().map(|word| (*word).to_string()).collect();
            let mut files = filesystem();
            let moved = moved_bytes(&allocations(), name, &words, None, &mut files)
                .unwrap_or_else(|| panic!("case {case:?}: the size was performed by nothing"));
            assert!(
                moved.succeeded,
                "case {case:?}: expected the file to be sized, got {moved:?}"
            );
            let held = files
                .read("/tmp/f")
                .unwrap_or_else(|_| panic!("case {case:?}: the sized file was not written"));
            assert_eq!(
                held.len(),
                expected,
                "case {case:?}: expected {expected} bytes, got {}",
                held.len()
            );
        }
        // A file SHRUNK to a size holds its first bytes and nothing after them.
        let mut files = filesystem();
        files
            .write("/tmp/held", "0123456789", false)
            .expect("the file was written");
        let words: Vec<String> = ["-s", "4", "/tmp/held"]
            .iter()
            .map(|word| (*word).to_string())
            .collect();
        let moved = moved_bytes(&allocations(), TRUNCATE_COMMAND, &words, None, &mut files)
            .expect("the size was performed by nothing");
        assert!(moved.succeeded, "expected the file to be shrunk, got {moved:?}");
        let held = files.read("/tmp/held").expect("the file is still there");
        assert_eq!(held, "0123", "expected the first bytes alone, got {held:?}");
    }

    /// RULE: an invocation form these utilities do not read is performed by NONE of them, rather
    /// than answered as one that did something else.
    #[test]
    fn a_form_the_container_has_no_program_for_is_performed_by_nothing() {
        // (case, the utility, the words after its name)
        let rows: [(&str, &str, &[&str]); 5] = [
            ("a copy operand it does not read", COPY_BYTES_COMMAND, &["nowhere=1"]),
            (
                "a copy flag value it does not know",
                COPY_BYTES_COMMAND,
                &["if=/dev/zero", "of=/tmp/f", "count=1", "conv=unknown"],
            ),
            ("a size with no file", TRUNCATE_COMMAND, &["-s", "64"]),
            ("a file with no size", TRUNCATE_COMMAND, &["/tmp/f"]),
            (
                "an option it does not read",
                FALLOCATE_COMMAND,
                &["-x", "-l", "1K", "/tmp/f"],
            ),
        ];
        for (case, name, words) in rows {
            let words: Vec<String> = words.iter().map(|word| (*word).to_string()).collect();
            let answered = moved_bytes(&allocations(), name, &words, None, &mut filesystem());
            assert!(
                answered.is_none(),
                "case {case:?}: expected no program to perform it, got {answered:?}"
            );
        }
        assert!(
            allocates_bytes(COPY_BYTES_COMMAND)
                && allocates_bytes(TRUNCATE_COMMAND)
                && allocates_bytes(FALLOCATE_COMMAND)
                && !allocates_bytes("echo"),
            "the catalog names exactly the utilities this module performs"
        );
    }

    /// RULE: a size past what this emulator materialises, and a copy past what the filesystem
    /// will hold, are the failures the utilities report rather than silent successes.
    #[test]
    fn an_allocation_past_what_the_filesystem_holds_fails() {
        let too_large = (MAX_ALLOCATED_FILE_BYTES + 1).to_string();
        let words = vec!["-s".to_string(), too_large, "/tmp/f".to_string()];
        let moved = moved_bytes(
            &allocations(),
            TRUNCATE_COMMAND,
            &words,
            None,
            &mut filesystem(),
        )
        .expect("the size was performed by nothing");
        assert!(
            !moved.succeeded && moved.errors.contains(TRUNCATE_COMMAND),
            "expected the utility's own failure for a size past the ceiling, got {moved:?}"
        );
    }

    /// RULE: the bytes ONE RUN may allocate are bounded as a TOTAL over its commands — the
    /// allocation record it holds is charged by every one of these utilities, so a program that
    /// asks for allocation after allocation is answered the way a filesystem with no room is
    /// rather than growing this process once per command.
    #[test]
    fn the_bytes_one_run_may_allocate_are_bounded_over_its_commands() {
        let allocations = allocations();
        let mut files = filesystem();
        // Each command allocates a sixty-fourth of the run's whole total, over the SAME file —
        // so what the filesystem holds stays one file's worth and what is being asserted is the
        // run's total rather than the filesystem's own ceiling.
        let each = MAX_RUN_ALLOCATED_BYTES / 64;
        let mut performed = 0_usize;
        for index in 0..128 {
            let words = vec![
                "-l".to_string(),
                each.to_string(),
                "/dev/shm/ballast".to_string(),
            ];
            let moved = moved_bytes(&allocations, FALLOCATE_COMMAND, &words, None, &mut files)
                .expect("the size was performed by nothing");
            if moved.succeeded {
                performed += 1;
            } else {
                assert!(
                    moved.errors.contains(NO_SPACE),
                    "command {index}: expected the refusal of a filesystem with no room, got \
                     {moved:?}"
                );
            }
        }
        assert_eq!(
            performed, 64,
            "expected the run's total of {MAX_RUN_ALLOCATED_BYTES} bytes to stop the \
             allocations, got {performed} of 128 commands performed"
        );
        assert_eq!(
            allocations.left(),
            0,
            "expected the run to have spent its whole allocation total, got {} bytes left",
            allocations.left()
        );
    }
}
