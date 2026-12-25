# `cnb` 命令参考手册

[返回主文档](../README.md) · [文档中心](./README.md) · [认证与配置](./auth-and-config.md) · [云原生开发机](./workspaces.md) · [AI / NPC / MCP](./ai-npc-and-mcp.md) · [脚本与自动化](./scripting-and-automation.md)

---

本文档提供 `cnb` CLI 通用全局参数、仓库自动推断规则，以及日常研发高频命令组（`status`、`repo`、`pr`/`co`、`issue`/`label`、`release`、`run`、`org`、`user`、`search`、`browse`、`api`、`completion`）的完整子命令、参数表与实战示例。

> [!TIP]
> 专项领域命令请参阅对应深度指南：
> - 登录鉴权、多站点凭据、`git-credential` 与配置文件：`cnb auth` / `cnb config` → [认证与配置指南](./auth-and-config.md)
> - 云原生开发机生命周期、动态 CPU/GPU 规格、四层镜像复用、SSH/Exec/Sync/16 种 IDE/端口预览：`cnb workspace`（别名 `ws` / `cs` / `dev`）→ [云原生开发机与四层镜像复用](./workspaces.md)
> - AI 知识库问答、NPC 触发与观测、原生 stdio MCP Server：`cnb npc` / `cnb ai` / `cnb mcp` → [AI、NPC 与原生 MCP Server](./ai-npc-and-mcp.md)

---

## 目录

1. [全局参数与仓库自动推断](#1-全局参数与仓库自动推断)
2. [`cnb status` — 跨仓库工作台面板](#2-cnb-status--跨仓库工作台面板)
3. [`cnb repo` — 仓库、分支、标签、文件与保护规则](#3-cnb-repo--仓库分支标签文件与保护规则)
4. [`cnb pr` 与 `cnb co` — 合并请求全生命周期](#4-cnb-pr-与-cnb-co--合并请求全生命周期)
5. [`cnb issue` 与 `cnb label` — 议题与标签管理](#5-cnb-issue-与-cnb-label--议题与标签管理)
6. [`cnb release` — 版本发布与制品附件](#6-cnb-release--版本发布与制品附件)
7. [`cnb run` — 云原生构建流水线](#7-cnb-run--云原生构建流水线)
8. [`cnb org` — 组织、成员、制品库、配额与任务集](#8-cnb-org--组织成员制品库配额与任务集)
9. [`cnb user` — 用户信息、动态与密钥](#9-cnb-user--用户信息动态与密钥)
10. [`cnb search` — 仓库、NPC、趋势榜与知识库检索](#10-cnb-search--仓库npc趋势榜与知识库检索)
11. [`cnb browse` — 浏览器快速跳转](#11-cnb-browse--浏览器快速跳转)
12. [`cnb api` — 底层认证 OpenAPI 请求](#12-cnb-api--底层认证-openapi-请求)
13. [`cnb completion` — Shell 自动补全](#13-cnb-completion--shell-自动补全)

---

## 1. 全局参数与仓库自动推断

### 1.1 全局选项（所有命令及任意子命令层级均可用）

| 参数 | 环境变量 | 说明 |
| --- | --- | --- |
| `-R, --repo <OWNER/REPO>` | `CNB_REPO_SLUG` | 指定目标仓库。支持 `OWNER/REPO`（或多级组织路径）、`OWNER/REPO.git`，以及完整 HTTPS/HTTP URL（如 `https://cnb.cool/cnb/cnb-cli`） |
| `--host <HOST>` | `CNB_HOST` | 指定目标 CNB 实例域名（默认 `cnb.cool`，私有化部署可设为企业域名） |
| `--debug` | `CNB_DEBUG` | 在 `stderr` 打印 HTTP 请求方法、URL 及调试诊断信息 |
| `--no-color` | `NO_COLOR` / `CLICOLOR=0` | 禁用 ANSI 终端彩色输出 |
| `-h, --help` | — | 查看命令或子命令帮助（`-h` 简明摘要，`--help` 完整说明） |
| `-V, --version` | — | 打印 `cnb` 版本号 |

### 1.2 通用输出与分页选项（所有查询/读取类命令均支持）

| 参数 | 说明 |
| --- | --- |
| `--json [<FIELDS>]` | 输出结构化 JSON；可选逗号分隔字段列表（支持嵌套路径如 `author.username` 与排除前缀 `-body`） |
| `-q, --jq <EXPR>` | 使用内置纯 Rust `jaq` 引擎过滤 JSON（自动开启 JSON 模式，无需安装外部 `jq`） |
| `-t, --template <TEMPLATE>` | 使用 Go Template 语法渲染输出（支持 `autocolor`、`color`、`timeago`、`join`、`pluck`、`tablerow`） |
| `-L, --limit <N>` | 限制返回的最大记录条数 |
| `--paginate` | 自动翻页拉取全部记录（每页最多 100 条） |

> 完整的字段投影、`--jq` 语法与 Go 模板函数说明请参阅 [脚本、结构化输出与 CI/CD 自动化](./scripting-and-automation.md)。

### 1.3 目标仓库自动推断优先级

当命令需要目标仓库上下文时，`cnb` 按以下优先级由高到低解析（纯 Rust 直接读取 `.git/config`，无需派生 `git` 子进程）：

1. **命令行显式指定**：`-R / --repo <OWNER/REPO>`（或完整仓库 URL `https://cnb.cool/owner/repo`）。
2. **流水线环境变量**：`CNB_REPO_SLUG`（CNB 云原生构建与开发机环境自动注入）。
3. **当前 Git 仓库匹配 `--host` 的 Remote**：自当前工作目录向上查找 `.git/config`，优先选用域名与当前目标 `host`（如 `cnb.cool`）一致的 HTTPS/HTTP remote。
4. **`origin` 及其他 HTTPS Remote**：若未精确匹配域名，依次尝试 `origin` 及其他可解析的 HTTPS/HTTP remote。

> [!NOTE]
> CNB 平台 Git 代码托管仅支持 HTTPS 协议（不支持 Git over SSH，云原生开发机容器连接才使用 SSH）。若本地仓库仅配置了 `git@...` SSH remote，`cnb` 会给出明确提示引导添加 `https://cnb.cool/OWNER/REPO` 远程地址。

---

## 2. `cnb status` — 跨仓库工作台面板

并发请求 `GET /workspace/list?status=running` 与 `GET /user/issues`，在一个视图中汇总当前账号下**正在运行的云原生开发机**与**未关闭议题（Open Issues）**。

### 参数

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `--filter <FILTER>` | `all` | 议题关联关系过滤：`all`（指派给我 + 我创建的去重汇总）、`assigned`（仅指派给我）、`created`（仅我创建） |
| `-o, --org <ORG>` | — | 仅展示指定组织/拥有者下的开发机与议题 |
| `-e, --exclude <OWNER/REPO>` | — | 排除指定仓库（支持逗号分隔或重复传入 `-e a/b -e c/d`） |
| `-R, --repo <OWNER/REPO>` | — | 仅展示单个仓库下的运行中开发机与议题 |
| `-L, --limit <N>` / `--paginate` | `20` | 每个分区的最大展示条数或全量翻页 |
| `--json [<FIELDS>]` / `-q, --jq` / `-t, --template` | — | 结构化输出（顶层 JSON 字段为 `workspaces` 与 `issues`） |

### 示例

```bash
# 查看跨仓库工作台（运行中的开发机 + 与我相关的未关闭议题）
cnb status

# 仅查看 my-org 组织下指派给我的议题及运行中开发机，排除归档仓库
cnb status -o my-org --filter assigned -e my-org/legacy-repo

# 以 JSON + jq 提取所有运行中开发机的 SN 与仓库分支
cnb status -q '.workspaces[] | "\(.sn)\t\(.slug)\t\(.branch)"'
```

---

## 3. `cnb repo` — 仓库、分支、标签、文件与保护规则

管理仓库元数据、克隆/派生、分支与标签、提交对比、远端文件读取、成员与分支保护规则。

### 子命令一览

| 子命令 | 用法与核心参数 | 说明 |
| --- | --- | --- |
| `view` | `cnb repo view [REPO] [-w/--web]` | 查看仓库详情，或加 `-w` 在浏览器中打开（位置参数 `[REPO]` 支持 `OWNER/REPO` 或完整 URL） |
| `create` | `cnb repo create <NAME> [-d/--description <TEXT>] [--visibility public\|private\|internal] [--clone]` | 创建仓库（`<NAME>` 可为 `REPO` 或 `ORG/REPO`，默认 `private`） |
| `edit` | `cnb repo edit [-d/--description <TEXT>] [--site <URL>] [--license <LIC>] [--topics <A,B>]` | 修改仓库简介、主页、许可证或主题标签 |
| `delete` | `cnb repo delete [-y/--yes]` | 删除仓库（交互式确认，脚本中传 `-y` 跳过） |
| `list` | `cnb repo list [OWNER] [--search <KW>] [--filter-type <TYPE>] [--order-by <FIELD>] [--desc]` | 列出当前用户或指定用户/组织的仓库 |
| `clone` | `cnb repo clone [REPO] [DIR] [-- <GIT_ARGS>...]` | 通过 HTTPS 克隆仓库，`--` 后参数透传给 `git clone` |
| `fork` | `cnb repo fork [-R OWNER/REPO]` | 提示在网页端执行派生（CNB 暂未开放 Fork OpenAPI 接口，命令返回指引错误提示） |
| `branch` | `list [--query <Q>]` · `create <NAME> [-s/--start-point <REF>]` · `delete <BRANCH> [-y]` · `lock <BRANCH>` · `unlock <BRANCH>` | 管理远端分支及分支锁定状态 |
| `tag` | `list` · `create <NAME> [-t/--target <REF>] [-m/--message <MSG>]` · `delete <TAG> [-y]` | 管理远端 Git 标签（`create -t` 默认 `HEAD`） |
| `commits` | `cnb repo commits [REF] [--author <RE>] [--committer <RE>] [--since <TIME>] [--until <TIME>]` | 查询提交历史 |
| `compare` | `cnb repo compare <BASE> [HEAD]` | 对比两个分支/标签/提交（支持 `main...feat/x` 或 `<BASE> <HEAD>` 两种写法） |
| `contents` | `cnb repo contents [PATH] [-r/--ref <REF>]` | 查看远端文件内容或列出目录条目（支持 `--json` / `-q` / `-t` 输出元数据对象） |
| `raw` | `cnb repo raw <PATH> [-r/--ref <REF>] [--max-bytes <BYTES>]` | 直接打印远端文件的原始字节/文本内容 |
| `download` | `cnb repo download [REF] [--format tarball\|zip] [-o/--output <FILE>]` | 下载仓库源码归档包（默认 `tarball`） |
| `label` | `list` · `create` · `update`（别名 `edit`）· `delete` | 管理仓库标签（等同顶层快捷命令 `cnb label`） |
| `members` | `cnb repo members [--role <ROLE>] [--search <QUERY>]` | 列出仓库成员 |
| `protection` | `list` · `create <RULE> [--allow-pushes] [--allow-force-pushes] [--allow-deletions] [--required-pull-request-reviews] [--required-status-checks]` · `delete <ID> [-y]` | 管理分支保护规则 |
| `archive` / `unarchive` | `cnb repo archive` / `cnb repo unarchive` | 归档或取消归档仓库 |
| `transfer` | `cnb repo transfer <NEW_OWNER/NEW_NAME> [-y/--yes]` | 转移仓库归属 |
| `settings` | `cnb repo settings` | 查看仓库设置 |

### 示例

```bash
# 在组织 my-org 下创建私有仓库并立即浅克隆到本地
cnb repo create my-org/payment-service -d "支付核心服务" --visibility private --clone
cnb repo clone my-org/payment-service ./payment -- --depth=1

# 无需克隆仓库，直接读取远端 main 分支的 .cnb.yml
cnb repo raw .cnb.yml -R my-org/payment-service -r main

# 为 main 分支配置保护规则（要求 MR 评审与状态检查通过）
cnb repo protection create "main" \
  --required-pull-request-reviews \
  --required-status-checks

# 对比 main 与 release/v2 分支差异并导出提交 SHA
cnb repo compare main...release/v2 -q '.commits[].sha'
```

---

## 4. `cnb pr` 与 `cnb co` — 合并请求全生命周期

管理合并请求（Merge Request / Pull Request）的创建、评审、检查、差异查看、合并及本地检出。

> [!NOTE]
> 在 CNB 流水线环境中，绝大多数接收 `[NUMBER]` 的 `cnb pr` 子命令以及 `cnb co` 在省略编号时，会自动回退读取环境变量 `$CNB_PULL_REQUEST_IID`。

### 子命令一览

| 子命令 | 用法与核心参数 | 说明 |
| --- | --- | --- |
| `list` | `cnb pr list [--state open\|closed\|all] [--author <USERS>] [--assignee <USERS\|->] [--reviewer <USERS>] [--label <LABELS>] [--labels-operator <OP>] [--reviewers-operator <OP>] [--base <BRANCH>] [--order <FIELD>] [--updated-begin <YYYY-MM-DD>] [--updated-end <YYYY-MM-DD>]` | 筛选并列出合并请求（支持 `--state merged` 客户端精确过滤后再截断 `-L/--limit`） |
| `view` | `cnb pr view [NUMBER] [--body] [--web]` | 查看合并请求详情、`--body` 仅打印正文、或 `--web` 打印网页地址 |
| `create` | `cnb pr create [-T/--title <TITLE>] [-b/--body <BODY>] [--body-file <FILE>] [-H/--head <BRANCH>] [-B/--base <BRANCH>] [--head-repo <OWNER/REPO>] [--draft] [--add-label <NAME>] [--remove-label <NAME>] [--web]` | 创建合并请求（`-H` 默认当前本地 Git 分支，`--body-file -` 支持从标准输入读取） |
| `edit` | `cnb pr edit [NUMBER] [-T/--title <TITLE>] [-b/--body <BODY>] [--body-file <FILE>] [-B/--base <BRANCH>] [--draft] [--ready] [--add-label <NAME>] [--remove-label <NAME>]` | 编辑标题、正文、目标分支、草稿状态与标签 |
| `close` / `reopen` | `cnb pr close [NUMBER]` / `cnb pr reopen [NUMBER]` | 关闭或重新打开合并请求 |
| `ready` | `cnb pr ready [NUMBER]` | 将草稿（Draft / WIP）合并请求标记为可评审 |
| `merge` | `cnb pr merge [NUMBER] [--merge \| --squash \| --rebase] [--subject <TITLE>] [--body <BODY>] [--force] [--yes]` | 合并 MR（默认 `--merge`；仓库管理员可用 `--force` 强制合并） |
| `comment` / `comments` | `cnb pr comment [NUMBER] [-b/--body <BODY>] [--body-file <FILE>] [--web]` · `cnb pr comments [NUMBER]` | 发表评论（省略 `-b` 时可从管道 stdin 读取）或列出全部评论 |
| `review` / `reviews` | `cnb pr review [NUMBER] [--approve \| --request-changes \| --comment] [-b/--body <BODY>] [--body-file <FILE>]` · `cnb pr reviews [NUMBER]` | 提交代码评审意见或查看评审记录 |
| `checks` | `cnb pr checks [NUMBER] [--log-failed\|--logs] [--tail <N>]` | 查看合并请求关联的流水线/提交状态检查；传 `--log-failed` 自动提取失败检查的构建 `SN` 并拉取耗时表与失败 Stage 日志 |
| `diff` | `cnb pr diff [NUMBER] [--no-pager]` | 查看代码变更 Diff |
| `files` / `commits` | `cnb pr files [NUMBER]` · `cnb pr commits [NUMBER]` | 列出变更文件清单或包含的提交记录 |
| `labels` | `cnb pr labels [NUMBER] [--add <NAME>] [--remove <NAME>]` | 查看或增删 MR 标签（参数可重复传入） |
| `assignees` | `cnb pr assignees [NUMBER] [--add <USER>] [--remove <USER>]` | 查看或增删处理人 |
| `reviewers` | `cnb pr reviewers [NUMBER] [--add <USER>] [--remove <USER>]` | 查看或增删评审人 |
| `checkout`（或顶层 `cnb co`） | `cnb co [NUMBER] [-b/--branch <NAME>] [--force] [--remote <REMOTE>] [--merge-ref] [--dry-run]` | 将 MR 源分支（或 `--merge-ref` 预合并提交）检出到本地分支 |

### 示例

```bash
# 从当前特性分支创建合并请求并打上标签、指定评审人
cnb pr create -T "feat(ws): 支持增量同步与端口预览" -B main --add-label enhancement
cnb pr reviewers 42 --add alice --add bob

# 本地一键检出 #42 合并请求进行验证（cnb co 为 cnb pr checkout 的顶层快捷命令）
cnb co 42
cnb co 42 --merge-ref --dry-run

# 查看状态检查与 Diff，评审通过后使用 Squash 策略合并
cnb pr checks 42
cnb pr diff 42 --no-pager
cnb pr review 42 --approve -b "LGTM，测试已全部覆盖"
cnb pr merge 42 --squash --yes
```

---

## 5. `cnb issue` 与 `cnb label` — 议题与标签管理

### 5.1 `cnb issue` 子命令一览

| 子命令 | 用法与核心参数 | 说明 |
| --- | --- | --- |
| `list` | `cnb issue list [--state open\|closed] [--label <A,B>] [--labels-operator <OP>] [--author <USERS\|->] [--assignee <USERS\|->] [--search <KW>] [--priority <P>] [--order <FIELD>] [--updated-begin <DATE>] [--updated-end <DATE>] [--closed-begin <DATE>] [--closed-end <DATE>]` | 按状态、标签、负责人、优先级（`-2P`, `-1P`, `P0`..`P3`）、全文关键字与日期范围筛选议题 |
| `view` | `cnb issue view [NUMBER] [-w/--web]` | 查看议题详情（流水线中可回退 `$CNB_ISSUE_NUMBER`） |
| `create` | `cnb issue create [--title <TITLE>] [-b/--body <BODY>] [-F/--body-file <FILE>] [-a/--assignee <USER>] [-l/--label <LABEL>] [-p/--priority <P>] [--start-date <YYYY-MM-DD>] [--end-date <YYYY-MM-DD>] [--invisible] [--work-mode] [-w/--web]` | 创建议题（支持保密议题 `--invisible` 与工作项计数 `--work-mode`） |
| `edit` | `cnb issue edit [NUMBER] [--title <TITLE>] [-b/--body <BODY>] [-F/--body-file <FILE>] [--add-label <L>] [--remove-label <L>] [--add-assignee <U>] [--remove-assignee <U>] [-p/--priority <P>] [--start-date <DATE>] [--end-date <DATE>] [--invisible]` | 修改议题属性、标签与指派人 |
| `close` | `cnb issue close [NUMBER] [-r/--reason completed\|not_planned] [-c/--comment <BODY>]` | 关闭议题（默认原因 `completed`，可顺带附言 `-c`） |
| `reopen` | `cnb issue reopen [NUMBER] [-c/--comment <BODY>]` | 重新打开议题 |
| `comments` / `comment` | `cnb issue comments [NUMBER] [--sort created\|updated\|-created\|-updated]` · `cnb issue comment [NUMBER] [-b/--body <BODY>] [-F/--body-file <FILE>] [--editor]` | 查看议题评论列表或添加评论 |
| `labels` | `cnb issue labels [NUMBER] [-a/--add <LABEL>] [-r/--remove <LABEL>] [--set <LABEL>]` | 查看、增删或整体替换（`--set`）议题标签 |
| `assignees` | `cnb issue assignees [NUMBER] [-a/--add <USER>] [-r/--remove <USER>]` | 查看或增删议题负责人 |
| `status` | `cnb issue status [NUMBER]` | 查看议题的活动时间线记录 |

### 5.2 `cnb label`（等同 `cnb repo label`）

| 子命令 | 用法与核心参数 | 说明 |
| --- | --- | --- |
| `list` | `cnb label list [--keyword <KEYWORD>]` | 列出仓库标签 |
| `create` | `cnb label create <NAME> [--color <HEX>] [-d/--description <TEXT>]` | 创建标签（默认颜色 `ededed`，无需加 `#`） |
| `update`（别名 `edit`） | `cnb label update <NAME> [--new-name <NEW>] [--color <HEX>] [-d/--description <TEXT>]` | 重命名或修改标签颜色/描述 |
| `delete` | `cnb label delete <NAME> [-y/--yes]` | 删除标签 |

### 示例

```bash
# 创建高优标签并新建 P0 议题
cnb label create "urgent" --color ff3b30 -d "线上紧急缺陷"
cnb issue create --title "登录接口偶发 502" -p P0 -l urgent -a alice -F ./repro.md

# 关闭议题并留下修复说明
cnb issue close 108 -r completed -c "已在 PR #42 中修复并发布"
```

---

## 6. `cnb release` — 版本发布与制品附件

管理 Git 标签关联的版本发布（Release）及二进制附件上传、下载与过期清理。

### 子命令一览

| 子命令 | 用法与核心参数 | 说明 |
| --- | --- | --- |
| `list` | `cnb release list` | 列出仓库所有 Release |
| `view` | `cnb release view [RELEASE] [-w/--web]` | 查看指定 Tag 或 Release ID 详情（省略时默认最新 Release） |
| `latest` | `cnb release latest [-w/--web]` | 查看最新正式版 Release |
| `create` | `cnb release create <TAG> [--title <TITLE>] [-b/--body <BODY>] [-F/--body-file <FILE>] [--target <COMMITISH>] [--draft] [--prerelease] [--make-latest true\|false\|legacy] [--no-editor]` | 创建新 Release（若 `<TAG>` 不存在则基于 `--target` 自动创建） |
| `edit` | `cnb release edit <RELEASE> [--title <TITLE>] [-b/--body <BODY>] [-F/--body-file <FILE>] [--draft \| --no-draft] [--prerelease \| --no-prerelease] [--make-latest <VALUE>]` | 更新 Release 信息与状态 |
| `delete` | `cnb release delete <RELEASE> [--yes]` | 删除指定 Release |
| `upload` | `cnb release upload <RELEASE> <FILE> [--name <NAME>] [--overwrite] [--ttl <DAYS>]` | 上传附件到指定 Release（`--ttl` 为保留天数，`0` 表示永久保留，最大 `180` 天） |
| `download` | `cnb release download <TAG> [-p/--pattern <GLOB>] [-D/--dir <DIR>] [--yes]` | 按通配符（`*`、`?`）下载 Release 附件到指定目录 |
| `delete-asset` | `cnb release delete-asset <RELEASE> <ASSET> [--yes]` | 按附件名或 ID 删除 Release 附件 |

### 示例

```bash
# 创建 v0.2.0 Release 并上传多平台构建产物（同名覆盖）
cnb release create v0.2.0 --title "v0.2.0" -F ./CHANGELOG.md --make-latest true
cnb release upload v0.2.0 ./dist/cnb-aarch64-apple-darwin.tar.gz --overwrite
cnb release upload v0.2.0 ./dist/cnb-x86_64-unknown-linux-musl.tar.gz --overwrite

# 仅下载 macOS 归档附件到 ./bin 目录
cnb release download v0.2.0 -p "*apple-darwin*" -D ./bin --yes
```

---

## 7. `cnb run` — 云原生构建流水线

查询构建历史、实时跟踪阶段进度、拉取分阶段日志、触发/重跑流水线或停止运行中的任务。

> [!IMPORTANT]
> `cnb run` 的子命令为 `list`、`view`、`watch`、`logs`、`rerun`、`cancel`、`delete`（**没有 `start` 子命令**）。无论是**按构建号 `SN` 重跑历史构建**，还是**针对指定分支/Tag/Commit 发起一次新的 `api_trigger` 构建**，统一使用 **`cnb run rerun`**。在流水线内部执行时，`[SN]`、`--branch`、`--sha` 会自动感知 `CNB_BUILD_ID`、`CNB_BRANCH`、`CNB_COMMIT`。

### 子命令一览

| 子命令 | 用法与核心参数 | 说明 |
| --- | --- | --- |
| `list` | `cnb run list [--status pending\|success\|error\|cancel] [--event <EVENT>] [--branch <BRANCH>] [--target <REF>] [--sha <SHA>] [--user <USER>] [--user-id <ID>] [--created-after <YYYY-MM-DD>] [--created-before <YYYY-MM-DD>]` | 分页筛选构建历史 |
| `view` | `cnb run view [SN] [-w/--web] [--log] [--log-failed] [--tail <N>]` | 查看单次构建的整体状态与各 Pipeline / Stage 耗时与状态；可选附带全量或仅失败 Stage 日志（`SN` 也支持传入构建日志 URL） |
| `watch` | `cnb run watch [SN] [--interval <SECS>] [--timeout <SECS>] [--exit-status]` | 轮询跟踪构建直至结束（默认间隔 `5` 秒；加 `--exit-status` 时构建失败返回非零退出码） |
| `logs` | `cnb run logs [SN] [--pipeline <ID_OR_NAME>] [--stage <ID_OR_NAME>] [--failed\|--log-failed] [--tail <N>] [-f/--follow]` | 打印构建日志；传 `--failed` 跳过通过的 Stage 请求，Stage 内容为空时自动回退读取并 Base64 解码全量流水线日志 |
| `rerun` | `cnb run rerun [SN] [-b/--branch <BRANCH>] [--tag <TAG>] [--sha <SHA>] [-e/--event <EVENT>] [-T/--title <TITLE>] [--env <KEY=VALUE>] [--sync]` | 重跑指定 `SN`，或省略 `SN` 配合 `-b/--branch` 触发新构建（`-e` 默认为 `api_trigger`，须以 `api_trigger` 开头） |
| `cancel` | `cnb run cancel [SN]` | 停止正在运行的流水线构建 |
| `delete` | `cnb run delete [SN] [--yes]` | 删除指定构建号的日志记录 |

### 示例

```bash
# 查看 main 分支最近 10 次失败的构建
cnb run list --branch main --status error -L 10

# 触发 release 分支的自定义 api_trigger_deploy 事件并注入构建变量，随后实时盯盘
SN=$(cnb run rerun -b release -e api_trigger_deploy --env DEPLOY_ENV=staging -q '.sn')
cnb run watch "$SN" --exit-status

# 查看指定构建的某个阶段日志
cnb run logs "$SN" --stage "unit-test"
```

---

## 8. `cnb org` — 组织、成员、制品库、配额与任务集

全面管理 CNB 组织（Group）层级、成员角色、Docker/NPM/Maven/Cargo 等制品库、月度算力/存储配额及任务集（Missions）。

### 子命令一览

| 子命令 | 三级子命令与关键参数 | 说明 |
| --- | --- | --- |
| `list` | `cnb org list [--search <KW>] [--role <ROLE>] [--parent <GROUP>] [--access <0-40>]` | 列出所属组织或指定父组织下的子组织 |
| `view` | `cnb org view [GROUP]` | 查看组织详情 |
| `edit` | `cnb org edit [GROUP] [--remark <TEXT>] [--description <TEXT>] [--site <URL>] [--email <EMAIL>] [--domain <DOMAIN>] [--wechat-mp <MP>] [--readme-repo <REPO>]` | 更新组织展示信息与主页 README 仓库 |
| `delete` | `cnb org delete [GROUP] [-y/--yes]` | 删除组织 |
| `members` | `list [GROUP] [--search <S>] [--role <R>]` · `inherited [GROUP]` · `add <USER> [--group <G>] [-r/--role <R>] [--outside-collaborator]` · `update <USER> [--group <G>] [-r/--role <R>]` · `remove <USER> [--group <G>] [-y]` · `access [GROUP] [USER] [--union]` | 管理直接成员、继承成员与权限核查（角色：`Guest`, `Reporter`, `Developer`, `Master`, `Owner`） |
| `repos` | `cnb org repos list [GROUP] [--visibility private\|public\|secret] [--status active\|archived] [--flags KnowledgeBase,NPC,Skills] [--flags-match intersection\|union] [--scope all\|sub\|grand] [--order-by <F>] [--desc\|--asc] [--search <KW>]` | 列出组织及子组织下的仓库 |
| `sub-groups` | `cnb org sub-groups list [GROUP] [--search <KW>]` | 列出子组织 |
| `registries` | `cnb org registries list [GROUP] [--registry-type npm\|maven\|ohpm] [--visibility private\|public] [--scope all\|sub\|grand] [--search <KW>]` | 列出制品仓库源 |
| `packages` | `list [GROUP] [-T/--type <TYPE>] [--name <N>] [--ordering pull_count\|last_push_at\|name_ascend\|name_descend]` · `view <TYPE> <NAME> [--group <G>]` · `tags <TYPE> <NAME> [--group <G>] [--tag <T>]` · `delete <TYPE> <NAME> [--group <G>] [-y]` | 管理制品包与镜像标签（支持 `docker`, `helm`, `dockermodel`, `maven`, `npm`, `ohpm`, `pypi`, `nuget`, `composer`, `conan`, `cargo`, `all`） |
| `settings` | `view [GROUP]` · `edit [GROUP] [--group-protection 0\|1] [--hide-members 0\|1] [--hide-sub-groups 0\|1] [--show-private-repo-watermark 0\|1] [--npc-price-limit <N>] [--email-verification <SUFFIX>] [--values <FLAGS>]` | 查看或修改组织安全策略与 NPC 消费限额 |
| `quota` | `view [GROUP] [--month <YYYY-MM>]` · `repos [GROUP] [-T/--type <CHARGE_TYPE>]` | 查看组织月度资源配额与各仓库用量排行 |
| `missions` | `list [GROUP] [--visibility private\|public] [--scope all\|sub\|grand] [--search <KW>]` · `create [GROUP] --name <NAME> [-d/--description <TEXT>] [--visibility public\|private] [--add-repo <OWNER/REPO>]` | 查看或创建任务集（注：关联仓库使用 `--add-repo` 以避免与全局 `--repo` 冲突） |
| `stars` | `cnb org stars list [GROUP]` | 列出 Star 该组织的用户 |

### 示例

```bash
# 查看组织下的 Docker 镜像包与标签列表
cnb org packages list my-org -T docker
cnb org packages tags docker payment-service/dev-env --group my-org

# 查看组织当月算力与存储配额消耗
cnb org quota view my-org
cnb org quota repos my-org -T charge_type_ci

# 添加开发者成员并创建关联多个仓库的 Mission
cnb org members add charlie --group my-org/backend -r Developer
cnb org missions create my-org --name "Q4 性能优化" --visibility private \
  --add-repo my-org/api-gateway --add-repo my-org/payment-service
```

---

## 9. `cnb user` — 用户信息、动态与密钥

查看或更新当前登录用户（或任意指定用户）的资料、仓库、Star 列表、组织、贡献日历、邮箱与 GPG 公钥。

> [!TIP]
> 直接运行裸命令 **`cnb user`**（不带子命令）默认等价于 `cnb user view`，同样支持 `--json`、`-q/--jq` 与 `-t/--template`。

### 子命令一览

| 子命令 | 用法与核心参数 | 说明 |
| --- | --- | --- |
| *（无子命令）* / `view` | `cnb user` 或 `cnb user view [USERNAME]` | 查看用户公开资料（省略 `USERNAME` 时查看当前登录账号） |
| `whoami` | `cnb user whoami` | 仅打印当前登录账号的用户名（适合脚本 `$(cnb user whoami)`） |
| `repos` | `cnb user repos [USERNAME] [--search <TEXT>] [--role <ROLE>] [--order-by <FIELD>] [--desc]` | 列出用户拥有或参与的仓库 |
| `starred` | `cnb user starred [USERNAME] [--search <TEXT>] [--order-by <FIELD>] [--desc]` | 列出用户 Star 的仓库 |
| `followers` / `following` | `cnb user followers [USERNAME]` · `cnb user following [USERNAME]` | 列出粉丝或关注列表 |
| `groups` | `cnb user groups [USERNAME] [--search <TEXT>]` | 列出用户所属的组织 |
| `activities` | `cnb user activities [USERNAME] [--date <YYYY-MM-DD>]` | 查看用户指定日期（默认今天）的研发动态 |
| `calendar` | `cnb user calendar [USERNAME] [--year <YYYY>]` | 查看用户指定年份（默认今年）的贡献活跃度日历 |
| `emails` | `cnb user emails` | 列出当前账号绑定的邮箱地址 |
| `keys` | `cnb user keys [--keyword <TEXT>]` | 列出当前账号绑定的 GPG 公钥 |
| `edit` | `cnb user edit [--nickname <T>] [--bio <T>] [--company <T>] [--location <T>] [--address <T>] [--site <URL>] [--wechat-mp <T>] [--wechat-mp-qrcode <URL>]` | 更新当前登录用户的个人资料 |

### 示例

```bash
# 快速查看当前登录身份
cnb user
cnb user whoami

# 以 jq 查询当前用户的默认提交主邮箱
cnb user emails -q '.email'
```

---

## 10. `cnb search` — 仓库、NPC、趋势榜与知识库检索

### 子命令一览

| 子命令 | 用法与核心参数 | 说明 |
| --- | --- | --- |
| `repos` | `cnb search repos [KEY] [--flags KnowledgeBase,NPC,Skills] [--flags-match intersection\|union] [--order-by created_at\|last_updated_at\|stars\|forks] [--asc] [--top <1-100>]` | 搜索公开仓库（`--top` 默认 `10`） |
| `npc` | `cnb search npc [KEY] [--top <1-20>]` | 搜索公开或自定义 NPC 角色 |
| `trending` | `cnb search trending [daily\|weekly\|monthly\|annual] [-l/--language <LANG>] [--flags <FLAGS>] [--since <DATE>] [--top <N>]` | 查看趋势榜单 |
| `languages` | `cnb search languages [--rank-type daily\|weekly\|monthly\|annual] [--date <DATE>]` | 列出趋势榜支持的编程语言分类 |
| `kb` | `cnb search kb <QUERY> [-R OWNER/REPO] [--top-k <N>] [--score-threshold <SCORE>] [--metadata-filter <JSON>]` | 检索目标仓库的向量知识库（RAG 语义召回） |

### 示例

```bash
# 搜索带有 KnowledgeBase 特性的高星仓库
cnb search repos "rust" --flags KnowledgeBase --order-by stars --top 10

# 查看本周 Rust 语言趋势榜
cnb search trending weekly -l Rust

# 在仓库知识库中语义检索部署架构说明
cnb search kb "生产环境灰度发布流程" -R my-org/docs --top-k 5 --score-threshold 0.65
```

---

## 11. `cnb browse` — 浏览器快速跳转

无需手拼 URL，从终端一键打开仓库主页、指定分支目录树、提交详情、议题/合并请求列表或云原生开发机管理页。

> [!TIP]
> 直接执行裸命令 **`cnb browse`**（无需写 `open` 子命令）即可打开当前仓库首页；传入数字 **`cnb browse 42`** 会自动探测 `#42` 是合并请求还是议题并跳转到对应页面；加 **`-n / --no-browser`** 则仅打印目标 URL 而不唤起浏览器。

### 用法与参数

```text
cnb browse [OPTIONS] [NUMBER]
cnb browse open [OPTIONS] [NUMBER]
cnb browse pr [OPTIONS] [NUMBER]
cnb browse issue [OPTIONS] [NUMBER]
```

| 参数 | 说明 |
| --- | --- |
| `[NUMBER]` | 议题或合并请求编号（如 `42` 或 `#42`；在 `pr`/`issue` 子命令中可回退读取流水线环境变量） |
| `-b, --branch <BRANCH>` | 打开指定分支的代码树页面（`/-/tree/<branch>`） |
| `--commit <SHA>` | 打开指定提交页面（`/-/commit/<sha>`） |
| `--issues` | 打开议题列表页（`/-/issues`） |
| `--prs`（别名 `--pulls`） | 打开合并请求列表页（`/-/pulls`） |
| `--releases` | 打开版本发布页（`/-/releases`） |
| `--pipelines`（别名 `--actions`） | 打开构建流水线列表页（`/-/build/logs`） |
| `--workspaces` | 打开云原生开发机列表页（`/-/workspaces`） |
| `--settings` | 打开仓库设置页（`/-/settings`） |
| `-n, --no-browser` | 仅在终端输出生成的 URL，不打开浏览器 |

### 示例

```bash
# 打开当前仓库首页 / 云原生开发机列表页
cnb browse
cnb browse --workspaces

# 仅打印 feat/login 分支的网页地址（方便粘贴分享）
cnb browse -b feat/login -n

# 自动识别 #42 是 PR 还是 Issue 并在浏览器中打开
cnb browse 42
```

---

## 12. `cnb api` — 底层认证 OpenAPI 请求

当你需要调用尚未封装为专用子命令的 CNB OpenAPI 接口、读取纯文本或下载二进制附件，或在调试响应头与自定义请求载荷时，`cnb api` 会自动附带当前令牌并支持分页、字段投影、jq 过滤与模板渲染。

### 参数

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `<ENDPOINT>` | *必填* | API 路径（支持 `user`、`/user`、`OWNER/REPO/-/pulls`、`/{repo}/-/pulls`、仓库相对路径 `/-/imgs/...` 或完整 URL `https://api.cnb.cool/user`） |
| `-X, --method <METHOD>` | `GET` | HTTP 方法：`GET`、`POST`、`PUT`、`PATCH`、`DELETE`、`HEAD`（大小写均支持） |
| `-F, --field <KEY=VALUE>` | — | 添加**带类型推断**的 JSON 请求体字段（`123`、`true`、`["a"]`、`{"k":"v"}` 会自动解析为对应 JSON 类型，其余作为字符串） |
| `-f, --raw-field <KEY=VALUE>` | — | 添加**纯字符串** JSON 请求体字段（即使值为 `"123"` 或 `"true"` 也保持 JSON 字符串类型） |
| `-Q, --query <KEY=VALUE>` | — | 添加 URL Query 参数（可重复传入） |
| `-H, --header <KEY:VALUE>` | — | 添加自定义 HTTP 请求头（可重复传入） |
| `-i, --include` | `false` | 在响应体前打印 HTTP 状态行与响应头（`HTTP/1.1 200 OK` + Headers） |
| `--paginate` | `false` | 自动递增 `page=1..N`（`page_size=100`）拉取并合并所有分页数组 |
| `--limit <N>` | — | 分页拉取时截断保留的最大元素数 |
| `--sleep <SECONDS>` | `0` | 分页请求之间的等待秒数（避免触发限流） |
| `--json [<FIELDS>]` | — | 对返回的 JSON 对象或数组进行字段投影 |
| `-q, --jq <EXPR>` | — | 使用内置 jq 引擎过滤响应 JSON |
| `-t, --template <TEMPLATE>` | — | 使用 Go 模板格式化响应 JSON |
| `-o, --output <FILE>` | — | 将响应体写入指定文件（传 `-` 表示输出到标准输出）；未指定 JSON 转换时直接写入原始字节（支持文本与二进制附件） |
| `--silent` | `false` | 静默执行，不向标准输出打印响应体 |

### 示例

```bash
# 查看当前用户信息并打印响应状态行与 HTTP 头
cnb api user -i

# 带查询参数调用接口，并用 -q 提取字段
cnb api /workspace/list -Q status=running -q '.list[].sn'

# 直接读取仓库原始文本或下载 Issue/PR 二进制附件
cnb api /{repo}/-/git/raw/HEAD/README.md
cnb api /-/imgs/issues/1/uuid/arch.png -o ./arch.png

# 发送 POST 请求：-F 自动推断布尔/数字/数组类型，-f 强制保留字符串
cnb api -X POST /my-org/my-repo/-/issues \
  -f title="400" \
  -F priority='"P1"' \
  -F labels='["bug","api"]' \
  -q '.number'
```

---

## 13. `cnb completion` — Shell 自动补全

为你的交互式终端生成完整的子命令与参数自动补全脚本。

### 参数

```text
cnb completion [OPTIONS] <SHELL>
```

- `<SHELL>` 可选值（严格匹配）：**`bash`**、**`zsh`**、**`fish`**、**`power-shell`**、**`elvish`**
- `--descriptions`：在生成的补全脚本中包含命令描述信息（兼容 `gh` 习惯）

> [!IMPORTANT]
> PowerShell 的参数名称拼写为带连字符的 **`power-shell`**（即 `cnb completion power-shell`）。

### 各 Shell 配置方法

#### Zsh

```bash
mkdir -p ~/.zsh/completions
cnb completion zsh > ~/.zsh/completions/_cnb
# 确保 ~/.zshrc 中包含（置于 compinit 之前）：
# fpath=(~/.zsh/completions $fpath)
# autoload -Uz compinit && compinit
```

#### Bash

```bash
mkdir -p ~/.local/share/bash-completion/completions
cnb completion bash > ~/.local/share/bash-completion/completions/cnb
```

#### Fish

```bash
mkdir -p ~/.config/fish/completions
cnb completion fish > ~/.config/fish/completions/cnb.fish
```

#### PowerShell

```powershell
cnb completion power-shell | Out-String | Invoke-Expression
# 如需持久化，可将输出追加到 $PROFILE：
cnb completion power-shell >> $PROFILE
```

#### Elvish

```bash
mkdir -p ~/.config/elvish/lib
cnb completion elvish > ~/.config/elvish/lib/cnb.elv
# 在 ~/.config/elvish/rc.elv 中添加：use cnb
```

---

## 延伸阅读

- [认证、多域名凭据与配置指南](./auth-and-config.md)
- [云原生开发机与四层镜像复用深度指南](./workspaces.md)
- [AI 对话、NPC 调度与原生 MCP Server 指南](./ai-npc-and-mcp.md)
- [脚本、结构化输出与 CI/CD 自动化指南](./scripting-and-automation.md)
