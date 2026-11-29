// SPDX-License-Identifier: CC0-1.0

//! The CONTINUATION a selection of an `AMAZON_DYNAMODB` data source reports, and what each one
//! stands for.
//!
//! A `Query`, a `Scan` and a delta `Sync` answer a page of rows beside the token that continues
//! it, and that token is handed to whoever asked — a browser, a mobile client, a log. What the
//! table it was read from holds for the row the page stopped at is NOT part of it: the token is
//! OPAQUE, so a client carries it back without learning anything of the stored keys or values
//! from it.
//!
//! So a token is a reference rather than a rendering: the key the selection stopped at is kept
//! HERE, under an id minted for it, and the token is that id. A token this store does not hold is
//! no continuation this endpoint issued, and the selection carrying it is refused rather than
//! resumed, which also means a value a caller composed itself resumes nothing.
//!
//! Bounded: only the most recently minted continuations are kept
//! ([`ResolverPages::CONTINUATIONS_KEPT`]), so the store does not grow with the number of pages
//! an endpoint has ever answered — a client that comes back to a token long since displaced is
//! answered the refusal for a token this endpoint cannot resume from, as one holding an expired
//! continuation is.
//!
//! Why a store rather than the tree's shared continuation tokens
//! (`service_common::page_tokens`, "the ONE way a service tells a continuation token it ISSUED
//! from one a caller built"): that facility AUTHENTICATES a cursor it renders into the token, so
//! the cursor travels to the client. Here the cursor is the stored KEY of the row the page
//! stopped at, and what the rule demands is that the token render nothing of it — so the key
//! cannot travel at all, authenticated or not. The id minted for it is this store's own
//! reference, and holding the key beside it is what keeps it out of the token.

use std::collections::{BTreeMap, VecDeque};

use ::serde_json::Value as Json;

/// The continuations the selections of this endpoint's data sources have reported.
#[derive(Debug, Default)]
pub struct ResolverPages {
    /// The key each minted continuation stands for.
    held: BTreeMap<String, Json>,
    /// The order they were minted in, so the oldest is the one displaced.
    minted: VecDeque<String>,
}

impl ResolverPages {
    /// How many continuations are kept at once.
    const CONTINUATIONS_KEPT: usize = 4_096;

    /// The token that continues a selection at `key`: an id minted for that key, which carries
    /// nothing of it.
    pub fn mint(&mut self, key: &Json) -> String {
        let token = ::uuid::Uuid::new_v4().to_string();
        self.held.insert(token.clone(), key.clone());
        self.minted.push_back(token.clone());
        while self.minted.len() > Self::CONTINUATIONS_KEPT {
            if let Some(displaced) = self.minted.pop_front() {
                self.held.remove(&displaced);
            }
        }
        token
    }

    /// The key `token` continues from, or `None` for a value this endpoint did not mint — or no
    /// longer holds.
    #[must_use]
    pub fn resumed(&self, token: &str) -> Option<&Json> {
        self.held.get(token.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use ::serde_json::json;

    /// RULE: a token carries nothing of the key it continues from, every minted token resumes
    /// its own key, and a value that was not minted resumes nothing.
    #[test]
    fn a_token_resumes_its_own_key_and_renders_none_of_it() {
        let mut pages = ResolverPages::default();
        // The rows differ along what a stopped-at key can hold: text, a number, and a composite
        // key of several attributes.
        let keys = [
            ("one text attribute", json!({"id": {"S": "card-cobalt"}})),
            ("one number attribute", json!({"seq": {"N": "17"}})),
            (
                "a composite key",
                json!({"owner": {"S": "ada"}, "seq": {"N": "2"}}),
            ),
        ];
        for (case, key) in &keys {
            let token = pages.mint(key);
            assert_eq!(
                pages.resumed(&token),
                Some(key),
                "case {case:?}: expected the token to resume its own key, got {:?}",
                pages.resumed(&token)
            );
            for held in key.as_object().into_iter().flatten() {
                let (attribute, value) = held;
                let rendered = value.to_string();
                let carried: String = rendered
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect();
                assert!(
                    !token.contains(attribute) && !carried.is_empty() && !token.contains(&carried),
                    "case {case:?}: the token {token:?} renders the stored {attribute:?}"
                );
            }
        }
        assert_eq!(
            pages.resumed("not-a-token-this-endpoint-minted"),
            None,
            "a value this endpoint did not mint resumes nothing"
        );
    }

    /// RULE: only the most recently minted continuations are kept, so the store is bounded.
    #[test]
    fn only_the_continuations_most_recently_minted_are_kept() {
        let mut pages = ResolverPages::default();
        let first = pages.mint(&json!({"id": {"S": "first"}}));
        for at in 0..ResolverPages::CONTINUATIONS_KEPT {
            pages.mint(&json!({"id": {"S": at.to_string()}}));
        }
        assert_eq!(
            pages.resumed(&first),
            None,
            "a continuation displaced by newer ones resumes nothing"
        );
        assert_eq!(
            pages.held.len(),
            ResolverPages::CONTINUATIONS_KEPT,
            "expected the store bounded at {} continuations, got {}",
            ResolverPages::CONTINUATIONS_KEPT,
            pages.held.len()
        );
    }
}
