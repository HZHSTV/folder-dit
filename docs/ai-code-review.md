# AI code review

[English](ai-code-review.md) | [简体中文](ai-code-review.zh-CN.md) · [Repository guide](../AGENTS.md)

Keep review criteria in [Copilot instructions](../.github/copilot-instructions.md). They cover evidence, scope, high-risk changes and follow-up reviews. Use the [verification table](development.md#choose-checks-by-change) to reproduce findings locally.

## Review a pull request

1. Confirm the base and head commits. Trace each changed behavior through its callers, persistence and tests.
2. For each finding, reproduce the trigger or explain the failure from the code. Group instances by root cause. Record the fix and the check that covers it.
3. On later pushes, verify existing threads against the new head and inspect the intervening changes. Read review summaries as well as inline comments. If history is missing, review the complete diff and say so.

## Configure the reviewer

Follow GitHub’s guides for [custom instructions](https://docs.github.com/en/copilot/tutorials/customize-code-review) and [review settings](https://docs.github.com/en/copilot/how-tos/copilot-on-github/set-up-copilot/configure-code-review). Check the instructions on the PR branch and the repository settings when a review misses them. Review effort, automatic requests, billing and branch protection are configured separately.

The [review principles](https://claude.dev/blog/solving-code-review-at-anthropic/) behind this guidance favor verified defects and focused follow-up. Track confirmed regressions, duplicate findings and review rounds when adjusting the instructions.
