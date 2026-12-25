# AI 对话、NPC 自动化与原生 MCP Server 指南

[返回文档中心](./README.md) · [返回项目主页](../README.md)

`cnb` 原生集成了面向 AI 时代研发协同的三大子系统——让你既能在终端与 CI 脚本中直接调度云端 AI 角色（NPC）、基于仓库知识库进行 RAG 问答与 Token 成本审计，也能以**零 Node.js 依赖**的单二进制启动本地 MCP（Model Context Protocol）Server，把完整的 CNB OpenAPI 与云原生开发机远程算力无缝暴露给本地 AI 编程助手。

| 命令 | 核心定位 | 典型场景 |
| --- | --- | --- |
| `cnb npc` | 云端 AI 角色（NPC）触发、追踪与可观测性 | 免发评论直接通过 API 召唤 `@CodeBuddy` 或自定义 NPC 分析日志、开启工作模式自动改代码提 PR、审计仓库内 NPC 产生的 PR / 推送 / 唤起记录 |
| `cnb ai` | 仓库知识库 RAG 对话与构建流水线 AI 用量审计 | 结合仓库知识库检索（`--kb`）回答架构与代码问题、在流水线中用管道输入做智能总结、按模型统计构建 `SN` 的 Token 与积分消耗 |
| `cnb mcp` | 原生 Rust stdio JSON-RPC 2.0 MCP Server | 为 Claude Code、CodeBuddy、Cursor、Antigravity、Claude Desktop 一键接入 8 个 CNB 平台与云原生开发机远程执行工具 |

---

## 目录

1. [`cnb npc` — 云端 AI 角色（NPC）调度与可观测性](#1-cnb-npc--云端-ai-角色npc调度与可观测性)
   - [1.1 `cnb npc run`：触发 NPC 流水线任务（`api@npc`）](#11-cnb-npc-run触发-npc-流水线任务apinpc)
   - [1.2 默认只读模式 vs `-w / --work-mode` 工作模式](#12-默认只读模式-vs--w----work-mode-工作模式)
   - [1.3 NPC 可观测性：`prs`、`commits`、`actions`](#13-npc-可观测性prscommitsactions)
   - [1.4 `cnb npc search`：全局语义检索 NPC 角色](#14-cnb-npc-search全局语义检索-npc-角色)
2. [`cnb ai` — 仓库知识库 RAG 对话与流水线 AI 用量审计](#2-cnb-ai--仓库知识库-rag-对话与流水线-ai-用量审计)
   - [2.1 `cnb ai chat`：AI 对话与 `--kb` 知识库检索增强（RAG）](#21-cnb-ai-chatai-对话与---kb-知识库检索增强rag)
   - [2.2 `cnb ai audit`：构建流水线 AI Token 与积分消耗审计](#22-cnb-ai-audit构建流水线-ai-token-与积分消耗审计)
3. [`cnb mcp` — 零 Node 依赖原生 Rust stdio MCP Server](#3-cnb-mcp--零-node-依赖原生-rust-stdio-mcp-server)
   - [3.1 核心架构与协议特性](#31-核心架构与协议特性)
   - [3.2 AI 客户端接入配置示例](#32-ai-客户端接入配置示例)
   - [3.3 全部 8 个 MCP 工具契约参考](#33-全部-8-个-mcp-工具契约参考)
   - [3.4 端到端 AI Agent 协同工作流实战](#34-端到端-ai-agent-协同工作流实战)
4. [相关文档](#4-相关文档)

---

## 1. `cnb npc` — 云端 AI 角色（NPC）调度与可观测性

`cnb npc` 封装了 CNB 平台的 NPC 触发接口与 `NpcObservability` 观测体系，包含以下子命令：

| 子命令 | 别名 | 对应 OpenAPI 接口 | 说明 |
| --- | --- | --- | --- |
| `cnb npc run <NPC>` | `start`, `trigger` | `POST /{repo}/-/npc/start` | 在指定仓库触发 `api@npc` 事件运行 NPC 任务，支持 `--watch` 实时追踪并输出全阶段构建日志 |
| `cnb npc prs` | — | `GET /{repo}/-/npc-observability/prs` | 查询仓库内由 NPC 提交的合并请求（PR）列表 |
| `cnb npc commits` | — | `GET /{repo}/-/npc-observability/commits` | 查询仓库内由 NPC 触发的 Git 分支推送记录 |
| `cnb npc actions` | — | `GET /{repo}/-/npc-observability/actions` | 查询仓库内通过 `@NPC` 唤起的调用与分发状态记录 |
| `cnb npc search <QUERY>` | — | `GET /search/npc` | 按关键词或语义描述全局搜索公开及有权限的自定义 NPC 角色 |

### 1.1 `cnb npc run`：触发 NPC 流水线任务（`api@npc`）

```bash
cnb npc run [OPTIONS] <NPC>
# 等价别名：
cnb npc start [OPTIONS] <NPC>
cnb npc trigger [OPTIONS] <NPC>
```

#### `api@npc` 运行机制

通过 `cnb npc run` 调用 `POST /{repo}/-/npc/start`，相当于在沙箱流水线中直接唤起指定 NPC（自带其角色设定、Skills 与流水线配置），与在 Issue/PR 评论区 `@NPC` 相比有两个关键特征：

1. **静默执行**：执行状态不会自动挂载到某个 Issue 或 PR 页面；NPC 是否发表评论、回复到哪里完全由你在 `-p / --prompt` 中的指令决定。
2. **显式传入上下文**：接口本身不绑定 Issue/PR 编号。若需要处理特定单据，请在提示词中直接写明（例如：*「请排查最近一次失败构建原因，并将结论评论到 Issue #42」*；若仅需在日志查看，可写明*「仅在构建日志输出结论，不要发表评论」*）。

#### `<NPC>` 句柄写法

- CLI 会自动校验并补全前导 `@`：`CodeBuddy` 与 `@CodeBuddy` 完全等价。
- 调用自定义仓库定义的 NPC 角色时，使用 `@组织/仓库(角色名)` 格式，例如 `'@my-org/ai-agents(安全专家)'`（注意在 Shell 中包含括号时加引号）。

#### 参数说明

| 参数 | 说明 |
| --- | --- |
| `<NPC>` | **必填**。目标 NPC 标识（如 `@CodeBuddy` 或 `@group/repo(role)`），省略 `@` 时自动补全 |
| `-p, --prompt <TEXT>` | 任务提示词（作为 `userPrompt` 发送，并在构建环境暴露为 `CNB_NPC_USER_PROMPT`） |
| `-f, --prompt-file <FILE>` | 从文件读取任务提示词（传 `-` 从标准输入读取；未传 `-p`/`-f` 时也会自动尝试读取非交互式管道 `stdin`） |
| `-R, --repo <OWNER/REPO>` | 目标执行仓库（省略时按 `CNB_REPO_SLUG` 或当前目录 Git remote 自动推断） |
| `-b, --branch <BRANCH>` | 指定目标代码分支（默认取仓库默认分支） |
| `--tag <TAG>` | 指定目标 Git Tag（优先级高于 `-b / --branch`） |
| `--sha <SHA>` | 指定目标提交 SHA（优先级高于 `--tag` 与 `-b / --branch`） |
| `-s, --system-prompt <TEXT>` | 完全覆盖 NPC 流水线中 `npc:go` 的系统提示词（生效值暴露为 `CNB_NPC_SYSTEM_PROMPT`，原角色设定仍保留在 `CNB_NPC_PROMPT`） |
| `-w, --work-mode` | 开启**工作模式**（`workMode: true`），允许 NPC 写代码、推分支、提 PR（详见 [1.2 节](#12-默认只读模式-vs--w----work-mode-工作模式)） |
| `-T, --title <TITLE>` | 自定义本次触发的构建标题 |
| `--env <KEY=VALUE>` | 向 NPC 构建流水线注入环境变量（可重复传入多次） |
| `--sync` | 等待云端流水线容器启动后再从触发接口返回（注意：**不等** NPC 任务执行完毕） |
| `--no-sync` | 触发后立即返回构建号 `sn` 与日志链接（与 `--sync` 互斥） |
| `--watch` | 触发后持续轮询 `GET /{repo}/-/build/status/{sn}` 直至构建进入终态，并自动拉取打印全部阶段日志 |
| `--interval <SECS>` | `--watch` 轮询间隔秒数（默认 `3`，范围 `1..=3600`） |
| `--timeout <SECS>` | `--watch` 最大等待超时秒数（默认上限 `7200` 秒） |
| `--exit-status` | 配合 `--watch` 使用：当构建终态不是 `success` 时以非零退出码（`8`）退出，便于 CI 门禁编排 |
| `--json [<FIELDS>]` | 输出结构化 JSON（可选逗号分隔字段：`npc,sn,buildLogUrl,url,success,message,workMode,status,stages`） |
| `-q, --jq <EXPR>` | 使用内置纯 Rust `jq` 引擎过滤 JSON 输出 |
| `-t, --template <TEMPLATE>` | 使用 Go 模板格式化输出 |

### 1.2 默认只读模式 vs `-w / --work-mode` 工作模式

理解 `api@npc` 的权限边界对于自动化闭环至关重要：

| 模式 | CLI 参数 | NPC 流水线内能力边界 | 调用方角色与令牌权限要求 |
| --- | --- | --- | --- |
| **只读模式**（默认） | 不传 `-w` | 流水线内 `CNB_TOKEN` 对代码与 PR 只读；可读取仓库代码、查询日志、在有权限的 Issue/PR 下发表评论，**不可**推送代码或创建 PR | 仓库 **Reporter 及以上**成员；令牌包含 `repo-npc-start:r`（若调用自定义 NPC，还需对 NPC 定义仓库有读权限） |
| **工作模式** | `-w` / `--work-mode` | 切换为 NPC 工作模式权限，**可以修改代码、提交 commit、推送分支并创建 PR** | 必须**同时满足**：<br>1. 调用者为仓库 **Developer 及以上**角色；<br>2. 访问令牌包含 `repo-npc-start:rw` 权限 |

> **重要提示（服务端静默降级机制）**：当传入 `-w / --work-mode` 但令牌缺少 `repo-npc-start:rw` 权限或调用者角色不足 Developer 时，CNB 服务端会将 `workMode` **强制降级为 `false`（按只读模式运行）且接口不会报错**。此外，若开启 `--watch` 拉取构建状态与阶段日志，同一令牌还需包含 `repo-cnb-trigger:r` 权限。详情可参见 [认证与配置指南](./auth-and-config.md)。

#### 常用示例

```bash
# 1. 只读分析：召唤 @CodeBuddy 诊断问题并回写到 Issue
cnb npc run @CodeBuddy \
  -p "请分析 main 分支最近一次失败流水线的原因，并将修复建议评论到 Issue #18"

# 2. 工作模式闭环 + 实时日志追踪：让 NPC 修改代码、发 PR，并在失败时返回非零退出码
cnb npc run CodeBuddy \
  -p "修复 src/parser.rs 中空输入的崩溃问题，补充单元测试并提交 PR 到 main 分支" \
  --work-mode \
  --branch main \
  --watch \
  --exit-status

# 3. 调用自定义角色 NPC，覆盖系统提示词并注入业务环境变量
cnb npc run '@my-org/npc-hub(代码评审官)' \
  -f ./review-task.md \
  -s "你是一名严格的 Rust 安全审计专家，只输出高危问题清单" \
  --env TARGET_PR=105 \
  --env STRICT_LEVEL=high

# 4. 在脚本中获取触发后的构建号 SN
SN=$(cnb npc run @CodeBuddy -p "整理本周变更摘要" --no-sync --json sn -q '.sn')
echo "Triggered NPC build: $SN"
```

### 1.3 NPC 可观测性：`prs`、`commits`、`actions`

以下三个子命令用于审计仓库内 NPC 的实际产出与唤起历史（需仓库 **Reporter 及以上**成员，且令牌包含 `repo-cnb-history:r` 权限；时间窗口默认最近 7 天，`--start-time` 与 `--end-time` 跨度上限为 90 天）。

#### `cnb npc prs` — 查看 NPC 创建的 PR

```bash
cnb npc prs [OPTIONS]
```

| 参数 | 说明 |
| --- | --- |
| `--state <STATE>` | 按 PR 当前状态过滤：`open`、`merged`、`closed`、`all` |
| `--npc-name <NAME>` | 按 NPC 角色名过滤（如 `CodeBuddy`） |
| `--npc-slug <SLUG>` | 按 NPC 定义仓库路径过滤（`OWNER/REPO`） |
| `--start-time <ISO8601>` | 起始时间（按 PR 创建时间过滤，如 `2026-08-01T00:00:00Z`） |
| `--end-time <ISO8601>` | 结束时间（ISO8601 格式） |
| `-R, --repo <OWNER/REPO>` | 目标仓库 |
| `-L, --limit <N>` / `--paginate` | 限制返回条数（默认 `20`）或自动翻页拉取全部结果 |
| `--json` / `-q, --jq` / `-t, --template` | 结构化输出（字段含 `iid`, `state`, `npc_name`, `npc_slug`, `sn`, `pipeline_id`, `sha`, `slug`, `create_time`, `update_time`） |

```bash
# 查看最近由 CodeBuddy 提交且已合并的 PR
cnb npc prs --state merged --npc-name CodeBuddy

# 导出所有未关闭的 NPC PR 编号与对应上游流水线 SN
cnb npc prs --state open --json iid,sn,npc_name
```

#### `cnb npc commits` — 查看 NPC 推送的 Commit 记录

```bash
cnb npc commits [OPTIONS]
```

支持 `--npc-name <NAME>`、`--npc-slug <SLUG>`、`--start-time <ISO8601>`、`--end-time <ISO8601>`、`-R/--repo`、`-L/--limit`、`--paginate` 及 `--json`/`--jq`/`--template`（字段含 `ref`, `sha`, `before_sha`, `commits_count`, `npc_name`, `npc_slug`, `sn`, `pipeline_id`, `create_time`）。

```bash
cnb npc commits -L 10
cnb npc commits --json ref,sha,commits_count,sn -q '.[] | "\(.ref) \(.sha[0:8]) (\(.commits_count) commits)"'
```

#### `cnb npc actions` — 查看 `@NPC` 唤起与分发记录

```bash
cnb npc actions [OPTIONS]
```

展示仓库内通过评论 `@NPC` 触发的调度审计明细，表格 `STATUS` 列自动将状态码映射为语义标签：`dispatched`（`status=0` 已分发）、`ignored`（`status=1` 被忽略，JSON 中含 `ignore_code` 与 `ignore_reason`）、`failed`（`status=2` 分发失败，JSON 中含 `dispatch_error`）。

| 参数 | 说明 |
| --- | --- |
| `--event <EVENT>` | 按评论事件类型过滤：仅支持 `issue.comment@npc` 或 `pull_request.comment@npc` |
| `--npc-name <NAME>` | 按 NPC 角色名过滤 |
| `--npc-slug <SLUG>` | 按 NPC 定义仓库路径过滤（`OWNER/REPO`） |
| `--trigger-user <USER>` | 按发表评论的触发者用户名过滤 |
| `--start-time <ISO8601>` | 起始时间（ISO8601，默认 7 天前） |
| `--end-time <ISO8601>` | 结束时间（ISO8601） |
| `-R, --repo <OWNER/REPO>` | 目标仓库 |
| `-L, --limit <N>` / `--paginate` | 条数上限（默认 `20`）或全量翻页 |

```bash
# 排查为何某位成员在 PR 评论里 @NPC 未触发或分发失败
cnb npc actions --event pull_request.comment@npc --trigger-user alice --json status,npc_name,ignore_reason,dispatch_error,sn
```

### 1.4 `cnb npc search`：全局语义检索 NPC 角色

```bash
cnb npc search [OPTIONS] <QUERY>
```

调用 `GET /search/npc`（需令牌包含 `repo-basic-info:r` 与 `repo-code:r` 权限），按相关性返回公开及可访问的 NPC 角色（注：`cnb search npc [KEY]` 提供相同的检索能力）。

- `<QUERY>`：必填，搜索关键词或能力描述（如 `"rust 安全审计"`、`"前端重构"`）。
- `--top <N>`：返回数量上限（范围 `1..=20`，默认 `10`；未传 `--top` 时也会采纳 `-L / --limit` 并自动钳制在 `20` 以内）。

```bash
cnb npc search "代码评审" --top 5
cnb npc search "rust" --json name,slug,score,slogan
```

---

## 2. `cnb ai` — 仓库知识库 RAG 对话与流水线 AI 用量审计

`cnb ai` 提供直接面向仓库上下文的对话补全与构建维度的大模型成本统计：

| 子命令 | 别名 | 对应 OpenAPI 接口 | 说明 |
| --- | --- | --- | --- |
| `cnb ai chat [PROMPT]` | `ask` | `GET /{repo}/-/knowledge/base/query`（可选）+ `POST /{repo}/-/ai/chat/completions` | 发送 AI 对话请求，支持 `--kb` 自动检索仓库知识库注入上下文 |
| `cnb ai audit [SN]` | `usage` | `GET /{repo}/-/build/status/{sn}` + `GET /{repo}/-/build/logs/ai-audit/{sn}/{pipelineId}` | 按模型汇总指定构建 `SN` 的请求数、各类 Token 与消费积分 |

### 2.1 `cnb ai chat`：AI 对话与 `--kb` 知识库检索增强（RAG）

```bash
cnb ai chat [OPTIONS] [PROMPT]
# 等价别名：
cnb ai ask [OPTIONS] [PROMPT]
```

#### 参数说明

| 参数 | 说明 |
| --- | --- |
| `[PROMPT]` | 提问文本；省略时依次从 `-f / --prompt-file` 或管道 `stdin` 读取 |
| `-f, --prompt-file <FILE>` | 从指定文件读取提问内容（传 `-` 读取标准输入） |
| `-R, --repo <OWNER/REPO>` | 目标仓库（决定调用的仓库路径及 `--kb` 检索的知识库归属） |
| `-m, --model <MODEL>` | 指定请求的模型名称（省略时使用平台默认模型） |
| `-s, --system <TEXT>` | 注入 `role: "system"` 系统提示词 |
| `--kb` | 开启仓库知识库 RAG：先检索 `/{repo}/-/knowledge/base/query`，再将命中文档切片前置注入对话提示词 |
| `--top-k <N>` | 开启 `--kb` 时检索返回的知识库分块数量（不传则使用服务端默认值 `5`） |
| `--score-threshold <SCORE>` | 开启 `--kb` 时的最低相关性分数阈值（如 `0.5`） |
| `--json [<FIELDS>]` | 输出完整 JSON 响应（含 `id,object,created,model,choices,content,usage,kb_chunks`） |
| `-q, --jq <EXPR>` | 使用 `jq` 表达式提取字段 |
| `-t, --template <TEMPLATE>` | 使用 Go 模板渲染输出 |

#### `--kb` 知识库 RAG 工作流

当传入 `--kb` 时，`cnb ai chat` 在单次命令内自动执行两阶段增强：

1. **向量检索**：以你的 `[PROMPT]` 请求 `GET /{repo}/-/knowledge/base/query`（附带 `--top-k` 与 `--score-threshold`），获取匹配的文本分块 `chunk`、匹配度 `score` 及 `metadata`（自动提取 `path` / `source` / `file` 等文件路径标签），并在非 JSON 模式下向 `stderr` 提示命中的分块数量。
2. **上下文组装与补全**：将非空知识分块按编号、来源文件与分数格式化为参考块，前置拼接到用户消息中，再以 `stream: false` 调用 `POST /{repo}/-/ai/chat/completions`，将生成的回复纯净输出到 `stdout`。

> **权限与调用环境说明**：`ai/chat/completions` 与 `knowledge/base/query` 均要求令牌具备 `repo-code:r` 权限。需注意：CNB 流水线内置注入的临时 `CNB_TOKEN` 仅允许在 CNB 流水线容器内部调用 `/{repo}/-/ai/chat/completions`；在本地终端调用时，请使用 `cnb auth login` 获取的 OAuth2 登录态或具备 `repo-code:r` 权限的个人访问令牌。若只需单独调试知识库分块召回（或使用 `--metadata-filter`），也可运行 `cnb search kb <QUERY>`（详见 [命令参考手册](./commands-reference.md)）。

#### 常用示例

```bash
# 1. 结合当前仓库知识库问答架构设计
cnb ai chat "云原生开发机 SSH 主机指纹校验是怎么实现的？" --kb --top-k 5

# 2. 通过管道把 git diff 喂给 AI 做上线前自检
git diff --staged | cnb ai ask -s "请审查以下改动是否存在并发竞争或错误处理遗漏，按严重级别列出"

# 3. 指定模型并导出包含知识库引用来源的 JSON
cnb ai chat "如何配置 docker.volumes 写时复制缓存？" \
  --kb \
  --score-threshold 0.4 \
  -m deepseek-v3 \
  --json content,kb_chunks
```

### 2.2 `cnb ai audit`：构建流水线 AI Token 与积分消耗审计

```bash
cnb ai audit [OPTIONS] [SN]
# 等价别名：
cnb ai usage [OPTIONS] [SN]
```

#### 参数说明与自动发现机制

| 参数 | 说明 |
| --- | --- |
| `[SN]` | 构建流水线序列号（如 `cnb-1qa-1i3f5ecau`）；省略时自动回退读取流水线环境变量 `CNB_BUILD_ID` |
| `-p, --pipeline <ID>` | 指定子流水线 ID 或显示名称。**省略时自动调用 `GET /{repo}/-/build/status/{sn}` 发现全部子流水线**并汇总统计；若传入的是流水线名称而非内部 ID，遇到 404 时也会自动通过 `build/status/{sn}` 反查真实 ID 重试 |
| `-R, --repo <OWNER/REPO>` | 目标仓库（需令牌具备 `repo-cnb-history:r` 权限） |
| `--json` / `-q, --jq` / `-t, --template` | 输出结构化审计报表（字段：`sn`, `pipeline_id`, `code`, `content.models`, `content.total`，多子流水线时额外包含 `pipelines` 明细数组） |

#### 指标口径说明

表格按模型名称分组输出，并在多模型场景下自动附加 `TOTAL` 汇总行：

- `REQUESTS`（`request_count`）：模型 API 调用总次数
- `PROMPT`（`prompt_tokens`）：输入 Token 总数
- `CACHED`（`prompt_cached_tokens`）：命中缓存读取的输入 Token 数（`prompt_tokens` 的子集；JSON 中还包含缓存写入字段 `prompt_cache_write_tokens`）
- `COMPLETION`（`completion_tokens`）：输出补全 Token 数
- `THINKING`（`thinking_tokens`）：推理思考链 Token 数
- `TOTAL TOKENS`（`total_tokens`）：总 Token 数
- `CREDITS`（由接口 `milli_credit` 毫积分换算）：实际消费积分（`milli_credit / 1000.0`，保留 3 位小数，例如 `2500` 毫积分显示为 `2.500`）

```bash
# 查看单次构建的 AI 模型 Token 与积分账单
cnb ai audit cnb-1qa-1i3f5ecau

# 在 CNB 流水线收尾阶段直接审计当前构建（自动读取 CNB_BUILD_ID 与 CNB_REPO_SLUG）
cnb ai usage --json -q '.content.total'
```

---

## 3. `cnb mcp` — 零 Node 依赖原生 Rust stdio MCP Server

```bash
cnb mcp [OPTIONS]
```

`cnb mcp` 将整个 `cnb` CLI、离线平台知识指南以及云原生开发机远程执行能力封装为一个**纯原生 Rust 实现的 stdio MCP Server**。无需在本机安装 Node.js / `npx` 或额外 Skills，只要把 `cnb mcp` 配进 AI 客户端，Agent 就能自主登录 CNB、操作 Issue/PR/流水线，甚至直接把本地修改同步到云端 64 核 / GPU 开发机上跑编译与测试。

### 3.1 核心架构与协议特性

- **零外部运行时 & 未登录冷启动**：单二进制直接通过 `tokio::io::stdin()` / `stdout()` 通信；`cnb mcp` 在鉴权上下文构建之前启动，即使本机尚未登录也能正常完成 MCP 握手，随后由 Agent 调用 `cnb_login` 引导用户完成浏览器设备码授权。
- **双帧自适应传输（NDJSON + `Content-Length:`）**：服务端逐条自动探测客户端发送的 JSON-RPC 2.0 消息帧格式，并严格按同一帧格式回包：
  - **NDJSON（换行分隔 JSON）**：Claude Code、CodeBuddy、Cursor、Antigravity 及 MCP 官方 SDK 默认的 stdio 传输方式（每条 JSON 单行结尾 `\n`）。
  - **`Content-Length:` HTTP/LSP 头**：兼容采用 `Content-Length: <UTF-8字节数>\r\n\r\n<JSON>`（支持附带 `Content-Type:` 头）的 LSP 风格 MCP 客户端。
- **多版本协议协商**：支持 `2024-11-05`、`2025-03-26`、`2025-06-18`、`2025-11-25` 协议版本（未知版本自动回退协商为 `2024-11-05`），实现 `initialize`、`notifications/initialized`、`ping`、`tools/list`、`tools/call`（以及兼容客户端探测的 `resources/list`、`prompts/list` 与 JSON-RPC 批处理数组）。
- **>100 KiB 大输出智能截断与私有会话临时目录落盘**：当 `cnb_run` 或 `cnb_ws_*` 子命令输出超过 **100 KiB**（`102,400` 字节）时，服务端严格对齐 UTF-8 多字节字符边界，仅内联返回开头 **40 KiB** 与结尾 **40 KiB**，同时将完整原始日志原子写入用户私有会话目录 `~/.cnb/mcp-logs/session-<pid>-<seq>/cnb-mcp-<pid>-<timestamp>-<seq>.log`（目录 `0700`、文件创建即 `0600` 私有权限，并在 MCP 会话结束退出时自动清理），并在返回文本中附上该文件绝对路径，既避免大日志冲爆上下文，又保证中间细节零丢失且无多用户 `/tmp` 泄露风险。
- **纯净流隔离**：子进程自动注入 `NO_COLOR=1` 去除 ANSI 转义码；所有调试信息（`--debug`）仅写往 `stderr`，确保 `stdout` 永远只有合法的 JSON-RPC 帧。

#### `cnb mcp` 启动选项与平台/仓库推断优先级

| 启动参数 | 说明 |
| --- | --- |
| `--cwd <DIR>` | 默认工作目录（当工具调用未显式传 `cwd` 参数时，用于推断 Git 仓库与平台域名） |
| `--host <HOST>` | 锁定目标 CNB 平台域名（默认 `"cnb.cool"`，也可通过环境变量 `CNB_HOST` 指定） |
| `-R, --repo <OWNER/REPO>` | 全局仓库覆盖参数 |
| `--debug` | 向 `stderr` 输出收发的 JSON-RPC 帧与底层 API 调试日志 |
| `--no-color` | 禁用颜色输出 |

- **平台域名推断顺序**：工具参数 `host` > 启动参数 `--host` / 环境变量 `CNB_HOST` / `CNB_API_ENDPOINT` > 工具参数 `cwd`（或 `--cwd`）下 Git remote 匹配的已认证域名或 `*.cnb.cool` > `~/.cnb/config.yml` 中的 `host`（默认 `cnb.cool`）。
- **目标仓库推断顺序**：命令显式 `--repo` > `CNB_REPO_SLUG` > `cwd` 目录下的 Git remote URL。登录态统一按平台域名读写 `~/.cnb/token`（`auths[<host>]`，与 `@cnbcool/cnb-cli` 完全互通）。

### 3.2 AI 客户端接入配置示例

确保 `cnb` 二进制已加入系统 `PATH`（或填写编译产物的绝对路径，如 `/Users/you/.cargo/bin/cnb`）。

#### Claude Code

可直接通过命令行一键注册：

```bash
claude mcp add --transport stdio cnb -- cnb mcp
```

或在项目根目录 `.mcp.json` / 全局 `~/.claude.json` 中添加：

```json
{
  "mcpServers": {
    "cnb": {
      "type": "stdio",
      "command": "cnb",
      "args": ["mcp"]
    }
  }
}
```

#### CodeBuddy（`~/.codebuddy/mcp.json`）

```json
{
  "mcpServers": {
    "cnb": {
      "type": "stdio",
      "command": "cnb",
      "args": ["mcp"]
    }
  }
}
```

#### Cursor（`.cursor/mcp.json` 或 `~/.cursor/mcp.json`）

```json
{
  "mcpServers": {
    "cnb": {
      "command": "cnb",
      "args": ["mcp"]
    }
  }
}
```

#### Antigravity（`mcp_config.json`）

```json
{
  "mcpServers": {
    "cnb": {
      "command": "cnb",
      "args": ["mcp"]
    }
  }
}
```

#### Claude Desktop（`claude_desktop_config.json`）

- macOS：`~/Library/Application Support/Claude/claude_desktop_config.json`
- Windows：`%APPDATA%\Claude\claude_desktop_config.json`

```json
{
  "mcpServers": {
    "cnb": {
      "command": "/usr/local/bin/cnb",
      "args": ["mcp"]
    }
  }
}
```

#### 私有化部署或固定默认工作区写法

若企业使用私有化 CNB 实例，或希望在不传 `cwd` 的客户端中固定默认仓库目录，可在 `args` 中追加 `--host` 与 `--cwd`：

```json
{
  "mcpServers": {
    "cnb-enterprise": {
      "command": "cnb",
      "args": ["mcp", "--host", "cnb.example.com", "--cwd", "/path/to/your/repo"]
    }
  }
}
```

### 3.3 全部 8 个 MCP 工具契约参考

| 工具名 | 只读/变更 | 核心用途 |
| --- | --- | --- |
| `cnb_status` | 只读 | 检查目标平台的登录状态、自动刷新即将过期的 OAuth2 令牌并在线校验当前账号 |
| `cnb_login` | 状态变更 | 非阻塞发起 OAuth2 设备码登录，立即返回授权链接与用户码，后台协程轮询并在确认后自动写入 `~/.cnb/token` |
| `cnb_logout` | 破坏性变更 | 吊销并删除本机对应 CNB 站点的本地登录凭据 |
| `cnb_run` | 视子命令而定 | 直接执行任意非交互式 `cnb` 子命令（参数数组直传、不经 Shell），>100 KiB 输出自动头尾截断并落盘 |
| `cnb_guide` | 只读 | 离线查阅或检索内置的 6 大 CNB 平台与 CLI 权威指南（流水线、开发机、四层镜像复用、NPC、AI、命令速查） |
| `cnb_ws_list` | 只读 | 以结构化 JSON 列出云原生开发机（等价于 `cnb ws list --json`） |
| `cnb_ws_sync` | 远端变更 | 将本地工作区改动（遵循 `.gitignore`）增量热同步至云端开发机 `/workspace` |
| `cnb_ws_exec` | 远端执行 | 通过 SSH 在云端开发机 `/workspace` 内远程执行构建/测试命令（支持前置自动同步与按需自动开机） |

#### 1) `cnb_status` — 查看登录状态与自动续期

- **输入参数**：
  - `cwd`（`string`，可选）：工作区目录绝对路径，用于按 Git remote 推断目标平台域名。
  - `host`（`string`，可选）：显式指定 CNB 域名（优先于 `cwd` 推断）。
- **行为与输出**：
  - 若当前正在进行 `cnb_login` 后台授权，返回进行中的 `verification_url` 与 `user_code`。
  - 若本地存储的 OAuth2 Token 即将过期且含 `refresh_token`，自动调用 `/oauth2/token` 刷新落盘，随后请求 `GET /user` 校验并返回当前登录用户名、令牌来源（`CNB_TOKEN` / `CNB_TOKEN_FOR_CODEBUDDY` / `credential file`）及 API 端点；未登录时返回引导调用 `cnb_login` 的提示文本。

#### 2) `cnb_login` — 非阻塞 OAuth2 设备码登录

- **输入参数**：
  - `cwd`（`string`，可选）：工作区目录路径。
  - `host`（`string`，可选）：目标 CNB 域名（默认 `cnb.cool`）。
- **行为与输出**：
  1. 请求 `POST /oauth2/device/auth`（`client_id=cnb_cli`）获取设备码。
  2. 通过 `tokio::spawn` 启动后台轮询任务（有效期最多 10 分钟，自动处理 `authorization_pending` 及 RFC 8628 `slow_down` `+5s` 退避），**工具调用本身立即返回** `verification_url`（优先含预填码的完整链接）和 `user_code`，绝不卡死 MCP 请求。
  3. 用户在浏览器点击确认后，后台轮询自动将凭据以 `0600` 权限原子写入 `~/.cnb/token`（保留其他站点登录态）；同一域名重复调用 `cnb_login` 会复用进行中的授权会话而不会重复开启轮询。

#### 3) `cnb_logout` — 退出平台登录

- **输入参数**：
  - `cwd`（`string`，可选）：工作区目录路径。
  - `host`（`string`，可选）：目标 CNB 域名。
- **行为与输出**：清理后台待完成登录状态，调用 `/oauth2/revoke` 尝试吊销令牌，并从 `~/.cnb/token` 中移除对应站点条目。

#### 4) `cnb_run` — 安全执行任意 `cnb` 命令

- **输入参数**：
  - `args`（`string[]`，**必填**）：`cnb` 之后的参数数组。**原样传给 `cnb` 进程，不经过 Shell**——包含换行符、引号、反引号或 `$` 的多行 Issue/PR 正文只需直接作为单个数组元素传入，无需任何 Shell 转义。
  - `cwd`（`string`，可选）：子进程执行目录（用于推断仓库及解析 `-f` 等相对路径文件）。
  - `host`（`string`，可选）：显式覆盖目标 CNB 平台域名。
- **安全拦截与输出约定**：
  - **拦截列表**：禁止在 `cnb_run` 内递归调用 `mcp`（如 `["mcp"]`），禁止交互式登录 `["login"]` / `["auth", "login"]`（允许传 `--help` / `-h` 查看帮助；登录请使用 `cnb_login`），并禁止会无限阻塞的交互隧道与流式命令（交互式 `ws ssh`［`ws ssh --config` 允许］、`ws ports forward`、`run/ws logs -f/--follow`）。单次子进程调用设有 `120s` 超时保护。
  - 子命令退出码非 `0` 时，MCP 响应标记 `isError: true` 并在末尾附带 `[exit code <N>]`；输出超过 `100 KiB` 时自动截断并给出完整日志临时文件路径。

#### 5) `cnb_guide` — 内置平台与 CLI 知识检索

- **输入参数**：
  - `topic`（`string`，可选；同时兼容 `name` 别名）：直接获取完整专题文档。可选值与别名如下：
    - `pipeline`（别名：`cnb-pipeline`, `.cnb.yml`, `ci`, `build`, `runner`）：`.cnb.yml` 语法、`runner.cpus` 与 ARM64/GPU/L40 标签、`services: [docker, vscode]`、`api_trigger` 与定时任务。
    - `workspace`（别名：`ws`, `cs`, `codespace`, `dev`, `vscode`, `ssh`, `ports`, `preview`）：云原生开发机配置、免改 YAML 动态扩缩容、官方 SSH 主机指纹、`CNB_VSCODE_PROXY_URI` `.cnb.run` 端口预览与自动文件备份保护。
    - `image-reuse`（别名：`image`, `images`, `docker`, `cache`, `profile`, `cow`）：四层 Docker 镜像复用体系（自动继承与锁文件哈希缓存、`@repo`/`@org/pkg` 制品库免密简写、`ws image build` 云端预构建、`ws profile` 跨仓预设）。
    - `npc`（别名：`agent`, `codebuddy`, `npc-start`, `observability`）：`cnb npc` 触发、工作模式权限边界与可观测性查询。
    - `ai`（别名：`kb`, `rag`, `knowledge-base`, `chat`, `audit`）：知识库 RAG 对话与构建 AI 用量审计。
    - `cli`（别名：`cheatsheet`, `commands`, `jq`, `template`, `json`）：全量命令速查与 `--json` / `--jq` / `--template` 用法。
  - `query`（`string`，可选）：自然语言问题或关键词检索（如 `"vscode port preview"`、`"4-layer docker image reuse"`），按标题、别名与正文词频打分返回最相关的 1~2 个专题章节。
  - 两者皆不传时：返回全部 6 个专题的目录索引与调用示例。

#### 6) `cnb_ws_list` — 列出云原生开发机

- **输入参数**：
  - `repo`（`string`，可选）：按 `OWNER/REPO` 过滤仓库。
  - `status`（`string`，可选）：按状态过滤（`running`、`closed`、`all`）。
  - `cwd`（`string`，可选）：本地工作目录。
  - `host`（`string`，可选）：显式指定目标 CNB 域名。
- **行为与输出**：内部调用 `cnb ws list --json [--repo ...] [--status ...]`，返回开发机列表 JSON（含 `sn`、`slug`、`branch`、`status`、`ssh`、`create_time` 等字段）。

#### 7) `cnb_ws_exec` — 在云端开发机远程执行命令

- **输入参数**：
  - `command`（`string[]`，**必填**）：要在远端容器 `/workspace` 中执行的命令及参数数组（例如 `["cargo", "test", "--all-targets"]`）。
  - `repo`（`string`，可选）：目标仓库（`OWNER/REPO`）。
  - `branch`（`string`，可选）：目标分支。
  - `sn`（`string`，可选）：显式指定目标开发机流水线 `SN`。
  - `sync`（`boolean`，可选）：为 `true` 时，执行前自动将本地工作区未提交修改增量同步到远端 `/workspace`（传 `--sync`）。
  - `auto_start`（`boolean`，可选）：为 `true` 时，若当前没有运行中的开发机则自动拉起一台并等待 SSH 就绪（传 `--auto-start`）。
  - `cwd`（`string`，可选）：本地 Git 仓库目录。
  - `host`（`string`，可选）：显式指定目标 CNB 域名。
- **行为与输出**：调用 `cnb ws exec [--repo ...] [--branch ...] [--sn ...] [--sync] [--auto-start] -- <command...>`，捕获远端 `stdout`/`stderr` 并透传远端退出码（非零退出码标记 `isError: true`，超 100 KiB 自动落盘截断）。关于云原生开发机的更多细节参见 [云原生开发机完整指南](./workspaces.md)。

#### 8) `cnb_ws_sync` — 增量同步本地代码到云端开发机

- **输入参数**：
  - `repo`（`string`，可选）：目标仓库（`OWNER/REPO`）。
  - `branch`（`string`，可选）：目标分支。
  - `sn`（`string`，可选）：显式指定目标开发机 `SN`。
  - `cwd`（`string`，可选）：本地代码仓库目录。
  - `host`（`string`，可选）：显式指定目标 CNB 域名。
- **行为与输出**：调用 `cnb ws sync [--repo ...] [--branch ...] [--sn ...]`，优先通过 `rsync` over SSH（自动遵循 `.gitignore` 并排除 `.git`），本机无 `rsync` 时自动降级为 `git ls-files | tar` 流式同步到远端 `/workspace`。

---

### 3.4 端到端 AI Agent 协同工作流实战

#### 工作流一：免终端操作完成首次设备码登录与 PR/Issue 管理

当你在 Claude Code 或 Cursor 中输入：*「帮我看看当前 CNB 仓库有哪些高优先级未关闭 Issue，并给 #12 回复进展」*，Agent 会依次发起如下 MCP 工具调用：

1. **检查登录态**：
   ```json
   { "name": "cnb_status", "arguments": { "cwd": "/Users/dev/my-repo" } }
   ```
2. **（若未登录）发起非阻塞设备码授权**：
   ```json
   { "name": "cnb_login", "arguments": { "cwd": "/Users/dev/my-repo" } }
   ```
   Agent 将返回的 `verification_url` 与 `user_code` 展示给你；你在浏览器点确认后，后台自动存好 `~/.cnb/token`，Agent 再调一次 `cnb_status` 即确认登录成功。
3. **查询并发表多行评论（无需转义）**：
   ```json
   {
     "name": "cnb_run",
     "arguments": {
       "cwd": "/Users/dev/my-repo",
       "args": ["issue", "list", "--state", "open", "--priority", "P0", "--json", "number,title,assignees"]
     }
   }
   ```
   ```json
   {
     "name": "cnb_run",
     "arguments": {
       "cwd": "/Users/dev/my-repo",
       "args": ["issue", "comment", "12", "--body", "已完成根因定位：\n- 修复了超时重试逻辑\n- 回归测试已通过"]
     }
   }
   ```

#### 工作流二：本地编辑代码 + Agent 借用云端开发机算力编译测试

当本机是轻薄本或缺乏 Linux/GPU 环境时，Agent 可以留在本地读写文件，把重型构建与测试直接卸载到云端开发机：

1. **查看可用云端开发机**：
   ```json
   { "name": "cnb_ws_list", "arguments": { "cwd": "/Users/dev/my-repo", "status": "running" } }
   ```
2. **一键增量同步本地未提交代码并在云端运行测试（若无运行中实例则自动开机）**：
   ```json
   {
     "name": "cnb_ws_exec",
     "arguments": {
       "cwd": "/Users/dev/my-repo",
       "sync": true,
       "auto_start": true,
       "command": ["cargo", "test", "--all-targets"]
     }
   }
   ```
3. **持续迭代验证**：Agent 在本地修改文件后，可单独调用 `cnb_ws_sync` 秒级同步增量文件，或继续调用 `cnb_ws_exec`（`sync: true`）在云端复跑单个失败用例，直至全部通过。

---

## 4. 相关文档

- [文档中心首页 (`docs/README.md`)](./README.md) — 核心概念速览、与官方 CLI 共存关系及常见问题排查
- [认证、凭据与配置管理 (`docs/auth-and-config.md`)](./auth-and-config.md) — OAuth2 登录、多域名 `~/.cnb/token`、令牌权限域与环境变量参考
- [云原生开发机与四层镜像复用 (`docs/workspaces.md`)](./workspaces.md) — 动态 CPU/ARM64/GPU 算力、四层镜像缓存、SSH/Exec/Sync/16 种 IDE 与端口预览
- [全量命令参考手册 (`docs/commands-reference.md`)](./commands-reference.md) — `status`、`repo`、`pr`/`co`、`issue`/`label`、`release`、`run`、`org`、`user`、`search`、`browse`、`api`、`completion` 详解
- [结构化输出、脚本与 CI/CD 自动化 (`docs/scripting-and-automation.md`)](./scripting-and-automation.md) — `--json`、`--jq`、`--template` 语法函数、退出码约定与流水线自动化范式
