Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 1a6e1d5ea785ca8a8457dc5244a911b20db3a4dc

# Derived teamName trims characters of the teamId itself, so two distinct workspaces can report the same name

_Filed: 2026-12-07T10:03:31Z_
_Operation: RegisterSlackWorkspaceForOrganization | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `1a6e1d5ea785ca8a8457dc5244a911b20db3a4dc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::derived_slack_workspace_name` builds a workspace's stored `teamName` by appending ` Slack workspace` to the request's `teamId`, clipping the result to 256 characters and then calling Rust's `str::trim_end` on the WHOLE clipped string. Its own doc says the trim exists only to drop "what the clip may leave dangling in the suffix" and promises that "two different workspaces have different names".

But `str::trim_end` trims every `char::is_whitespace` character — the Unicode `White_Space` property, which INCLUDES U+0085 (NEXT LINE) — while this crate deliberately ADMITS U+0085 inside `teamId`, because the modelled `@pattern` `^\S+$` (ECMA-262 `\s`) does not treat it as whitespace. So when the clip lands right after a trailing U+0085 of the team id, the trim walks past the dangling suffix and eats characters OF THE TEAM ID:

* `teamId` = "T"×254 + U+0085 (255 chars, admitted) -> clipped = teamId + " " (256) -> trimmed = "T"×254. The U+0085 that is part of the workspace's identifier is gone from the name.
* `teamId` = "T"×254 + U+0085 + U+0085 (256 chars, admitted) -> clipped = the team id itself -> trimmed = "T"×254 — the SAME name as the previous, different workspace.

So `RegisterSlackWorkspaceForOrganization` and `ListSlackWorkspaceConfigurations` report one `teamName` for two distinct registered `teamId`s, and report a name from which the identifying characters have been silently dropped. Nothing else in the crate derives a name, so the only thing the trim is there for (a dangling space or a dangling fragment of ` Slack workspace`) can be achieved without reaching into the team id's own characters.

## Evidence

The rule the code is supposed to keep, in the function's own doc — `services/service-com-amazonaws-supportapp-supportapp/src/state.rs:103-110`:

    /// so it is derived from the workspace's own identifier: one workspace therefore has one
    /// name, the same one every time it is reported, and two different workspaces have
    /// different names. The result is clipped to [`MAX_TEAM_NAME_LEN`] characters so even the
    /// longest legal `teamId` yields a name the model lets this service put on the wire, and
    /// it is never empty: `teamId` is itself `len 1..256` and leads the name, and the trim
    /// that drops what the clip may leave dangling in the suffix never empties a name it
    /// would otherwise be the whole of.

The code under it (`src/state.rs:111-122`) trims the whole clipped string, not just the suffix:

    pub fn derived_slack_workspace_name(team_id: &str) -> String {
        let clipped: String = format!("{team_id} {SLACK_WORKSPACE_NAME_SUFFIX}")
            .chars()
            .take(MAX_TEAM_NAME_LEN)
            .collect();
        let trimmed = clipped.trim_end();

The same crate states that U+0085 is a character `teamId` MUST carry — `src/state.rs:888-893`:

    /// that engine's `\S` admits the ZERO WIDTH NO-BREAK SPACE U+FEFF, which the modelled
    /// expression refuses, and refuses the NEXT LINE character U+0085, which the modelled
    /// expression ADMITS and this service therefore has to serve.

and a test pins that a `teamId` containing U+0085 is accepted with no clause at all — `tests/all/slack_id_pattern_admitted_characters.rs:428-436`:

    // And a member the model ADMITS draws no clause at all, even when another member of the
    // same request is outside its own expression: only the channel name is named.
    let admitted_team_id = "T012\u{0085}ABCDEFG";

The handler that stores the derived name — `src/ops/register_slack_workspace_for_organization.rs:366-374`:

            .or_insert_with(|| crate::state::SlackWorkspaceConfig {
                team_id: input.team_id.clone(),
                ...
                team_name: crate::state::derived_slack_workspace_name(&input.team_id),

Test coverage of the rule that breaks: `tests/all/slack_workspace_team_name.rs:161-173` asserts distinctness ("Different workspaces are different workspaces: each reports its own name"), but its rows (`named_team_ids`, lines 36-46) only span `T`-runs and multi-byte ids, none ending in U+0085 at the clip boundary, so the collision is not exercised.

## Steps to Reproduce

1. Start the emulator with the Support App service mounted and make the two team ids below console-authorized (as the suites do for ids other than `T012ABCDEFG`).
2. Call `RegisterSlackWorkspaceForOrganization` with `teamId` = "T" repeated 254 times followed by U+0085 (255 characters — admitted by the modelled `^\S+$`). Observe the response `teamName` is "T" repeated 254 times: the U+0085 belonging to the team id was trimmed away, not a dangling suffix character.
3. Call `RegisterSlackWorkspaceForOrganization` again with `teamId` = "T" repeated 254 times followed by two U+0085 characters (256 characters, also admitted). Observe the response `teamName` is again "T" repeated 254 times.
4. Call `ListSlackWorkspaceConfigurations`: two records with different `teamId`s are reported carrying the identical `teamName`, contradicting `derived_slack_workspace_name`'s doc ("two different workspaces have different names") and the rule asserted in tests/all/slack_workspace_team_name.rs:161-173.
