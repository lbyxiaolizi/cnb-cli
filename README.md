# cnb-cli

简体中文 | [English](./README.en.md)

面向 [CNB（cnb.cool）](https://cnb.cool) 的 Rust 命令行工具，沿用 GitHub CLI（`gh`）的命令结构，覆盖代码仓库、合并请求、议题、版本发布、构建流水线、云原生开发机、AI/NPC 与内置 stdio MCP Server。仓库与分支默认从当前 Git 工作区推断。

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
| 命令交互与 Agent 友好度 | `gh` 风格资源分组（`repo`、`pr`/`co`、`issue`/`label`、`release`、`run`、`ws`、`npc`、`ai`），自动推断仓库与分支；非 TTY 环境直接返回错误，不阻塞等待输入（[`src/prompt.rs`](./src/prompt.rs)） | 基于 CNB OpenAPI / Swagger 定义生成，支持从本地 Git 远端推断仓库与站点 |
| 输出与 Token 效率 | 支持 `--json [FIELDS]`（含嵌套路径与 `-field` 排除，省略空字段）、内嵌纯 Rust `--jq`、Go `--template`；非 TTY 默认输出 TSV 或紧凑单行 JSON（支持 `CNB_FORMAT=json` 与 `config.yml` `format`）；`cnb pr checks --log-failed` / `cnb run logs --failed` 跳过通过阶段并支持全量日志 Base64 回退；`cnb mcp` 对超大子进程输出执行 100 KiB 头尾截断 | 面向 OpenAPI 命令返回的标准输出 |
| 自动化安全与退出码 | 固定退出码映射（[`docs/scripting-and-automation.md`](./docs/scripting-and-automation.md#4-稳定退出码契约exit-codes)）；`cnb ws delete` 默认拒绝删除未恢复备份；`cnb git-credential` 仅对受信任域名返回令牌 | 平台标准 CLI / 凭据助手流程 |
| 云原生开发机与内置 MCP | 支持免改 `.cnb.yml` 动态指定 CPU/ARM64/GPU 与镜像缓存复用、托管 `~/.cnb/known_hosts` 的 `ssh`/`exec`/`sync`/`cp`、桌面与 Web IDE 唤起及端口预览；内置双帧（NDJSON / `Content-Length`）stdio `cnb mcp`，包含 `cnb_ws_list`、`cnb_ws_sync`、`cnb_ws_exec` | 通过 `npx -y @cnbcool/cnb-cli@latest mcp` 启动 Node.js stdio MCP Server |
| 凭据共存（`~/.cnb/token`） | 读写同一 `~/.cnb/token`（`{"auths": {"<host>": ...}}`，`client_id: "cnb_cli"`），同目录 `0600` 原子替换并保留其他站点条目，临期自动刷新 | 读写同一 `~/.cnb/token` 格式 |

## 安装

### Homebrew（macOS / Linux）

```bash
brew install lbyxiaolizi/lbyxiaolizi/cnb
```

Homebrew 7+ 若提示未信任 tap，先执行 `brew trust --tap lbyxiaolizi/lbyxiaolizi`。

### 预编译二进制包

GitHub Releases 与 CNB Releases 提供 Linux（`musl` x86_64/ARM64）、macOS（Apple Silicon/Intel）和 Windows（x86_64）归档包与 `.sha256` 校验文件：

```bash
TAG="<release-tag>"
gh release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*aarch64-apple-darwin*"
shasum -a 256 -c "cnb-${TAG}-aarch64-apple-darwin.tar.gz.sha256"
tar -xzf "cnb-${TAG}-aarch64-apple-darwin.tar.gz"
sudo install -m 0755 "cnb-${TAG}-aarch64-apple-darwin/cnb" /usr/local/bin/cnb
```

### Docker

```bash
docker run --rm -e CNB_TOKEN="$CNB_TOKEN" \
  docker.cnb.cool/lbyxiaolizi/cnb-cli:latest status
```

### 从源码编译

需要 nightly Rust（见 [`rust-toolchain.toml`](./rust-toolchain.toml)）：

```bash
cargo install --path .
# 或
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

在 MCP 客户端中接入内置 `cnb mcp`：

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

## 文档

详细命令、参数、配置项与自动化配方位于 [`./docs/`](./docs/README.md)：

- [文档中心（`docs/README.md`）](./docs/README.md) — 阅读路线、CNB 概念对照与 FAQ
- [认证与配置（`docs/auth-and-config.md`）](./docs/auth-and-config.md) — OAuth2 设备流、`~/.cnb/token`、`cnb git-credential`、`config.yml` 与环境变量
- [云原生开发机（`docs/workspaces.md`）](./docs/workspaces.md) — 动态算力、四层镜像复用、SSH/Exec/Sync/CP、IDE 唤起与端口预览
- [命令参考手册（`docs/commands-reference.md`）](./docs/commands-reference.md) — 全局参数与各资源命令详解
- [AI、NPC 与 MCP（`docs/ai-npc-and-mcp.md`）](./docs/ai-npc-and-mcp.md) — `cnb npc`、`cnb ai` 与 `cnb mcp` 契约
- [脚本与自动化（`docs/scripting-and-automation.md`）](./docs/scripting-and-automation.md) — `--json`、`--jq`、`--template`、分页与退出码

## 注意事项

- **凭据共享**：与 `@cnbcool/cnb-cli` 共用 `~/.cnb/token`，任意一端登录后两端均可直接使用。
- **Git 与 SSH**：CNB 代码仓库 Git 远端仅支持 HTTPS（配合 `cnb git-credential`）；云原生开发机使用独立 OpenSSH 端口，主机指纹托管在 `~/.cnb/known_hosts`。
- **退出码**：稳定退出码定义见 [`docs/scripting-and-automation.md`](./docs/scripting-and-automation.md#4-稳定退出码契约exit-codes)（实现位于 [`src/error.rs`](./src/error.rs)）。
- **源码构建工具链**：构建需要 nightly Rust。

## 作者与仓库

作者：[lbyxiaolizi](https://cnb.cool/lbyxiaolizi/cnb-cli)（镜像仓库：[GitHub](https://github.com/lbyxiaolizi/cnb-cli)）

## 许可协议

[MIT](./LICENSE)
