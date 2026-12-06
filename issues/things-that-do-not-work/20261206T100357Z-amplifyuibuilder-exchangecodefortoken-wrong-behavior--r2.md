Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: ecdbad24128f5820f737e4bc7331ddad401995b0

# The token-session store's quota and client_id docs attribute the store to RefreshToken alone, while ExchangeCodeForToken writes it and is refused by the same bound

_Filed: 2026-12-06T10:03:57Z_
_Operation: ExchangeCodeForToken | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `ecdbad24128f5820f737e4bc7331ddad401995b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`provider_token_sessions` is ONE store that both token operations of this crate reach: `RefreshToken` replaces an entry in it and `ExchangeCodeForToken` STARTS one, and both go through the single `mint_within_token_session_bound` seam that reads `PROVIDER_TOKEN_SESSION_QUOTA` before any secret is drawn. Two docs over that store in `src/state.rs` nevertheless describe it as the refresh path's alone:

1. `PROVIDER_TOKEN_SESSION_QUOTA`'s own doc says the bound is what refuses "a refresh that would start another one", and explains it as bounding "every request naming a fresh refresh token". But `ExchangeCodeForToken` is refused by that very constant, through the same `store_bound_reached("live token sessions", PROVIDER_TOKEN_SESSION_QUOTA)` sentence — and `store_bound_reached`'s own doc, 180 lines further down the same file, names `ExchangeCodeForToken` among the three operations that refuse with it. The same file's `has_room_for_another_provider_token_session` doc exists specifically FOR the exchange ("an exchange, whose session is named by a refresh token it has not minted"), so the quota doc's census contradicts the doc of the predicate that reads it.

2. `ProviderTokenSession::client_id`'s doc says it holds "the `clientId` the refreshing request named", while `ExchangeCodeForToken` builds the session key from `input.request.client_id` and `ProviderTokenSession::new` copies `key.1` into that field — so the member records the clientId of an EXCHANGE just as much as of a refresh. The struct's own header doc already states that an exchange starts such a record, so the member doc is the odd one out.

This is the same shape of defect as the already-fixed/filed census gaps in this crate (the page-cursor counter naming only components and themes; `ClientTokens` naming only the component and form quotas): a doc enumerates which callers a shared rule or field serves, and the enumeration is short, so two sides of the crate disagree about who reaches the store. It is distinct from the fixed ExchangeCodeForToken issue about the record's doc claiming the service never mints a refresh token — that sentence has since been corrected; these two have not.

## Evidence

The quota census, `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:2153-2164`:
```rust
/// How many live token sessions the store holds before a refresh that would
/// start another one is refused.
///
/// A session is keyed by request-supplied values, so without a bound every
/// request naming a fresh refresh token would add an entry. Amplify UI Builder
/// publishes no quota this emulator can quote, so — exactly like
/// [`COMPONENT_QUOTA`] — this is the emulator's OWN bound on the store, set far
/// above any workflow an emulator serves.
pub const PROVIDER_TOKEN_SESSION_QUOTA: usize = 1_000;
```

The exchange is refused by that same constant — `src/ops/exchange_code_for_token.rs:238-260`:
```rust
        let (access_token, refresh_token) = match store
            .mint_within_token_session_bound(None, || -> Option<(String, String)> {
...
            Err(crate::state::ProviderTokenRefusal::OverQuota) => {
...
                        crate::state::store_bound_reached(
                            "live token sessions",
                            crate::state::PROVIDER_TOKEN_SESSION_QUOTA,
                        ),
```

The same file knows it — `src/state.rs:1363-1372` (the predicate the bound is read through):
```rust
    /// Whether the store may hold ANOTHER session: what
    /// [`PROVIDER_TOKEN_SESSION_QUOTA`] bounds.
    ///
    /// For a caller that is about to start a session the store cannot already
    /// hold, so it has no key to ask about yet: an exchange, whose session is
    /// named by a refresh token it has not minted. A refresh addresses a session
    /// that may already be held, so it asks
    /// [`Self::has_room_for_provider_token_session`] instead.
```
and `src/state.rs:2342-2347`:
```rust
/// be a status the refusing operation's own model declares. Of the shapes
/// `PutMetadataFlag`, `RefreshToken` and `ExchangeCodeForToken` each declare,
/// `InvalidParameterException` (400) is the one whose documented condition — "an
/// invalid or out-of-range value was supplied for the input parameter" — covers a
/// request naming an app environment or a token session beyond the range the
/// store can hold.
```

Second symptom — `src/state.rs:2205-2206`:
```rust
    /// The `clientId` the refreshing request named, if it named one.
    pub client_id: Option<String>,
```
against the exchange that also fills it, `src/ops/exchange_code_for_token.rs:277-287`:
```rust
        let key = (
            input.provider,
            input.request.client_id,
            refresh_token.clone(),
        );
        let session = store.start_exchanged_provider_token_session(
```
and `src/state.rs:2244-2252` (`ProviderTokenSession::new`): `client_id: key.1.clone(),`.

Test coverage already treats the bound as both operations': `tests/all/emulator_store_bound_refusals.rs:77-80`:
```rust
    /// The live token sessions, as `RefreshToken` reaches them.
    TokenRefresh,
    /// The same store, as `ExchangeCodeForToken` reaches it.
    TokenExchange,
```
with `SITES` carrying one row per operation against `PROVIDER_TOKEN_SESSION_QUOTA` (`tests/all/emulator_store_bound_refusals.rs:108-119`). `tests/all/provider_tokens.rs` and `tests/all/provider_token_refresh.rs` exercise both write paths; nothing pins either doc sentence.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs at line 2153 and read PROVIDER_TOKEN_SESSION_QUOTA's doc: the bound refuses "a refresh that would start another one", bounding "every request naming a fresh refresh token".
2. Read src/ops/exchange_code_for_token.rs:238-260: ExchangeCodeForToken calls mint_within_token_session_bound(None, ..) and answers store_bound_reached("live token sessions", PROVIDER_TOKEN_SESSION_QUOTA) on OverQuota — so the exchange is refused by that same bound.
3. Read src/state.rs:1363-1372 and src/state.rs:2342-2347: the predicate that reads the bound says it exists for "an exchange", and store_bound_reached's doc names ExchangeCodeForToken among the operations refusing with it. The quota's own census names only a refresh.
4. Read src/state.rs:2205-2206 (`The clientId the refreshing request named`) and then src/ops/exchange_code_for_token.rs:277-287 plus ProviderTokenSession::new at src/state.rs:2244-2252: an exchange supplies that field from input.request.client_id too.
5. Confirm the crate's own tests treat the store as reached by both: tests/all/emulator_store_bound_refusals.rs:77-80 declares Bounded::TokenExchange as "The same store, as ExchangeCodeForToken reaches it."
