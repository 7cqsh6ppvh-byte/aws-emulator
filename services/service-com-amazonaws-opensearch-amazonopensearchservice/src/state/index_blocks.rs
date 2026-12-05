// SPDX-License-Identifier: CC0-1.0

//! The BLOCKS an index's own settings put on it, and what each of them refuses.
//!
//! "Index blocks" are the `index.blocks.*` settings a client writes through the index
//! settings API: each puts one of the engine's own cluster blocks on the index, and a block
//! refuses the operations at the LEVEL it covers — a write, a read, or both — for as long as
//! the setting that put it there is in force. Clearing the setting lifts the block, which is
//! what makes an index a client froze writable again.
//!
//! A refused operation is answered the way the engine answers a blocked one: a
//! `cluster_block_exception` at the block's own status, whose reason names the index the
//! request addressed and the block that refused it ([`blocked_by`]) — so a client told its
//! index is write-blocked and a client refused a write read the same block in both answers.
//!
//! Which block a setting puts on the index, and what each refuses, is the engine's own
//! registry ([`INDEX_BLOCKS`]). Nothing here decides whether a setting is SET: that is the
//! index's settings, the one copy every reader of them reads
//! ([`super::index_settings`]).

use super::{index_settings, setting_text, Index};

/// The level of one operation a block may refuse: what the operation DOES to the index,
/// which is what decides whether a block covers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// A read of the index's documents: a search, a count, a get by id.
    Read,
    /// A write of a document into it: an index, an update, a bulk item that does either.
    Write,
    /// A write that REMOVES a document: a delete by id, a bulk delete item, a delete by
    /// query. Its own level because one block admits a delete while refusing every other
    /// write — the one a cluster puts on an index to let a client free disk space on it.
    Delete,
}

/// One block an index setting puts on its index: the setting that puts it there, how the
/// engine's own registry identifies it, the status a refused request is answered with, and
/// the levels it refuses.
#[derive(Debug, Clone, Copy)]
pub struct IndexBlock {
    /// The setting's name below `index.`, which is the name an index's settings hold it
    /// under ([`super::index_setting_name`]).
    pub setting: &'static str,
    /// The block's own id in the engine's registry of cluster blocks, which the reason a
    /// refusal carries names it by.
    pub id: u16,
    /// The engine's own description of the block, the second half of that name.
    pub description: &'static str,
    /// The HTTP status a request the block refuses is answered with.
    pub status: u16,
    /// That status's own name, as the reason spells it.
    pub status_name: &'static str,
    /// The levels this block refuses; an operation at any other level is served.
    pub levels: &'static [Level],
}

/// The engine's own registry of the blocks an index's settings put on it, each with the
/// levels it covers:
///
/// * `index.blocks.read_only` makes the index read-only — no document may be written into
///   it and none removed from it;
/// * `index.blocks.read` refuses every read of its documents;
/// * `index.blocks.write` refuses every write into it, which is the block a client puts on
///   an index to FREEZE its contents before a snapshot, a reindex or a lifecycle
///   transition;
/// * `index.blocks.read_only_allow_delete` is the one a cluster puts on an index whose disk
///   is full: it refuses writes while still admitting a delete, so a client can free space,
///   and it is answered with its own status rather than as a forbidden request;
/// * `index.blocks.metadata` covers the index's METADATA rather than its documents — it is
///   the settings and mapping APIs it refuses, not a read or a write of a document — so no
///   level of a document operation is one it blocks.
pub const INDEX_BLOCKS: [IndexBlock; 5] = [
    IndexBlock {
        setting: "blocks.read_only",
        id: 5,
        description: "index read-only (api)",
        status: 403,
        status_name: FORBIDDEN,
        levels: &[Level::Write, Level::Delete],
    },
    IndexBlock {
        setting: "blocks.read",
        id: 7,
        description: "index read (api)",
        status: 403,
        status_name: FORBIDDEN,
        levels: &[Level::Read],
    },
    IndexBlock {
        setting: "blocks.write",
        id: 8,
        description: "index write (api)",
        status: 403,
        status_name: FORBIDDEN,
        levels: &[Level::Write, Level::Delete],
    },
    IndexBlock {
        setting: "blocks.metadata",
        id: 9,
        description: "index metadata (api)",
        status: 403,
        status_name: FORBIDDEN,
        levels: &[],
    },
    IndexBlock {
        setting: "blocks.read_only_allow_delete",
        id: 12,
        description: "disk usage exceeded flood-stage watermark, index has \
                      read-only-allow-delete block",
        status: 429,
        status_name: TOO_MANY_REQUESTS,
        levels: &[Level::Write],
    },
];

/// The name the reason gives the status a forbidden request is answered with.
const FORBIDDEN: &str = "FORBIDDEN";

/// The same for the status a request refused by a full disk is answered with.
const TOO_MANY_REQUESTS: &str = "TOO_MANY_REQUESTS";

/// The block a CLOSED index carries, which no setting puts there: closing an index is what
/// puts it on, and opening the index is what lifts it ([`Index::closed`]).
///
/// "A closed index is blocked for read/write operations": the engine's own block 4, at the
/// forbidden status every block a client asked for is answered with. The DOCUMENT operations
/// it refuses are the writes — a read of a closed index is refused earlier, by the index
/// resolution that will not read a closed index at all, so it is not one of the levels here.
/// Its `setting` is empty because the index's state is not a setting a client writes.
pub const CLOSED: IndexBlock = IndexBlock {
    setting: "",
    id: 4,
    description: "index closed",
    status: 403,
    status_name: FORBIDDEN,
    levels: &[Level::Write, Level::Delete],
};

/// The block in force on `index` that refuses an operation at `level`, or `None` where
/// nothing it carries refuses one.
///
/// The FIRST block of the registry that is both set and covers the level, so the refusal a
/// client reads for an index carrying two of them is the same on every call. A CLOSED index
/// is refused by the state it is in before any setting of it is read ([`CLOSED`]).
#[must_use]
pub fn in_force(index: &Index, level: Level) -> Option<&'static IndexBlock> {
    if index.closed && CLOSED.levels.contains(&level) {
        return Some(&CLOSED);
    }
    let settings = index_settings(&index.schema);
    INDEX_BLOCKS.iter().find(|block| {
        block.levels.contains(&level)
            // The value the index holds for the setting, read by the state layer's own
            // reader, so a block written in the flat spelling and one written as sections
            // are the same block ([`setting_text`]).
            && setting_text(&settings, block.setting).as_deref() == Some(IN_FORCE)
    })
}

/// The value that puts a block IN FORCE: the engine reads these settings as booleans and
/// takes `true` and the text spelling it ([`super::index_schema`]'s boolean settings), and a
/// setting is read as the TEXT it was written as ([`setting_text`]) — so this one value is
/// what a block in force is written with, however the body spelled it.
const IN_FORCE: &str = "true";

/// The reason the engine refuses a request `block` blocked with: the index the request
/// addressed, and the block that refused it under the name the engine's registry gives it.
///
/// The fixed text is the engine's; the variable parts are the index the request named and
/// the block in force on it.
#[must_use]
pub fn blocked_by(index_name: &str, block: &IndexBlock) -> String {
    format!(
        "index [{index_name}] blocked by: [{}/{}/{}];",
        block.status_name, block.id, block.description
    )
}

/// The engine's error type for a request one of the cluster's blocks refused.
pub const CLUSTER_BLOCK_EXCEPTION: &str = "cluster_block_exception";

/// The status a request refused with `reason` is answered with: the OWN status of the block
/// that reason names ([`blocked_by`]), which is the status the engine answers a blocked
/// request with — [`FORBIDDEN`] for a block a client put on the index, and the busy status
/// for the one a cluster puts on an index whose disk has filled.
///
/// Read back off the reason because that is where the block is named: the refusal a write
/// path answers with carries the engine's error type and its reason, and the block the
/// reason names is the one whose status the answer takes. `None` for a reason no block of
/// the registry worded.
#[must_use]
pub fn status_of(reason: &str) -> Option<u16> {
    INDEX_BLOCKS
        .iter()
        .chain(::std::iter::once(&CLOSED))
        .find(|block| reason.contains(&format!("[{}/{}/", block.status_name, block.id)))
        .map(|block| block.status)
}
