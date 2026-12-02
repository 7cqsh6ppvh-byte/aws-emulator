// SPDX-License-Identifier: CC0-1.0

//! How a read of a repository's comments is GROUPED: one entry per place the
//! comments sit in, never one per thread.
//!
//! The grouped shapes a comment read returns (`CommentsForComparedCommit`,
//! `CommentsForPullRequest`) carry ONE comparison and ONE `location` beside a list
//! of comments, so the entry is the place — the two commits of the comparison, the
//! blobs of the commented file in each of them, and the `location` in it — and its
//! comments are every comment posted at that place. Two threads started on one line
//! of one comparison are therefore reported together, under that single entry,
//! rather than as an entry each.
//!
//! Split out of [`super`] because both comment reads — the comparison's and the
//! pull request's — group through this one function, so they cannot disagree about
//! what an entry of a listing is.

use super::*;

/// One entry of a comment read: the place its comments sit in, and those comments.
#[derive(Debug)]
pub struct CommentLocationGroup<'a> {
    /// The comparison the comments were filed under, as the posts stored it.
    pub comparison: &'a ComparedCommit,
    /// Where in that comparison, or `None` for comments on the comparison as a
    /// whole.
    pub location: Option<&'a Location>,
    /// Every comment posted there: each thread's root followed by the replies
    /// inside it, threads in the order they were started.
    pub comments: Vec<&'a CommentRecord>,
}

/// A place in a comparison, as a comparable key: the two commits that establish
/// the comparison's directionality and the location in it. The blobs are not part
/// of it — they are the commented file's blobs in those two commits, so comments at
/// one location of one comparison are anchored to the same pair.
type PlaceKey<'a> = (
    Option<&'a str>,
    &'a str,
    (Option<&'a str>, Option<i64>, Option<&'a str>),
);

/// The entries of one repository's comment read: the comments `selected` admits,
/// grouped by the place they sit in, in the order each place was first commented
/// on.
///
/// `selected` is the reading operation's own scope — which of the repository's
/// comments that read reports (one comparison's, or one pull request's) — and it is
/// asked about ROOT comments only: a reply is reported inside the thread it was
/// posted into, which sits at the same place as that thread's root.
pub fn comment_location_groups<'a>(
    repository: &'a Repository,
    selected: impl Fn(&CommentRecord) -> bool,
) -> Vec<CommentLocationGroup<'a>> {
    let mut roots: Vec<&CommentRecord> = repository
        .comments
        .values()
        .filter(|comment| comment.in_reply_to.is_none() && selected(comment))
        .collect();
    // Post order: the oldest comment of a place is what puts that place first.
    roots.sort_by_key(|comment| comment.sequence);

    // The reply edges of the whole repository, built ONCE for the whole read; the
    // walk per thread is [`comment_thread`]'s.
    let replies = reply_index(repository);
    let mut groups: Vec<CommentLocationGroup<'a>> = Vec::new();
    let mut places: HashMap<PlaceKey<'a>, usize> = HashMap::new();
    for root in roots {
        let key: PlaceKey<'a> = (
            root.comparison.before_commit_id.as_deref(),
            root.comparison.after_commit_id.as_str(),
            location_key(root.location.as_ref()),
        );
        let entry = match places.get(&key) {
            Some(entry) => *entry,
            None => {
                groups.push(CommentLocationGroup {
                    comparison: &root.comparison,
                    location: root.location.as_ref(),
                    comments: Vec::new(),
                });
                let entry = groups.len() - 1;
                places.insert(key, entry);
                entry
            }
        };
        groups[entry]
            .comments
            .extend(comment_thread(&replies, root));
    }
    groups
}
