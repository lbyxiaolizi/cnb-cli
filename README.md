# cnb-cli

简体中文 | [English](./README.en.md)

面向 [CNB（cnb.cool）](https://cnb.cool) 的 Rust 命令行工具，沿用 GitHub CLI（`gh`）的命令结构，覆盖代码仓库、合并请求、议题、版本发布、构建流水线、云原生开发机、AI/NPC 与内置 stdio MCP Server。仓库与分支默认从当前 Git 工作区自动推断。

```console
$ cd my-project
$ cnb auth login
$ cnb status
$ cnb pr list --state open -q '.[] | "#\(.number)\t\(.title)"'
$ cnb ws up --cpus 32 --gpu --cache-volume /root/.cargo:cow --ssh
$ cnb ws exec --sync -- cargo test --all-targets
```

## 与官方 `@cnbcool/cnb-cli` 的对比

| 维度 | `cnb-cli`（本项目） | 官方 `@cnbcool/cnb-cli` |
| --- | --- | --- |
| 运行时与分发 | 单一静态 Rust 二进制，不依赖 Node.js 或外部 `jq` | Node.js / npm 包（通过 `npm` 或 `npx` 安装运行） |
| 命令交互与 Agent 友好度 | `gh` 风格 20 个资源命令组（`repo`、`pr`/`co`、`issue`/`label`、`release`、`run`、`ws`、`npc`、`ai` 等），自动推断仓库与分支；非 TTY 环境直接返回错误，不阻塞等待输入（[`src/prompt.rs`](./src/prompt.rs)） | 基于 CNB OpenAPI / Swagger 定义生成，支持从本地 Git 远端推断仓库与站点 |
| 输出与 Token 效率 | 支持 `--json [FIELDS]`（含嵌套路径与 `-field` 排除，省略空字段）、内嵌纯 Rust `--jq`、Go `--template`；非 TTY 默认输出无边框 TSV 或紧凑单行 JSON（支持 `CNB_FORMAT=auto\|table\|tsv\|json` 与 `config.yml` `format`）；`cnb pr checks --log-failed` / `cnb run logs --failed` 跳过通过阶段并支持全量日志 Base64 回退；`cnb mcp` 对超大子进程输出执行 100 KiB 头尾截断 | 面向 OpenAPI 命令返回的标准输出 |
| 自动化安全与退出码 | 固定退出码映射（[`docs/scripting-and-automation.md`](./docs/scripting-and-automation.md#4-稳定退出码契约exit-codes)）；`cnb ws delete` 默认拒绝删除未恢复备份；`cnb git-credential` 仅对受信任域名返回令牌 | 平台标准 CLI / 凭据助手流程 |
| 云原生开发机与内置 MCP | 支持免改 `.cnb.yml` 动态指定 CPU/ARM64/GPU 与四层镜像缓存复用、托管 `~/.cnb/known_hosts` 的 `ssh`/`exec`/`sync`/`cp`、16 种桌面/Web IDE 唤起及 `.cnb.run` 端口预览；内置双帧（NDJSON / `Content-Length`）stdio `cnb mcp`，包含 `cnb_ws_list`、`cnb_ws_sync`、`cnb_ws_exec` | 通过 `npx -y @cnbcool/cnb-cli@latest mcp` 启动 Node.js stdio MCP Server |
| 凭据共存（`~/.cnb/token`） | 读写同一 `~/.cnb/token`（`{"auths": {"<host>": ...}}`，`client_id: "cnb_cli"`），同目录 `0600` 原子替换并保留其他站点条目，临期自动刷新 | 读写同一 `~/.cnb/token` 格式 |

## 安装

### Homebrew（macOS / Linux）

通过官方 Tap [`lbyxiaolizi/homebrew-lbyxiaolizi`](https://github.com/lbyxiaolizi/homebrew-lbyxiaolizi) 安装预编译二进制包，并自动部署 `bash`、`zsh`、`fish` 补全脚本：

```bash
# 直接安装（等价别名 lbyxiaolizi/lbyxiaolizi/cnb-cli 同样可用）
brew install lbyxiaolizi/lbyxiaolizi/cnb

# 或先添加 Tap 源再安装 / 升级
brew tap lbyxiaolizi/lbyxiaolizi && brew install cnb
brew upgrade cnb
```

Homebrew 7+ 若提示未信任 tap，先执行 `brew trust --tap lbyxiaolizi/lbyxiaolizi`。

### 预编译二进制包（5 大目标平台）

GitHub Releases 与 CNB Releases 同步发布以下 5 个目标平台的归档包、单文件 `.sha256` 及汇总 `SHA256SUMS.txt`（归档内含二进制与 5 种 Shell 补全脚本）：

| 平台 | Target Triple | 归档包 | 校验文件 |
| --- | --- | --- | --- |
| Linux (x86_64, 静态 musl) | `x86_64-unknown-linux-musl` | `cnb-<tag>-x86_64-unknown-linux-musl.tar.gz` | `.tar.gz.sha256` |
| Linux (ARM64, 静态 musl) | `aarch64-unknown-linux-musl` | `cnb-<tag>-aarch64-unknown-linux-musl.tar.gz` | `.tar.gz.sha256` |
| macOS (Apple Silicon) | `aarch64-apple-darwin` | `cnb-<tag>-aarch64-apple-darwin.tar.gz` | `.tar.gz.sha256` |
| macOS (Intel) | `x86_64-apple-darwin` | `cnb-<tag>-x86_64-apple-darwin.tar.gz` | `.tar.gz.sha256` |
| Windows (x86_64) | `x86_64-pc-windows-gnu` | `cnb-<tag>-x86_64-pc-windows-gnu.zip` | `.zip.sha256` |

```bash
TAG="<release-tag>"

# 方式 A：从 GitHub Releases 下载
gh release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*aarch64-apple-darwin*"

# 方式 B：从 CNB Releases 下载
cnb release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*aarch64-apple-darwin*"

# 校验 SHA-256 并安装（Linux 请用 sha256sum -c）
shasum -a 256 -c "cnb-${TAG}-aarch64-apple-darwin.tar.gz.sha256"
tar -xzf "cnb-${TAG}-aarch64-apple-darwin.tar.gz"
sudo install -m 0755 "cnb-${TAG}-aarch64-apple-darwin/cnb" /usr/local/bin/cnb
```

### Docker（`linux/amd64` & `linux/arm64`）

```bash
docker run --rm -e CNB_TOKEN="$CNB_TOKEN" \
  docker.cnb.cool/lbyxiaolizi/cnb-cli:latest status
```

### 从源码编译

需要 **stable Rust（1.91+，Edition 2024）**（见 [`rust-toolchain.toml`](./rust-toolchain.toml)）：

```bash
cargo install --path .
# 或仅构建优化后的 Release 二进制（target/release/cnb）
cargo build --release
```

## 快速开始

交互登录或通过环境变量鉴权，按需配置 Git HTTPS 凭据助手：

```bash
cnb auth login
cnb auth status

# CI 或无浏览器环境
export CNB_TOKEN="<access-token>"

# 配置 Git HTTPS 免密凭据助手
git config --global credential.https://cnb.cool.helper "!cnb git-credential"
git config --global credential.https://cnb.cool.useHttpPath true
```

在 MCP 客户端（Claude Code、CodeBuddy、Cursor、Antigravity、Claude Desktop）中接入内置 `cnb mcp`：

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

## 全部 20 个顶层命令速查

所有查询与读取命令均支持全局 `-R/--repo <OWNER/REPO>`、`--host <HOST>`、`--debug`、`--no-color`，以及结构化输出选项 `--json [<FIELDS>]`、`-q/--jq <EXPR>`、`-t/--template <TEMPLATE>`、`-L/--limit <N>`、`--paginate`：

| 命令 | 核心子命令与快捷用法 | 说明 |
| --- | --- | --- |
| `cnb auth` | `login`, `status`（默认）, `refresh`, `logout`, `token` | OAuth2 设备授权流登录、多域名凭据校验与令牌续期 |
| `cnb status` | `cnb status [-o ORG] [--filter all\|assigned\|created]` | 并发汇总跨仓库运行中的云原生开发机与未关闭议题 |
| `cnb workspace`（别名 `ws`, `cs`, `dev`） | `list`, `view`, `up`/`create`, `stop`, `rebuild`, `delete`, `logs`, `ssh`, `exec`, `sync`, `cp`, `open`, `code`, `ports`, `image`, `profile` | 云原生开发机生命周期、动态 CPU/ARM64/GPU 算力、四层镜像复用、SSH/热同步、16 种 IDE 与端口预览 |
| `cnb repo` | `view`, `list`, `create`, `edit`, `delete`, `clone`, `branch`, `tag`, `commits`, `compare`, `contents`, `raw`, `download`, `label`, `members`, `protection`, `archive`, `transfer`, `settings` | 仓库管理、远端分支/标签/文件读取与保护规则 |
| `cnb pr` | `list`, `view`, `create`, `edit`, `close`, `reopen`, `ready`, `merge`, `comment(s)`, `review(s)`, `checks [--log-failed]`, `diff`, `files`, `commits`, `labels`, `assignees`, `reviewers`, `checkout` | 合并请求全生命周期与失败 CI 阶段日志一键下钻 |
| `cnb co` | `cnb co [NUMBER] [--merge-ref] [--dry-run]` | 将合并请求检出到本地分支（`cnb pr checkout` 顶层快捷命令） |
| `cnb issue` | `list`, `view`, `create`, `edit`, `close`, `reopen`, `comment(s)`, `labels`, `assignees`, `status` | 议题筛选、创建、编辑、流转与评论 |
| `cnb label` | `list`, `create`, `update`/`edit`, `delete` | 仓库标签管理（`cnb repo label` 顶层快捷命令） |
| `cnb release` | `list`, `view`, `latest`, `create`, `edit`, `delete`, `upload`, `download`, `delete-asset` | 版本发布与制品附件上传/通配符下载 |
| `cnb run` | `list`, `view [--log\|--log-failed]`, `watch`, `logs [--failed] [--tail N]`, `rerun`, `cancel`, `delete` | 构建流水线查询、盯盘、触发/重跑与失败阶段日志提取 |
| `cnb npc` | `run <@NPC> -p "..." [--work-mode] [--watch]`, `prs`, `commits`, `actions`, `search` | 触发云端 AI NPC 数字员工并审计其 PR / 提交 / 唤起记录 |
| `cnb ai` | `chat [PROMPT] [--kb]`, `audit [SN]` | 仓库向量知识库 RAG 对话与流水线 AI Token/积分账单审计 |
| `cnb mcp` | `cnb mcp [--cwd DIR]` | 零 Node 依赖原生 Rust stdio MCP Server（双帧协议 + 8 个工具） |
| `cnb org` | `list`, `view`, `edit`, `delete`, `members`, `repos`, `sub-groups`, `registries`, `packages`, `settings`, `quota`, `missions`, `stars` | 组织层级、成员权限、Docker/NPM/Cargo 制品库、配额与任务集 |
| `cnb user` | `view`（默认）, `whoami`, `repos`, `starred`, `followers`, `following`, `groups`, `activities`, `calendar`, `emails`, `keys`, `edit` | 用户资料、动态、贡献日历、邮箱与 GPG 公钥 |
| `cnb search` | `repos`, `npc`, `trending`, `languages`, `kb` | 公开仓库、NPC 角色、趋势榜单与仓库知识库语义检索 |
| `cnb browse` | `cnb browse [NUMBER] [-b BRANCH] [--workspaces] [-n]` | 在浏览器打开（或 `-n` 仅打印）仓库、分支、PR/Issue、流水线或开发机页面 |
| `cnb api` | `cnb api <ENDPOINT> [-X METHOD] [-F k=v] [-Q k=v] [-q EXPR] [-o FILE] [-i]` | 发送任意认证 OpenAPI 请求（支持 JSON 过滤、分页与二进制附件下载） |
| `cnb config` | `list`（默认）, `get`, `set`, `unset`, `path` | 管理 `~/.cnb/config.yml` 配置项（`host`, `editor`, `pager`, `format`, `no_color`） |
| `cnb completion` | `cnb completion <bash\|zsh\|fish\|power-shell\|elvish>` | 生成交互式 Shell 自动补全脚本 |

> 另内置隐藏命令 `cnb git-credential`（`get`/`store`/`erase`），专为 Git HTTPS 免密与受信任域名白名单校验设计。

## 稳定退出码（Exit Codes）

| 退出码 | 含义 |
| --- | --- |
| `0` | 执行成功 |
| `1` | 通用运行时错误（网络超时、本地文件 I/O、响应 JSON 解码失败） |
| `2` | 命令参数或用法错误（非法标志、非 TTY 缺少必填参数、未恢复开发机备份保护拦截） |
| `4` | 认证与信任错误（未登录、刷新令牌失效、未信任域名或开发机 SSH 指纹不匹配） |
| `8` | 平台 OpenAPI 业务错误（HTTP 4xx / 5xx） |
| `130` | 用户取消或中断操作（Ctrl-C / 交互确认拒绝） |
| 远端透传码 | `cnb ws exec` / `cnb ws ssh` 按 1:1 原样透传远端容器内进程的退出码 |

## 文档

详细命令、参数、配置项与自动化配方位于 [`./docs/`](./docs/README.md)：

- [文档中心（`docs/README.md`）](./docs/README.md) — 阅读路线、CNB 概念对照与 FAQ
- [认证与配置（`docs/auth-and-config.md`）](./docs/auth-and-config.md) — OAuth2 设备流、`~/.cnb/token`、`cnb git-credential`、`config.yml` 与 18 个环境变量
- [云原生开发机（`docs/workspaces.md`）](./docs/workspaces.md) — 动态算力、四层镜像复用、SSH/Exec/Sync/CP、16 种 IDE 唤起与端口预览
- [命令参考手册（`docs/commands-reference.md`）](./docs/commands-reference.md) — 全局参数与各资源命令详解
- [AI、NPC 与 MCP（`docs/ai-npc-and-mcp.md`）](./docs/ai-npc-and-mcp.md) — `cnb npc`、`cnb ai` 与 `cnb mcp` 契约
- [脚本与自动化（`docs/scripting-and-automation.md`）](./docs/scripting-and-automation.md) — `--json`、`--jq`、`--template`、分页与退出码

## 注意事项

- **凭据共享**：与 `@cnbcool/cnb-cli` 共用 `~/.cnb/token`，任意一端登录后两端均可直接使用。
- **Git 与 SSH**：CNB 代码仓库 Git 远端仅支持 HTTPS（配合 `cnb git-credential`）；云原生开发机使用独立 OpenSSH 端口，主机指纹托管在 `~/.cnb/known_hosts`。
- **退出码**：稳定退出码定义见上表与 [`docs/scripting-and-automation.md`](./docs/scripting-and-automation.md#4-稳定退出码契约exit-codes)（实现位于 [`src/error.rs`](./src/error.rs)）。
- **源码构建工具链**：支持直接使用 stable Rust（`1.91+`）构建，无需 nightly 工具链。

## 作者与仓库

作者：[lbyxiaolizi](https://cnb.cool/lbyxiaolizi/cnb-cli)（镜像仓库：[GitHub](https://github.com/lbyxiaolizi/cnb-cli)）

## 许可协议

[MIT](./LICENSE)
