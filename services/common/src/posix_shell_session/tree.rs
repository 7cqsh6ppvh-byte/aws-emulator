// SPDX-License-Identifier: CC0-1.0

//! The ONE TREE a shell session works over, as the session itself reaches it: resolving a path
//! a program named against the directory the session is in, reading and writing a file of that
//! tree, and the questions about what it holds — its files, its directories and what is mounted
//! into it.
//!
//! Split out of the session's own module so that each file groups one concern: this is every
//! method of [`ShellSession`] whose subject is the TREE, and nothing else. No behaviour is
//! stated here that was not stated there: the paths, the bounds and the failures are the
//! session's own.

use super::*;

impl ShellSession {
    /// `path` as the tree this session works over keys it: a path a program named WITHOUT a
    /// directory is resolved against this session's working directory, which is what `cd`
    /// changes ([`Self::run_change_directory`]), and `./name` and `name` are the same file.
    ///
    /// A session whose tree is its OWN keys a file by the path the program named and has no
    /// working directory to resolve one against, so the path is left exactly as written.
    pub(super) fn at(&self, path: &str) -> String {
        if self.volume.is_none() {
            return path.to_string();
        }
        let named = path.trim();
        let folded = named.strip_prefix("./").unwrap_or(named);
        if folded.starts_with('/') {
            return folded.to_string();
        }
        if folded.is_empty() || folded == "." {
            return self.working_directory.clone();
        }
        format!(
            "{}/{folded}",
            self.working_directory
                .trim_end_matches('/')
        )
    }

    /// What reading `path` answers in the tree this session reads: a machine's tree where it
    /// was given one, and its own otherwise.
    pub(super) fn read_path(&self, path: &str) -> Option<String> {
        match &self.volume {
            Some(volume) => volume.read(&self.at(path)),
            None => self.files.get(&file_path(path)?).cloned(),
        }
    }

    /// [`Self::read_path`] as the BYTES that file holds, for a program of the environment whose
    /// files are not text ([`ProgramFiles::read_bytes`]).
    ///
    /// A machine's tree holds bytes, so its answer is the file itself; a session whose tree is
    /// its own holds text, so its answer is that text's bytes.
    pub(super) fn read_path_bytes(&self, path: &str) -> Option<Vec<u8>> {
        match &self.volume {
            Some(volume) => volume.read_bytes(&self.at(path)),
            None => Some(self.files.get(&file_path(path)?)?.clone().into_bytes()),
        }
    }

    /// What the command being performed reads from STANDARD INPUT, and `None` when there is
    /// none to read.
    ///
    /// The file an input redirection names, when the command carries one (a session given a
    /// MACHINE's tree is the one that performs that form), and otherwise what the stage before
    /// it in a pipeline wrote. It is TAKEN: a stream is consumed by whoever reads it, so the
    /// command after it in the same pipeline reads nothing rather than the same bytes twice.
    /// There is no terminal behind this: a command with neither reads nothing at all.
    pub(super) fn standard_input(&mut self, redirections: &Redirections) -> Option<String> {
        // The text a here-document or here-string carries IS the input, and it is the
        // command's own: nothing of the tree is read for it.
        if let Some(text) = redirections.input_text.clone() {
            return Some(text);
        }
        if let Some(path) = redirections.input.clone() {
            return self.read_path(&path);
        }
        self.piped_input.take()
    }

    /// [`Self::standard_input`] for the utilities that READ it, with the status to answer when
    /// there is nothing to read: the utility's own failure for a file standard input was
    /// redirected from that the tree holds nothing at — reported on standard error in the
    /// utility's own wording, as a named file is — and a command that could not run when there
    /// was no input at all, since there is no terminal behind it here.
    pub(super) fn read_standard_input(
        &mut self,
        name: &str,
        redirections: &Redirections,
    ) -> Result<String, i32> {
        let redirected = redirections.input.clone();
        match self.standard_input(redirections) {
            Some(input) => Ok(input),
            None => match redirected {
                Some(path) => {
                    let _ = self.write_stderr(
                        &format!("{name}: {path}: No such file or directory\n"),
                        redirections,
                    );
                    Err(self.config.statuses.failure)
                }
                None => Err(self.config.statuses.could_not_run),
            },
        }
    }

    /// Write `text` at `path` in the tree this session writes, replacing what is there or
    /// ADDING to it.
    ///
    /// `false` is a write that did not happen — a path the tree does not accept, an entry it
    /// will not let a program write, or a write past one of its bounds — which the command
    /// performing it reports.
    pub(super) fn write_path(&mut self, path: &str, text: &str, append: bool) -> bool {
        let resolved = self.at(path);
        if let Some(volume) = self.volume.as_mut() {
            return volume.write(&resolved, text, append);
        }
        let Some(path) = file_path(path) else {
            return false;
        };
        let mut whole = if append {
            self.files.get(&path).cloned().unwrap_or_default()
        } else {
            String::new()
        };
        whole.push_str(text);
        if whole.len() > self.config.bounds.file_bytes {
            return false;
        }
        let displaced = self
            .files
            .get(&path)
            .map(|held| path.len().saturating_add(held.len()));
        if displaced.is_none() && self.files.len() >= self.config.bounds.files {
            return false;
        }
        let would_hold = self
            .tree_bytes
            .saturating_sub(displaced.unwrap_or(0))
            .saturating_add(path.len())
            .saturating_add(whole.len());
        if would_hold > self.config.bounds.tree_bytes {
            return false;
        }
        self.tree_bytes = would_hold;
        self.files.insert(path, whole);
        true
    }

    /// [`Self::write_path`] of BYTES, for a program of the environment whose files are not text
    /// ([`ProgramFiles::write_bytes`]).
    ///
    /// A machine's tree holds bytes, so the bytes are written as they are; a session whose tree
    /// is its own holds text, so bytes that are no text at all are a write it cannot take.
    pub(super) fn write_path_bytes(&mut self, path: &str, bytes: &[u8], append: bool) -> bool {
        let resolved = self.at(path);
        if let Some(volume) = self.volume.as_mut() {
            return volume.write_bytes(&resolved, bytes, append);
        }
        match ::std::str::from_utf8(bytes) {
            Ok(text) => self.write_path(path, text, append),
            Err(_) => false,
        }
    }

    /// Whether `path` is one the tree this session works over will let a program READ but not
    /// WRITE: a sealed file or a path under a read-only filesystem
    /// ([`super::posix_shell_volume::ShellVolume::is_read_only`]).
    ///
    /// What the utility performing a write reports the refusal as, so a write under a
    /// read-only mount is reported as the filesystem it is rather than as a path that is not
    /// there. A session whose tree is its own has no read-only path: a path is a key of it.
    pub(super) fn tree_is_read_only(&self, path: &str) -> bool {
        let resolved = self.at(path);
        self.volume
            .as_ref()
            .is_some_and(|volume| volume.is_read_only(&resolved))
    }

    /// Whether the tree this session works over holds anything at `path` — a file, a
    /// directory, or (in a machine's tree) a device.
    pub(super) fn tree_holds(&self, path: &str) -> bool {
        match &self.volume {
            Some(volume) => volume.exists(&self.at(path)),
            None => self.tree_holds_file(path) || self.tree_holds_directory(path),
        }
    }

    /// Whether `path` is a FILE of the tree this session works over.
    pub(super) fn tree_holds_file(&self, path: &str) -> bool {
        match &self.volume {
            Some(volume) => volume.is_file(&self.at(path)),
            None => file_path(path).is_some_and(|path| self.files.contains_key(&path)),
        }
    }

    /// Whether `path` is a DIRECTORY of the tree this session works over.
    ///
    /// A session's own tree keys a file by its whole path and holds no directory entry, so a
    /// directory of it is a path some file lies under — which is also as long as it exists
    /// for: removing the last file under it leaves no directory behind.
    pub(super) fn tree_holds_directory(&self, path: &str) -> bool {
        match &self.volume {
            Some(volume) => volume.is_directory(&self.at(path)),
            None => file_path(path).is_some_and(|path| {
                let under = format!("{path}/");
                !self.files.contains_key(&path)
                    && self.files.keys().any(|held| held.starts_with(&under))
            }),
        }
    }

    /// Make `path` a directory of the tree this session works over, with every directory
    /// above it, answering whether the tree now has it.
    ///
    /// In a session's own tree there is nothing to make: a path is a key, so a file may be
    /// written under `path` whether or not anything made it first, and the only answer that
    /// is not success is a FILE already holding that path.
    pub(super) fn tree_make_directories(&mut self, path: &str) -> bool {
        let resolved = self.at(path);
        match self.volume.as_mut() {
            Some(volume) => volume.make_directories(&resolved),
            None => !self.tree_holds_file(path),
        }
    }

    /// Mount the filesystem `tree` at `path` in the tree this session works over, so every
    /// path under it is a path of that filesystem from now on.
    ///
    /// Only a session given a MACHINE's tree takes one: a session's own tree keys a file by
    /// the path a program named and has no directory to mount a filesystem over.
    pub(super) fn tree_mount(&mut self, path: &str, tree: ShellMountedTree) -> bool {
        let resolved = self.at(path);
        self.volume
            .as_mut()
            .is_some_and(|volume| volume.mount(&resolved, tree))
    }

    /// Take the filesystem mounted at `path` away again, answering whether one was mounted
    /// there.
    pub(super) fn tree_unmount(&mut self, path: &str) -> bool {
        let resolved = self.at(path);
        self.volume
            .as_mut()
            .is_some_and(|volume| volume.unmount(&resolved))
    }

    /// What is mounted AT `path` exactly in that tree, and `None` for a path that is not a
    /// mount point of it.
    pub(super) fn tree_mounted_at(&self, path: &str) -> Option<ShellMountFacts> {
        let resolved = self.at(path);
        self.volume.as_ref()?.mount_facts(&resolved).cloned()
    }

    /// What filesystem `path` lies ON in that tree, and `None` for a path on the machine's
    /// own storage.
    pub(super) fn tree_file_system_at(&self, path: &str) -> Option<ShellMountFacts> {
        let resolved = self.at(path);
        self.volume.as_ref()?.file_system_facts(&resolved).cloned()
    }

    /// Remove the file at `path` from the tree this session works over, answering whether
    /// there was one to remove.
    pub(super) fn tree_remove_file(&mut self, path: &str) -> bool {
        let resolved = self.at(path);
        if let Some(volume) = self.volume.as_mut() {
            return volume.remove_file(&resolved);
        }
        let Some(path) = file_path(path) else {
            return false;
        };
        match self.files.remove(&path) {
            Some(contents) => {
                self.tree_bytes = self
                    .tree_bytes
                    .saturating_sub(contents.len().saturating_add(path.len()));
                true
            }
            None => false,
        }
    }

    /// The names directly under the DIRECTORY `directory` of the tree this session works
    /// over (its root for the empty path), each once and in path order.
    ///
    /// A MACHINE's tree answers its own entry names
    /// ([`super::posix_shell_volume::ShellVolume::entry_names`]): it keeps a directory entry of
    /// its own, it holds devices, and a FILE of it is BYTES — so a file whose bytes are no text
    /// at all is an entry of that directory exactly as any other is, which is what a script that
    /// lists what it wrote and works over the names it gets back depends on.
    ///
    /// A session whose tree is its OWN keys a file by its whole path and holds no entry of its
    /// own for a directory, so a name there is either a file directly under that path or the
    /// first segment of a deeper file's path, which is what makes it a directory.
    pub(super) fn tree_entry_names(&self, directory: &str) -> Vec<String> {
        if let Some(volume) = self.volume.as_ref() {
            return volume.entry_names(&self.at(directory));
        }
        let resolved = self.at(directory);
        let held = resolved.trim();
        let held = held.strip_prefix("./").unwrap_or(held);
        let prefix = match held {
            "" | "." | "/" => String::new(),
            named => format!("{}/", named.trim_end_matches('/')),
        };
        let mut names: Vec<String> = Vec::new();
        for (path, _) in self.tree_files() {
            let Some(relative) = path.strip_prefix(prefix.as_str()) else {
                continue;
            };
            let relative = relative.strip_prefix('/').unwrap_or(relative);
            let name = relative.split('/').next().unwrap_or(relative).to_string();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
        names.sort();
        names
    }
}
