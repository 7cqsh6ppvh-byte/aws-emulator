// SPDX-License-Identifier: CC0-1.0

use super::*;

impl ComAmazonawsWellarchitectedWellarchitectedapiservicelambdaState {
    /// The published content of a custom lens a delete took away, as the lens REVIEWS
    /// still against it read it — or `None` for a lens no delete has taken content from.
    ///
    /// `lens` is the lens as the request named it, resolved exactly as a LIVE lens is
    /// ([`Self::lens_by_alias`]): a lens belongs to the account and Region its ARN carries,
    /// so an ARN that agrees on the id and disagrees on either names a different lens here
    /// too, and a name that is not an ARN names an AWS-official lens, whose content AWS
    /// publishes and no delete can take.
    pub fn deleted_lens(&self, lens: &str) -> Option<&LensRecord> {
        let record = self.deleted_lenses.get(lens_alias(lens))?;
        alias_names_lens(lens, record).then_some(record)
    }

    /// Keep the published versions a delete took from one custom lens, so the lens reviews
    /// against them keep answering.
    ///
    /// "After the lens is deleted, Amazon Web Services accounts and users that you shared
    /// the lens with can continue to use it, but they will no longer be able to apply it to
    /// new workloads" (`DeleteLens` doc): the review a resource already carries survives
    /// the lens, which means the content of the version that review is against has to
    /// survive it too — a review is a review against ONE version of the lens, and the
    /// questions, choices and risk rules it asks are that version's. The lens itself is
    /// gone from every LIVE read ([`Self::lens_by_alias`] resolves only [`Self::lenses`]),
    /// so nothing kept here can be applied, exported, shared or published from — a deleted
    /// lens keeps its published versions and nothing else.
    ///
    /// `deleted` carries the versions the delete took; a delete that took none (a lens no
    /// version was ever published from) leaves nothing a review could be against, so
    /// nothing is kept.
    ///
    /// BOUNDED, because a caller can publish and delete in a loop: this holds at most
    /// [`MAX_CUSTOM_LENSES_PER_ACCOUNT_REGION`] lenses of at most
    /// [`MAX_LENS_VERSIONS_PER_LENS`] versions each — exactly the ceiling the account's
    /// LIVE lens catalog is held at — by forgetting the stalest content first
    /// ([`Self::forget_stalest_deleted_lens`], [`hold_kept_versions`]), the convention this
    /// workspace's bounded stores follow ([`TokenLedger::remember`]). A review whose
    /// content has been forgotten reads as a review of a lens this emulator holds no
    /// content for: it asks no questions, and it reports no status once the lens's whole
    /// entry is forgotten, because nothing is then left here to say the lens was deleted.
    pub fn remember_deleted_lens(&mut self, deleted: LensRecord) {
        if deleted.versions.is_empty() {
            return;
        }
        match self.deleted_lenses.get_mut(&deleted.lens_id) {
            // The SAME lens: it can be deleted a version at a time (`DeleteLens` with
            // `PUBLISHED`, published again, deleted again), and each delete takes versions
            // some review may be against, so the versions accumulate rather than replace
            // each other — within the per-lens ceiling.
            Some(kept) if kept.lens_arn == deleted.lens_arn => {
                kept.versions.extend(deleted.versions);
                hold_kept_versions(&mut kept.versions);
            }
            // The same lens ID, ANOTHER lens: a lens is the account and Region its ARN
            // carries as well as that id ([`alias_names_lens`], which is what every read
            // of this content resolves through), so this names a different lens and its
            // content replaces the entry rather than being merged into it — no review can
            // reach content under an ARN that is not its own.
            Some(kept) => {
                *kept = deleted;
                hold_kept_versions(&mut kept.versions);
            }
            None => {
                self.forget_stalest_deleted_lens();
                let mut deleted = deleted;
                hold_kept_versions(&mut deleted.versions);
                self.deleted_lenses.insert(deleted.lens_id.clone(), deleted);
            }
        }
    }

    /// Hold this store at [`MAX_CUSTOM_LENSES_PER_ACCOUNT_REGION`] lenses — the ceiling the
    /// account's live lens catalog is held at — by forgetting the lens imported longest
    /// ago, so a stream of deletes cannot grow the process past what the catalog itself
    /// could hold. One pass over the kept lenses and nothing that grows with the request.
    fn forget_stalest_deleted_lens(&mut self) {
        while self.deleted_lenses.len() >= MAX_CUSTOM_LENSES_PER_ACCOUNT_REGION {
            let stalest = self
                .deleted_lenses
                .iter()
                .min_by(|(left_id, left), (right_id, right)| {
                    left.created_at
                        .cmp(&right.created_at)
                        // The lens id breaks a tie between two imports the clock cannot
                        // separate, so which lens is forgotten is never arbitrary.
                        .then_with(|| left_id.cmp(right_id))
                })
                .map(|(lens_id, _)| lens_id.clone());
            match stalest {
                Some(lens_id) => {
                    self.deleted_lenses.remove(&lens_id);
                }
                None => break,
            }
        }
    }

    /// The content ONE lens review of a CUSTOM lens is against: the content of the version
    /// it pins, wherever this store still holds that version — on the live lens, or among
    /// the versions a delete took from it ([`Self::remember_deleted_lens`]).
    ///
    /// A review that pins no version, and one pinned at a version nothing holds, is against
    /// the lens's latest ([`LensRecord::reviewed_content`]) — the fallback a live lens
    /// already resolves through, applied to a deleted lens's versions too, so a review of
    /// either reports one version's questions and that version's name.
    ///
    /// The LIVE lens answers for a version name first, so what a `LensVersion` names is
    /// always the lens's own current publication of it: a delete frees the version names it
    /// took ([`Self::remove_lens_published_versions`]) and a publish under one of them again
    /// is what that version means from then on, for the reviews already pinned at it as much
    /// as for a lens applied afresh. The kept content answers exactly while the lens holds
    /// no version of that name — which is what a deleted lens's reviews read.
    ///
    /// `None` for a lens this store holds nothing for: one it never held, and one no
    /// version has ever been published from — an unpublished lens cannot be applied to a
    /// workload or a review template in the first place
    /// ([`Self::unapplicable_lenses_refusal`]), so no review is against one.
    pub fn custom_lens_content_at(
        &self,
        lens: &str,
        version: Option<&str>,
    ) -> Option<&LensContent> {
        let live = self.lens_by_alias(lens);
        let deleted = self.deleted_lens(lens);
        // The version the review PINS comes first, from either half, so a delete that took
        // it cannot move the review onto another version's questions.
        live.and_then(|record| record.version_content(version))
            .or_else(|| deleted.and_then(|record| record.version_content(version)))
            .or_else(|| live.and_then(LensRecord::reviewed_content))
            .or_else(|| deleted.and_then(LensRecord::reviewed_content))
    }
}

/// Hold ONE deleted lens's kept versions at [`MAX_LENS_VERSIONS_PER_LENS`] — the ceiling a
/// LIVE lens's versions are held at, which `CreateLensVersion` enforces as "a lens can have
/// up to 100 versions" — by forgetting the version published longest ago.
///
/// Two deletes of one lens each take versions of their own, so the kept set can only be
/// bounded where they are merged; without this a caller publishing and deleting in a loop
/// would grow one entry without limit.
fn hold_kept_versions(versions: &mut BTreeMap<String, PublishedLensVersion>) {
    while versions.len() > MAX_LENS_VERSIONS_PER_LENS {
        let oldest = versions
            .iter()
            .min_by(|(left_name, left), (right_name, right)| {
                left.published_at
                    .cmp(&right.published_at)
                    // `LensVersion` is caller-chosen, so the names do not order the
                    // versions; the name only breaks a tie between two publishes the clock
                    // cannot separate ([`LensRecord::latest_version`]).
                    .then_with(|| left_name.cmp(right_name))
            })
            .map(|(version, _)| version.clone());
        match oldest {
            Some(version) => {
                versions.remove(&version);
            }
            None => break,
        }
    }
}
