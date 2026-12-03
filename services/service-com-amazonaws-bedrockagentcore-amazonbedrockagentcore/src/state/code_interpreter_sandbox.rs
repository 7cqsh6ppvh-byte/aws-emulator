// SPDX-License-Identifier: CC0-1.0

//! The ONE filesystem a code interpreter session's three views share.
//!
//! A code interpreter sandbox has three ways in — the file tools (`writeFiles`, `readFiles`,
//! `listFiles`, `removeFiles`), the code a run executes, and the commands a shell performs —
//! and all three address ONE filesystem: a file one of them wrote is a file the other two
//! read. That filesystem is [`super::CodeInterpreterSessionRecord::files`], held in this
//! process's memory; this module is how a RUN (a script or a command, neither of which may
//! hold the service's state guard while it runs) reaches it.
//!
//! A run is handed a [`SandboxFilesystem`]: the session's files as they were when the run
//! started, plus a record of what the run itself wrote and removed. While the run lasts every
//! read and write it makes lands here, and when it ends the record is applied back to the
//! session ([`SandboxFilesystem::apply_to`]) under the state guard, against the same
//! workspace ceilings a `writeFiles` call is weighed by — and that record is keyed by paths the
//! RUN chooses, so it is held to the same ceiling as the workspace itself rather than growing
//! while the workspace stays empty. A path is a workspace KEY
//! ([`super::normalize_session_path`]) in both directions, so neither a script nor a command
//! can name anything outside the session's own state, and no host path is ever opened.
//!
//! Beside the workspace, the filesystem a run sees carries what the ENVIRONMENT itself
//! provides: the session's CA store ([`super::code_interpreter_trust_store`]), the files the
//! certificates it was started with are installed as. Those are readable like any other file
//! and belong to no caller — they are not weighed by the workspace ceilings, a write never
//! stores one back, and a session that installed no certificate has none.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use super::{
    normalize_session_path, CodeInterpreterSessionRecord, PathRejection, MAX_SESSION_FILES,
    MAX_SESSION_FILE_BYTES,
};

/// Why a sandbox filesystem call did not do what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxFileError {
    /// The path addresses nothing in the session workspace.
    Path(PathRejection),
    /// There is no file at that path.
    NotFound,
    /// The path names a directory of the workspace rather than a file in it.
    IsDirectory,
    /// The workspace holds as much as it may ([`MAX_SESSION_FILES`],
    /// [`MAX_SESSION_FILE_BYTES`]).
    Full,
}

/// The session workspace as ONE run sees it, and what that run changed in it.
///
/// Reads answer out of [`Self::files`], which is the session's workspace as it was when the
/// run started; a write or a removal changes that map AND is recorded, so what the run did is
/// applied to the live session afterwards rather than from inside the run (which holds no
/// state guard). The per-session ceilings are checked here as well as on the way back, so a
/// run cannot grow this process's memory past them while it lasts.
#[derive(Debug, Default)]
pub struct SandboxFilesystem {
    /// Every file of the workspace, keyed as [`normalize_session_path`] spells it.
    files: BTreeMap<String, Vec<u8>>,
    /// What the ENVIRONMENT provides at the same root: the session's CA store
    /// ([`super::trust_store_files`]), keyed the same way. Read like a workspace file and
    /// owned by no caller, so it is never weighed, written back or evicted.
    provided: BTreeMap<String, Vec<u8>>,
    /// Which keys the SESSION held when this run started, so a key the run itself created and
    /// then removed is no removal the session has to be told about.
    held_at_start: BTreeSet<String>,
    /// The keys this run WROTE, so the session takes exactly those back. Bounded together with
    /// [`Self::removed`] by [`MAX_SESSION_FILES`], the ceiling the workspace itself is held to:
    /// both ledgers are keyed by paths a RUN chooses, so neither may grow past what one
    /// session's workspace may hold.
    written: BTreeSet<String>,
    /// The keys this run REMOVED of the ones the session held, for the same reason and under
    /// the same ceiling.
    removed: BTreeSet<String>,
}

impl SandboxFilesystem {
    /// The workspace of `session`, as the run about to start sees it.
    #[must_use]
    pub fn of_session(session: &CodeInterpreterSessionRecord) -> Self {
        Self {
            files: session
                .files
                .iter()
                .map(|(key, file)| (key.clone(), file.bytes.clone()))
                .collect(),
            provided: super::trust_store_files(&session.trusted_authorities),
            held_at_start: session.files.keys().cloned().collect(),
            written: BTreeSet::new(),
            removed: BTreeSet::new(),
        }
    }

    /// The bytes the filesystem holds at `path`: the workspace's own file, else the one the
    /// environment provides there.
    pub fn read(&self, path: &str) -> Result<&[u8], SandboxFileError> {
        let key = normalize_session_path(path).map_err(SandboxFileError::Path)?;
        match self.files.get(&key).or_else(|| self.provided.get(&key)) {
            Some(bytes) => Ok(bytes),
            None if self.holds_directory(&key) => Err(SandboxFileError::IsDirectory),
            None => Err(SandboxFileError::NotFound),
        }
    }

    /// Put `bytes` at `path`, replacing what the workspace held there.
    pub fn write(&mut self, path: &str, bytes: Vec<u8>) -> Result<(), SandboxFileError> {
        let key = normalize_session_path(path).map_err(SandboxFileError::Path)?;
        if self.holds_directory(&key) {
            return Err(SandboxFileError::IsDirectory);
        }
        let replaced = self.files.get(&key).map_or(0, Vec::len);
        if !self.files.contains_key(&key) && self.files.len() >= MAX_SESSION_FILES {
            return Err(SandboxFileError::Full);
        }
        // The LEDGERS are keyed by paths the run chooses too, so a run that writes and removes
        // in a loop under fresh names cannot grow them past the ceiling the workspace itself
        // is held to — the workspace being empty at that moment is no room for a ledger entry.
        if !self.written.contains(&key) && self.ledger_entries() >= MAX_SESSION_FILES {
            return Err(SandboxFileError::Full);
        }
        let after = self
            .bytes()
            .saturating_sub(replaced)
            .saturating_add(bytes.len());
        if after > MAX_SESSION_FILE_BYTES {
            return Err(SandboxFileError::Full);
        }
        self.files.insert(key.clone(), bytes);
        self.removed.remove(&key);
        self.written.insert(key);
        Ok(())
    }

    /// Drop the file at `path`.
    ///
    /// A key the SESSION held is recorded as removed, because the session has to be told; one
    /// this run itself created is not — there is nothing of it in the session to take away, so
    /// no ledger entry is kept for it.
    pub fn remove(&mut self, path: &str) -> Result<(), SandboxFileError> {
        let key = normalize_session_path(path).map_err(SandboxFileError::Path)?;
        if self.files.remove(&key).is_none() {
            return Err(SandboxFileError::NotFound);
        }
        self.written.remove(&key);
        if self.held_at_start.contains(&key) {
            self.removed.insert(key);
        }
        Ok(())
    }

    /// How many keys the two ledgers hold between them: what the run has told this filesystem
    /// to carry back to the session.
    fn ledger_entries(&self) -> usize {
        self.written.len().saturating_add(self.removed.len())
    }

    /// Whether the filesystem holds a file at `path`.
    #[must_use]
    pub fn holds(&self, path: &str) -> bool {
        normalize_session_path(path).is_ok_and(|key| {
            self.files.contains_key(&key) || self.provided.contains_key(&key)
        })
    }

    /// Whether some file lies UNDER `key`, which is what makes that key a directory: a file is
    /// keyed by its whole path and no entry of its own is held for a directory, so a directory
    /// exists exactly as long as a file under it does.
    #[must_use]
    pub fn holds_directory(&self, key: &str) -> bool {
        if key.is_empty() {
            return true;
        }
        let prefix = format!("{key}/");
        self.files
            .keys()
            .chain(self.provided.keys())
            .any(|held| held.starts_with(&prefix))
    }

    /// The names directly under the directory `path` names (the workspace root for the empty
    /// path), each once and in path order — what a listing of that directory answers.
    #[must_use]
    pub fn entries_under(&self, path: &str) -> Vec<String> {
        let key = match normalize_session_path(path) {
            Ok(key) => key,
            Err(PathRejection::Empty) => String::new(),
            Err(_) => return Vec::new(),
        };
        let prefix = if key.is_empty() {
            String::new()
        } else {
            format!("{key}/")
        };
        let mut names: BTreeSet<String> = BTreeSet::new();
        for held in self.files.keys().chain(self.provided.keys()) {
            let Some(relative) = held.strip_prefix(prefix.as_str()) else {
                continue;
            };
            let name = match relative.split_once('/') {
                Some((child, _)) => child.to_string(),
                None => relative.to_string(),
            };
            if !name.is_empty() {
                names.insert(name);
            }
        }
        names.into_iter().collect()
    }

    /// Every file of this filesystem, as `(key, bytes)` in key order: what a caller seeds
    /// another view of the same workspace from. The environment's own files are among them,
    /// because a run reads them like any other; a workspace file at the same key wins.
    #[must_use]
    pub fn files(&self) -> Vec<(String, Vec<u8>)> {
        let mut held: BTreeMap<&String, &Vec<u8>> = self.provided.iter().collect();
        held.extend(self.files.iter());
        held.into_iter()
            .map(|(key, bytes)| (key.clone(), bytes.clone()))
            .collect()
    }

    /// How many bytes the WORKSPACE holds across every file in it: what a caller stored, which
    /// is what the session's ceilings weigh. The environment's own files are not a caller's.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.files.values().map(Vec::len).sum()
    }

    /// The files the ENVIRONMENT provides, as `(key, bytes)` in key order: the session's CA
    /// store, which a view that addresses the environment's files by their absolute path seeds
    /// itself from ([`super::run_command`]).
    #[must_use]
    pub fn provided_files(&self) -> Vec<(String, Vec<u8>)> {
        self.provided
            .iter()
            .map(|(key, bytes)| (key.clone(), bytes.clone()))
            .collect()
    }

    /// Whether this run changed the workspace at all.
    #[must_use]
    pub fn changed(&self) -> bool {
        !self.written.is_empty() || !self.removed.is_empty()
    }

    /// Write back to `session` exactly what the run wrote and removed, at `now`.
    ///
    /// Only the keys the run TOUCHED are applied, so a write another call made to this
    /// session while the run was going is left where it is rather than rolled back to the
    /// snapshot this run was handed. Every write is weighed by the session's own ceilings
    /// ([`CodeInterpreterSessionRecord::write_file`]), so a run cannot store what a
    /// `writeFiles` call could not; a write the workspace has no room for is dropped, and
    /// the count of dropped writes is answered so the caller can report it.
    pub fn apply_to(
        &self,
        session: &mut CodeInterpreterSessionRecord,
        now: SystemTime,
        bytes_elsewhere: usize,
    ) -> usize {
        let mut refused = 0usize;
        for key in &self.removed {
            session.files.remove(key);
        }
        for key in &self.written {
            let Some(bytes) = self.files.get(key) else {
                continue;
            };
            if session
                .write_file(key, bytes.clone(), now, bytes_elsewhere)
                .is_err()
            {
                refused = refused.saturating_add(1);
            }
        }
        refused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One session holding `files`, as a run about to start sees it.
    fn sandbox_of(files: &[(&str, &[u8])]) -> SandboxFilesystem {
        let mut session = CodeInterpreterSessionRecord::started(
            1,
            super::super::StartedCodeInterpreterSession {
                code_interpreter_identifier: "aws.codeinterpreter.v1".to_string(),
                session_timeout_seconds: 900,
                ..Default::default()
            },
            SystemTime::now(),
        );
        for (path, bytes) in files {
            session.files.insert(
                (*path).to_string(),
                super::super::SessionFile {
                    bytes: bytes.to_vec(),
                    written_at: SystemTime::now(),
                },
            );
        }
        SandboxFilesystem::of_session(&session)
    }

    /// RULE: what the run tells this filesystem to carry back to the session is keyed by paths
    /// the RUN chooses, so it is held to the same ceiling as the workspace itself — and a key
    /// the run both created and removed is nothing the session has to be told about, so it
    /// leaves no entry at all.
    #[test]
    fn what_a_run_carries_back_is_bounded_like_the_workspace() {
        // A run looping write-then-remove under fresh names leaves nothing behind: the
        // workspace stays empty and so does everything that would be carried back.
        let mut sandbox = sandbox_of(&[]);
        for index in 0..(MAX_SESSION_FILES * 2) {
            let path = format!("loop-{index}.txt");
            sandbox
                .write(&path, b"x".to_vec())
                .unwrap_or_else(|error| panic!("case \"a write of its own key\": got {error:?}"));
            sandbox
                .remove(&path)
                .unwrap_or_else(|error| panic!("case \"a removal of its own key\": got {error:?}"));
        }
        assert!(
            !sandbox.changed(),
            "case \"write then remove its own key\": expected nothing to carry back, got \
             {sandbox:?}"
        );

        // A run writing fresh names without removing them is refused at the ceiling, which is
        // what bounds both the workspace and what is carried back.
        let mut filling = sandbox_of(&[]);
        let mut stored = 0usize;
        let mut refused = 0usize;
        for index in 0..(MAX_SESSION_FILES + 16) {
            let path = format!("kept-{index}.txt");
            match filling.write(&path, b"x".to_vec()) {
                Ok(()) => stored += 1,
                Err(SandboxFileError::Full) => refused += 1,
                Err(other) => panic!("case \"a write under the ceiling\": got {other:?}"),
            }
        }
        assert_eq!(
            (stored, refused),
            (MAX_SESSION_FILES, 16),
            "case \"writes past the ceiling\": expected the ceiling to refuse the rest"
        );

        // A key the SESSION held is a removal the session has to be told about.
        let mut held = sandbox_of(&[("notes.txt", b"held")]);
        held.remove("notes.txt")
            .unwrap_or_else(|error| panic!("case \"a removal of a session file\": got {error:?}"));
        assert!(
            held.changed(),
            "case \"a removal of a session file\": expected it to be carried back"
        );
    }

    /// RULE: the environment's own files are read like a workspace file, and are no caller's:
    /// they are not weighed by the workspace ceilings and no run carries them back.
    #[test]
    fn the_environments_files_are_read_but_never_carried_back() {
        let mut session = CodeInterpreterSessionRecord::started(
            1,
            super::super::StartedCodeInterpreterSession {
                code_interpreter_identifier: "aws.codeinterpreter.v1".to_string(),
                session_timeout_seconds: 900,
                trusted_authorities: vec![
                    "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----".to_string(),
                ],
                ..Default::default()
            },
            SystemTime::now(),
        );
        session.files.clear();
        let sandbox = SandboxFilesystem::of_session(&session);
        let bundle = super::super::file_key(super::super::CA_BUNDLE_PATH);

        assert!(
            sandbox.holds(&bundle),
            "case \"the published bundle\": expected the environment's file to be readable"
        );
        assert!(
            sandbox.read(&bundle).is_ok(),
            "case \"the published bundle\": expected its bytes"
        );
        assert_eq!(
            sandbox.bytes(),
            0,
            "case \"the environment's own files\": expected none of them to be weighed"
        );
        assert!(
            !sandbox.changed(),
            "case \"the environment's own files\": expected nothing to carry back"
        );
    }
}
