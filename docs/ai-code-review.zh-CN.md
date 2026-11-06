# AI 代码审查

[English](ai-code-review.md) | [简体中文](ai-code-review.zh-CN.md)

`.github/copilot-instructions.md` 指导 Copilot 在更少的审查轮次中发现可操作的回归问题，补充 `AGENTS.md` 中的仓库上下文。

## 审查行为

- 首轮审查覆盖完整：检查实际 PR 差异，沿调用方、验证、持久化和测试追踪行为变化。
- 结合周围的保护条件和预期行为核实每条问题，提供触发场景及受影响代码；同一根因的实例归并反馈。
- 优先检查正确性、安全性、数据保留和具体的用户可见故障；省略纯风格建议及不相关的既有问题。
- 后续审查在可用时使用上次审查的提交和已有讨论。验证两次提交之间的变化及先前修复，包括未修改代码中受影响的行为。除非问题仍存在或发生回归，否则避免重复反馈。
- 明确本仓库的高风险边界：控制器负责持久化修改、标签身份与素材标记、主机/访客权限、版本校验、子进程清理及源文件保留。

## Copilot 集成

GitHub 当前文档说明 Copilot 从 PR 来源分支读取指导文件。需要使用指导的分支应保留此文件。如果指导未被采用，可检查 **Settings → Copilot → Code review → Use custom instructions when reviewing pull requests**。

GitHub 支持 **Lite**、**Balanced** 和 **Max** 审查强度，受仓库及组织限制。较高强度消耗更多 AI 额度，也可能使用更多 Actions 分钟数。新推送的自动审查可由个人设置或分支规则集启用；这些设置独立于此文件。

本 PR 只修改仓库指导，不修改托管强度、计费、自动审查触发条件、审批或分支保护。指导影响模型行为，但无法保证增量审查、强制限制轮数或安装 Anthropic 的审查引擎。应结合确认的缺陷、重复或被否定的意见、审查轮数及回归评估效果，不能只看评论数量。

## 参考资料

- [Anthropic：Solving code review at Anthropic](https://claude.dev/blog/solving-code-review-at-anthropic/)：本次采用其中的 AI 审查原则，包括核实问题、根因归组及聚焦的后续审查。
- [GitHub：自定义 Copilot 代码审查](https://docs.github.com/en/copilot/tutorials/customize-code-review)：支持的指导文件与限制。
- [GitHub：配置 Copilot 代码审查](https://docs.github.com/en/copilot/how-tos/copilot-on-github/set-up-copilot/configure-code-review)：强度与自动审查设置。
