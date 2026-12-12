# AI 代码审查

[English](ai-code-review.md) | [简体中文](ai-code-review.zh-CN.md) · [仓库指南](../AGENTS.zh-CN.md)

审查标准集中在 [Copilot 指令](../.github/copilot-instructions.md)，涵盖证据、范围、高风险变更和后续审查。请根据[验证表](development.zh-CN.md#按变更选择检查)在本地复现问题。

## 审查拉取请求

1. 核对目标分支和来源分支的提交。沿调用方、持久化逻辑和测试追踪每项行为变更。
2. 对每个问题复现触发条件，或根据代码说明失败原因。按根因归类，记录修复和验证方式。
3. 后续推送时，针对最新提交复核已有讨论并检查期间的变更。除行内评论外也要阅读审查摘要。若缺少历史记录，请审查完整差异并说明情况。

## 配置审查工具

参阅 GitHub 的[自定义指令](https://docs.github.com/en/copilot/tutorials/customize-code-review)和[审查设置](https://docs.github.com/en/copilot/how-tos/copilot-on-github/set-up-copilot/configure-code-review)指南。指令未生效时，检查 PR 分支上的指令文件及仓库设置。审查力度、自动请求、计费和分支保护单独配置。

本指南参考的[审查原则](https://claude.dev/blog/solving-code-review-at-anthropic/)强调核实缺陷和针对性复查。调整指令时，关注已确认的回归、重复报告和审查轮次。
