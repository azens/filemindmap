# Issue 管理：GitHub

本项目的 Issue 和规格记录在 https://github.com/azens/filemindmap/issues，使用 `gh` CLI 操作。

## 操作约定

- 创建前运行 `gh repo view --json nameWithOwner`，确认目标为 `azens/filemindmap`。
- 创建：`gh issue create --title "..." --body "..."`。多行正文使用 heredoc。
- 读取：`gh issue view <number> --json number,title,body,labels,comments`。
- 列表：`gh issue list --state open --json number,title,body,labels,comments`；按需添加标签和状态过滤条件。
- 评论：`gh issue comment <number> --body "..."`。
- 添加或移除标签：`gh issue edit <number> --add-label "..."` / `--remove-label "..."`。
- 关闭：先单独评论说明原因，再执行 `gh issue close <number>`。Issue 已关闭时也单独发表评论。
- 子工单：优先使用 GitHub 原生子 Issue；不可用时，在子工单正文顶部写 `Part of #<parent>`，并在父工单任务列表中添加链接。
- 阻塞关系：优先使用 GitHub 原生 Issue 依赖；不可用时，在被阻塞工单正文顶部写 `Blocked by: #<n>, #<n>`。全部阻塞工单关闭后才能开始。

## 将 PR 作为分诊入口

**PRs as a request surface: no.**

## 技能操作映射

- “发布到 Issue 管理系统”：创建 GitHub Issue。
- “获取相关工单”：读取 GitHub Issue 正文和评论。

## Wayfinder 操作

- 路线图：带 `wayfinder:map` 标签的 Issue，保存笔记（Notes）、已有决策（Decisions-so-far）和未知事项（Fog）。
- 子工单：关联到路线图的子 Issue，使用 `wayfinder:<type>` 标签，类型为 `research`、`prototype`、`grilling` 或 `task`。子 Issue 不可用时采用上述回退方式。
- 待办前沿：按路线图顺序，选择首个未关闭、无人认领且无未关闭阻塞项的子工单。
- 认领：以 `gh issue edit <n> --add-assignee @me` 作为会话中的首次写操作。
- 完成：评论记录结论，关闭工单，再向路线图的已有决策部分追加简述和工单链接。
