# Code review guidance

Use `AGENTS.md` for the architecture, intentional behavior and verification commands. The goal is to catch regressions in fewer review rounds, without relaxing correctness or security.

## Scope and evidence

- Review the diff against the PR's actual base branch. In a stack, changes already in the parent branch are context, not new changes in this PR.
- On the first pass, trace each changed behavior through its callers, validation, persistence and tests before posting findings. Check the whole changed flow, not only isolated lines.
- Report actionable bugs introduced or made reachable by this change. Identify the triggering input or sequence, affected behavior, and the changed code responsible. Verify that surrounding guards or existing tests do not already rule it out.
- Group instances of the same root cause and identify the other affected locations in the same finding so the author can fix the class of bug together.
- Focus on correctness, data loss, security, compatibility and concrete user-facing failures. Omit cosmetic preferences, speculative refactors and unrelated pre-existing issues. Do report a pre-existing defect when this change makes it newly reachable or worsens its impact.

## High-value checks for this repository

- Keep persistence and file mutations in Rust controller actions. A failed operation must not publish partial live state or replace valid saved data.
- Trace tag and preset changes through hierarchy, local IDs, media assignments, shortcut conflicts, repeated import, legacy data and transactional failure. Presets contain tag preferences only.
- Verify owner/guest authorization in both the browser host and IPC adapter, native-dialog-only file destinations, loopback binding and exact origin checks.
- Check stale project, selection and revision guards around asynchronous work. Pair snapshots with the revision of the state they contain.
- Check playback, proxy and export cancellation, subprocess cleanup and source-file preservation. Preview controls must preserve the documented keyboard and focus behavior.
- Check settings compatibility, preservation of unrelated fields and matching English/Chinese UI and documentation. Verify visible behavior when the change affects a desktop flow.
- Use test and build evidence to assess the changed behavior. Request missing tests for a concrete unverified failure mode; do not demand tests that merely duplicate a trivial implementation.

## Follow-up reviews

- When prior review commits and threads are available, inspect the changes since the last reviewed commit, verify the earlier fixes, and trace their affected behavior. Use unchanged code as context.
- Do not repeat a finding already fixed or still tracked in an existing thread. Reopen the concern only with evidence that it remains unresolved or has regressed.
- If review history is unavailable, review the current PR diff and state that limitation rather than claiming an incremental review.
- Do not suppress a verified defect to reduce the number of findings or review rounds.
