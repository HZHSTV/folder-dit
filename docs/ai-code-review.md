# AI code review

[English](ai-code-review.md) | [简体中文](ai-code-review.zh-CN.md)

`.github/copilot-instructions.md` guides Copilot to find actionable regressions in fewer review rounds. It supplements the repository context in `AGENTS.md`.

## Review behavior

- Make the initial review comprehensive: inspect the actual PR diff and trace changed behavior through callers, validation, persistence and tests.
- Verify each finding against surrounding guards and intended behavior. Include the triggering scenario and affected code; group instances with the same root cause.
- Prioritize correctness, security, data preservation and concrete user-facing failures. Omit cosmetic suggestions and unrelated pre-existing issues.
- On follow-up, use the prior reviewed commit and existing threads when available. Check the intervening changes and earlier fixes, including behavior affected in unchanged code. Avoid duplicate findings unless the issue persists or regresses.
- Keep the repository's highest-risk boundaries explicit: controller-owned mutations, tag identity and assignments, owner/guest permissions, revision guards, subprocess cleanup and source preservation.

## Copilot integration

GitHub's current documentation says Copilot reads instructions from the PR head branch. Keep the instruction file on branches that should use it. If guidance is not applied, check **Settings → Copilot → Code review → Use custom instructions when reviewing pull requests**.

GitHub supports **Lite**, **Balanced** and **Max** review effort, subject to repository and organization limits. Higher effort consumes more AI credits and may use more Actions minutes. Automatic reviews on new pushes may be enabled by personal settings or branch rulesets; those settings are independent of this file.

This document describes repository review guidance. It does not change hosted effort, billing, automatic-review triggers, approvals or branch protection. Instructions guide model behavior; they cannot guarantee incremental review, enforce a hard round cap, or install Anthropic's reviewer engine. Evaluate the result using confirmed defects, repeated or rejected findings, review rounds and regressions—not comment count alone.

## References

- [Anthropic: Solving code review at Anthropic](https://claude.dev/blog/solving-code-review-at-anthropic/) — the AI review principles adapted here: verified findings, root-cause grouping and focused follow-up.
- [GitHub: Customizing Copilot code review](https://docs.github.com/en/copilot/tutorials/customize-code-review) — supported instruction files and limitations.
- [GitHub: Configuring Copilot code review](https://docs.github.com/en/copilot/how-tos/copilot-on-github/set-up-copilot/configure-code-review) — effort levels and automatic-review settings.
