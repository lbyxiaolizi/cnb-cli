# cnb-cli

简体中文 | [English](./README.en.md)

面向 [CNB 云原生构建平台](https://cnb.cool)（`cnb.cool`）的高性能命令行工具，采用 **Rust**（Edition 2024）编写，全面对齐 GitHub CLI（`gh`）操作直觉，并深度集成 **云原生开发机（Cloud-Native Workspace）动态算力调度**、**四层 Docker 镜像复用体系**、**NPC / AI 知识库 RAG 工作流** 以及 **零 Node 依赖原生 stdio MCP Server**。

无需离开终端，即可完成代码仓库、合并请求（PR）、议题（Issue）、版本发布（Release）、构建流水线（Pipeline）、云端 CPU/ARM64/GPU 开发环境、组织制品库与 AI 智能体的全链路协同。`cnb` 会自动从当前 Git 工作区推断目标仓库与活跃分支，绝大多数命令无需额外传参。

```console
$ cd my-project
$ cnb status
$ cnb pr list --state open -q '.[] | "#\(.number)\t\(.title)"'
$ cnb ws up --cpus 32 --gpu --cache-volume /root/.cargo:cow --ssh
$ cnb ws exec --sync -- cargo test --all-targets
$ cnb ai chat "梳理当前仓库的鉴权与配置架构" --kb
```

---

## 文档目录（Documentation）

完整中文专题手册位于 [`./docs/`](./docs/README.md) 目录：

| 文档 | 核心内容 |
| --- | --- |
| [文档中心首页（`docs/README.md`）](./docs/README.md) | 学习路径导览、CNB 核心概念对照表、与官方 `@cnbcool/cnb-cli` 凭据共存说明、高频故障排查 FAQ |
| [认证、凭据安全与配置管理（`docs/auth-and-config.md`）](./docs/auth-and-config.md) | OAuth2 设备授权流、多域名 `~/.cnb/token` 兼容、`cnb git-credential` 域名白名单防泄露、`config.yml`、全量环境变量与私有化部署配置 |
| [云原生开发机与四层镜像复用（`docs/workspaces.md`）](./docs/workspaces.md) | 开发机生命周期、免改 `.cnb.yml` 动态 CPU/ARM64/GPU 算力、四层 Docker 镜像复用、SSH/Exec/热同步 Sync/CP、16 种 IDE 唤起与端口转发/公网预览 |
| [核心命令全量参考手册（`docs/commands-reference.md`）](./docs/commands-reference.md) | 全局参数与仓库推断优先级，以及 `status`、`repo`、`pr`/`co`、`issue`/`label`、`release`、`run`、`org`、`user`、`search`、`browse`、`api`、`completion` 详解 |
| [AI 助手、NPC 智能体与原生 MCP Server（`docs/ai-npc-and-mcp.md`）](./docs/ai-npc-and-mcp.md) | `cnb npc` 任务触发与可观测性、`cnb ai` 知识库 RAG 对话与构建 Token 审计、零 Node 原生 8 工具 `cnb mcp` 接入 Claude Code / CodeBuddy / Cursor / Antigravity |
| [脚本化输出、模板与 CI/CD 自动化（`docs/scripting-and-automation.md`）](./docs/scripting-and-automation.md) | `--json` 字段裁剪、内置纯 Rust `--jq` 引擎、Go `--template` 模板函数、分页策略、稳定退出码与 `.cnb.yml` 自动化实战配方 |

---

## 核心特性与设计定位

* **`gh` 级肌肉记忆体验**：资源分组（`repo`、`pr`、`issue`、`release`、`run`、`org`、`user`）与顶层快捷别名（`cnb co`、`cnb label`、`cnb ws`/`cs`/`dev`、`cnb status`）和 `gh` 保持一致；裸命令如 `cnb auth`、`cnb user`、`cnb browse`、`cnb config` 均具备符合直觉的默认行为。
* **免改 `.cnb.yml` 的弹性云端算力**：一行命令按需拉起最高 **64 核 128 GiB**（`amd64`）、**16 核 ARM64** 或 **GPU / L40 GPU** 云端开发机；支持本地编辑代码 + `cnb ws exec --sync` 借用云端重算力编译测试。
* **四层 Docker 镜像与缓存复用**：自动继承仓库 `.cnb.yml` / `.ide/Dockerfile` / `.devcontainer` 与锁文件哈希缓存、制品库 `@repo` / `@org/pkg` 免密简写、云端预构建固化（`cnb ws image build`）以及跨仓库算力预设（`cnb ws profile`）。
* **与官方 `@cnbcool/cnb-cli` 无缝共存**：原生读写 `~/.cnb/token` 的多站点 `{"auths": {"cnb.cool": {...}}}` 结构（`0600` 原子落盘），一次登录两端共享，自动提前续期过期令牌。
* **单一静态二进制，零外部运行时依赖**：内置纯 Rust `jq` 引擎（`jaq`）、Go 模板渲染器、纯 Rust `.git/config` 与 `.git/HEAD` 解析器，以及同时支持 **NDJSON** 与 **`Content-Length`** 双帧协议的原生 Rust MCP Server。

---

## 安装与构建

### 1. Homebrew（`macOS` / `Linux`）

通过官方 Tap 软件源 [`lbyxiaolizi/homebrew-lbyxiaolizi`](https://github.com/lbyxiaolizi/homebrew-lbyxiaolizi) 一键安装预编译二进制包，并自动部署 `bash`、`zsh`、`fish` 补全脚本（支持 `macOS` Apple Silicon / Intel 与 `Linux` x86_64 / ARM64）：

```bash
# 直接安装（也可使用等价别名 lbyxiaolizi/lbyxiaolizi/cnb-cli）
brew install lbyxiaolizi/lbyxiaolizi/cnb

# 或先添加 Tap 源再安装
brew tap lbyxiaolizi/lbyxiaolizi && brew install cnb

# 升级至最新正式版 / 从最新 main 分支源码构建
brew update && brew upgrade cnb
brew install --HEAD lbyxiaolizi/lbyxiaolizi/cnb
```

> **提示（Homebrew 7+）**：若终端提示 `Refusing to load formula ... from untrusted tap lbyxiaolizi/lbyxiaolizi`，请先执行 `brew trust --tap lbyxiaolizi/lbyxiaolizi` 信任该 Tap 源后再安装。

### 2. 下载预编译二进制包（Prebuilt Releases）

GitHub Releases 与 CNB Releases 每次发版均自动产出预编译二进制包与 SHA-256 校验文件（包内附带 `cnb`/`cnb.exe`、`LICENSE`、中英文档及 `completions/` 五种 Shell 补全脚本；GitHub Releases 额外汇总 `SHA256SUMS.txt`）：

| 平台与架构 | Target 标识 | 归档格式 | 发布渠道 |
| --- | --- | --- | --- |
| Linux x86_64（静态 `musl`） | `x86_64-unknown-linux-musl` | `.tar.gz` + `.sha256` | GitHub Releases & CNB Releases |
| Linux ARM64（静态 `musl`） | `aarch64-unknown-linux-musl` | `.tar.gz` + `.sha256` | GitHub Releases & CNB Releases |
| macOS Apple Silicon（M 系列） | `aarch64-apple-darwin` | `.tar.gz` + `.sha256` | GitHub Releases & CNB Releases |
| macOS Intel（x86_64） | `x86_64-apple-darwin` | `.tar.gz` + `.sha256` | GitHub Releases & CNB Releases |
| Windows x86_64（MSVC / GNU） | `x86_64-pc-windows-msvc`（GitHub）<br>`x86_64-pc-windows-gnu`（CNB） | `.zip` + `.sha256` | GitHub Releases & CNB Releases |

```bash
TAG="v0.1.0"

# 方式 A：从 GitHub Releases 下载（全部 5 个平台 + 汇总 SHA256SUMS.txt）
gh release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*aarch64-apple-darwin*"
shasum -a 256 -c "cnb-${TAG}-aarch64-apple-darwin.tar.gz.sha256"
tar -xzf "cnb-${TAG}-aarch64-apple-darwin.tar.gz"
sudo install -m 0755 "cnb-${TAG}-aarch64-apple-darwin/cnb" /usr/local/bin/cnb

# 方式 B：从 CNB Releases 下载（同样覆盖 Linux / macOS / Windows 全部 5 个平台）
cnb release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*x86_64-unknown-linux-musl*"
sha256sum -c "cnb-${TAG}-x86_64-unknown-linux-musl.tar.gz.sha256"
tar -xzf "cnb-${TAG}-x86_64-unknown-linux-musl.tar.gz"
sudo install -m 0755 "cnb-${TAG}-x86_64-unknown-linux-musl/cnb" /usr/local/bin/cnb
cnb --version
```

### 3. 多架构 Docker 容器镜像（`linux/amd64` & `linux/arm64`）

镜像内置静态 `cnb` 二进制以及 `git`、`openssh-client`、`rsync`、`ca-certificates`，适合在容器化流水线中开箱即用：

```bash
docker run --rm -e CNB_TOKEN="$CNB_TOKEN" \
  docker.cnb.cool/lbyxiaolizi/cnb-cli:latest status
```

### 4. 从源码编译

环境要求：**Rust 1.85+**（Rust Edition 2024）。

```bash
# 从源码编译并安装到 ~/.cargo/bin/cnb
cargo install --path .

# 或仅编译经 LTO + strip 优化的 Release 二进制（产物位于 target/release/cnb）
cargo build --release
```

---

## 5 分钟快速上手

### 1. 登录与状态校验

```bash
# 启动 OAuth2 设备授权流（终端交互环境自动拉起浏览器授权）
cnb auth login

# 在线核验当前账号、Token 来源、剩余有效期及云原生开发机所需权限域（Scopes）
cnb auth status
```

在 CI 流水线、远程跳板机或无浏览器环境中，可直接注入环境变量或通过标准输入写入凭据：

```bash
# 方式 A：通过环境变量临时生效（优先级最高）
export CNB_TOKEN="<你的个人访问令牌>"
cnb status

# 方式 B：从标准输入持久化写入 ~/.cnb/token
echo "<你的个人访问令牌>" | cnb auth login --with-token
```

### 2. 配置 Git HTTPS 免密凭据助手

CNB 代码仓库的 Git 远端仅支持 **HTTPS** 协议（固定用户名 `cnb`，密码为访问令牌；注：云原生开发机则支持完整 OpenSSH 连接）。注册内置凭据助手后即可直接 `git clone / pull / push`：

```bash
git config --global credential.https://cnb.cool.helper "!cnb git-credential"
git config --global credential.https://cnb.cool.useHttpPath true
```

> **安全保证**：`cnb git-credential` 内置严格的目标域名白名单校验，仅向 `cnb.cool`、`config.yml` 配置域名或已在 `~/.cnb/token` 登录的受信任 CNB 实例返回令牌，绝不向第三方 Git 托管站点泄露 `CNB_TOKEN`。详见 [认证、凭据安全与配置管理](./docs/auth-and-config.md)。

---

## 全部 20 个顶层命令总览

所有命令均支持全局参数 `-R / --repo <OWNER/REPO | URL>`、`--host <HOST>`（环境变量 `CNB_HOST`）、`--debug`、`--no-color`。

| 命令 | 别名 | 核心子命令 | 功能说明与专题文档 |
| --- | --- | --- | --- |
| `cnb auth` | — | `login`, `logout`, `status`, `refresh`, `token` | 账号鉴权、令牌续期与权限核验（裸 `cnb auth` 等同 `status`）→ [认证与配置](./docs/auth-and-config.md) |
| `cnb status` | — | — | 跨仓库工作台：并发汇总运行中的云端开发机与未关闭 Issue → [命令参考](./docs/commands-reference.md) |
| `cnb workspace` | `ws`, `cs`, `dev`, `codespace` | `list` (`ls`), `view` (`info`), `create` (`up`/`start`), `stop`, `rebuild`, `delete` (`rm`/`remove`), `logs`, `ssh`, `exec` (`run`), `cp`, `sync`, `open`, `code`, `ports`, `image`, `profile` | 云原生开发机全生命周期、动态算力、四层镜像复用与远程协同 → [云原生开发机指南](./docs/workspaces.md) |
| `cnb repo` | — | `view`, `create`, `edit`, `delete`, `list`, `clone`, `fork`, `branch`, `tag`, `commits`, `compare`, `contents`, `raw`, `download`, `label`, `members`, `protection`, `archive`, `unarchive`, `transfer`, `settings` | 代码仓库、分支/标签/提交、在线文件读取与保护分支管理 → [命令参考](./docs/commands-reference.md) |
| `cnb pr` | — | `list`, `view`, `create`, `edit`, `close`, `reopen`, `ready`, `merge`, `comments`, `comment`, `review`, `reviews`, `checks`, `diff`, `files`, `commits`, `labels`, `assignees`, `reviewers`, `checkout` | 合并请求（Merge Request / Pull Request）创建、评审、检查与合并 → [命令参考](./docs/commands-reference.md) |
| `cnb co` | — | — | `cnb pr checkout` 的顶层快捷命令，一键拉取并切换到 PR 分支 → [命令参考](./docs/commands-reference.md) |
| `cnb issue` | — | `list`, `view`, `create`, `edit`, `close`, `reopen`, `comments`, `comment`, `labels`, `assignees`, `status` | 议题创建、优先级/标签/指派人流转与活动时间线 → [命令参考](./docs/commands-reference.md) |
| `cnb label` | — | `list`, `create`, `update` (`edit`), `delete` | `cnb repo label` 的顶层快捷命令，管理仓库标签与颜色 → [命令参考](./docs/commands-reference.md) |
| `cnb release` | — | `list`, `view`, `create`, `edit`, `delete`, `latest`, `download`, `upload`, `delete-asset` | 版本发布与二进制附件（Assets）上传/下载 → [命令参考](./docs/commands-reference.md) |
| `cnb run` | — | `list`, `view`, `watch`, `logs`, `rerun`, `cancel`, `delete` | 云原生构建流水线查询、实时盯屏、阶段日志与重跑/取消 → [命令参考](./docs/commands-reference.md) |
| `cnb npc` | — | `run` (`start`/`trigger`), `prs`, `commits`, `actions`, `search` | 触发 CNB AI NPC 数字员工（`api@npc`）并追踪其 PR/提交/调用记录 → [AI、NPC 与 MCP](./docs/ai-npc-and-mcp.md) |
| `cnb ai` | — | `chat` (`ask`), `audit` (`usage`) | 结合仓库知识库 RAG（`--kb`）的 AI 对话，以及构建流水线 AI Token 用量审计 → [AI、NPC 与 MCP](./docs/ai-npc-and-mcp.md) |
| `cnb mcp` | — | — | 零 Node 依赖原生 Rust stdio MCP Server（提供 8 个平台与云算力工具）→ [AI、NPC 与 MCP](./docs/ai-npc-and-mcp.md) |
| `cnb org` | — | `list`, `view`, `edit`, `delete`, `members`, `repos`, `sub-groups`, `registries`, `packages`, `settings`, `quota`, `missions`, `stars` | 组织/子组织、成员权限、Docker/制品库、配额与任务集（Mission）管理 → [命令参考](./docs/commands-reference.md) |
| `cnb user` | — | `view`, `whoami`, `repos`, `starred`, `followers`, `following`, `groups`, `activities`, `calendar`, `emails`, `keys`, `edit` | 用户资料、动态、贡献日历、邮箱与 GPG 公钥（裸 `cnb user` 等同 `view`）→ [命令参考](./docs/commands-reference.md) |
| `cnb search` | — | `repos`, `npc`, `trending`, `languages`, `kb` | 搜索公开仓库、热门趋势榜、NPC 角色与仓库知识库 → [命令参考](./docs/commands-reference.md) |
| `cnb browse` | — | `open`, `pr`, `issue` | 在浏览器快速打开仓库首页、`--prs`、`--issues`、`--pipelines`、`--workspaces` 或 `#42` → [命令参考](./docs/commands-reference.md) |
| `cnb api` | — | — | 面向任意 CNB OpenAPI 端点的底层鉴权 HTTP 客户端 → [命令参考](./docs/commands-reference.md) |
| `cnb config` | — | `get`, `set`, `list`, `unset`, `path` | 读写 `~/.cnb/config.yml` 配置项（裸 `cnb config` 等同 `list`）→ [认证与配置](./docs/auth-and-config.md) |
| `cnb completion` | — | `bash`, `zsh`, `fish`, `power-shell`, `elvish` | 生成各主流 Shell 的自动补全脚本 → [命令参考](./docs/commands-reference.md) |

---

## 高频核心工作流速览

### 1. 云原生开发机与四层 Docker 镜像复用（`cnb ws`）

无需手动改动仓库中的 `.cnb.yml`，即可动态指定 CPU 核数、架构、GPU 与缓存策略拉起云端开发环境（详见 [云原生开发机指南](./docs/workspaces.md)）：

```bash
# 查看运行中或历史云端开发机
cnb ws list
cnb ws list --status running --json

# 标准启动（复用仓库既有 .cnb.yml）并等待容器就绪
cnb ws up --wait

# 动态算力覆盖（自动生成内联 .cnb.yml，不污染本地 Git 工作区）
cnb ws up --cpus 32 --arch amd64 --keep-alive 4h --wait
cnb ws up --cpus 16 --arch arm64 --dind --env RUST_LOG=debug
cnb ws up --gpu          # 标准 GPU 节点（cnb:arch:amd64:gpu，16c / 48GB 显存）
cnb ws up --gpu-l40      # L40 GPU 节点（cnb:arch:amd64:gpu:L40）

# 仅预览生成的内联 .cnb.yml 而不实际触发构建（支持离线执行）
cnb ws up --cpus 32 --gpu --cache-volume /root/.cargo:cow --dry-run
```

**四层 Docker 镜像复用加速体系**：

1. **第 1 层 —— 自动继承与内容寻址缓存**：动态拉起算力时自动探测并继承仓库 `.cnb.yml`（`vscode.docker`）、`.ide/Dockerfile`、`.devcontainer/devcontainer.json` 及语言锁文件（`--cache-by Cargo.lock` 触发 `docker.build` 哈希缓存），搭配 `--cache-volume /root/.cargo:cow`（OverlayFS 写时复制节点缓存卷）。
2. **第 2 层 —— 制品库镜像发现与跨仓免密简写（`cnb ws image list`）**：支持 `@repo[:tag]`（展开为 `docker.cnb.cool/<owner>/<repo>/dev-env:<tag>`）与 `@org/pkg[:tag]`（展开为 `docker.cnb.cool/<org>/<pkg>:<tag>`），利用平台自动注入的拉取凭据免 `docker login`。
3. **第 3 层 —— 云端预构建固化（`cnb ws image build`）**：通过云端流水线将 `.ide/Dockerfile` 预构建并推送至制品库（`--mode push`）或写入 `docker:cache`（`--mode cache`），让团队后续开发机秒级启动。
4. **第 4 层 —— 跨仓库算力与镜像预设（`cnb ws profile`）**：将常用“镜像 + CPU/GPU + CoW 缓存卷 + 保活时长”保存至 `~/.cnb/config.yml`，随时通过 `-P <profile>` 一键复用：

```bash
cnb ws image list
cnb ws image build --tag latest --wait
cnb ws profile save rust-heavy --cpus 32 --image @repo:latest \
  --cache-volume /root/.cargo:cow --keep-alive 4h
cnb ws up -P rust-heavy --ssh
```

### 2. SSH 直连、远程执行、增量热同步、16 种 IDE 唤起与端口预览

`cnb ws` 将 CNB 官方 SSH 主机指纹（`SHA256:fnWZvpqd+VAIRJxaZdV1KVMFfDgcCjYrP2VSWQ68T/E`）独立托管在 `~/.cnb/known_hosts` 中，彻底避免容器重建或动态端口切换导致 `~/.ssh/known_hosts` 冲突报错：

```bash
# 交互式 SSH 登录，或生成可写入 ~/.ssh/config 的 OpenSSH Host 配置段
cnb ws ssh --auto-start
cnb ws ssh --config >> ~/.ssh/config

# 本地改代码 -> 增量热同步至 /workspace -> 云端执行重负载构建测试（透传远端退出码）
cnb ws sync
cnb ws exec --auto-start --sync -- cargo test --all-targets
cnb ws exec -P rust-heavy --auto-start --sync --stop-after -- cargo bench

# 双向文件传输（remote: 相对路径默认解析至 /workspace 下）
cnb ws cp ./local.env remote:.env
cnb ws cp -r remote:target/criterion ./criterion-report

# 一键唤起 16 种桌面或网页 IDE（web, vscode, vscode-insiders, cursor, windsurf,
# windsurf-next, zed, antigravity, codebuddy, codebuddycn, codebuddyweb, trae,
# trae-cn, qoder, jetbrains, jump）
cnb ws code
cnb ws code --web
cnb ws open --ide cursor
cnb ws open --ide antigravity
cnb ws open --ide jetbrains --jetbrains-ide rustrover

# SSH 本地端口转发（-L）或生成/打开 .cnb.run 公网业务预览链接
cnb ws ports forward 3000 8080:8000
cnb ws ports preview 3000 --open
```

### 3. 工作台、AI NPC 数字员工、RAG 对话与原生 MCP Server

详见 [AI 助手、NPC 智能体与原生 MCP Server](./docs/ai-npc-and-mcp.md)：

```bash
# 并发汇总运行中的云端开发机与你相关的未关闭 Issue
cnb status

# 触发云端 NPC 角色执行编码修复任务（--work-mode 开启写权限推送分支/提 PR，--watch 实时跟踪阶段日志）
cnb npc run @CodeBuddy -p "修复解析器在空输入下的边界条件并补充单测" --work-mode --watch
cnb npc prs
cnb npc actions

# 检索仓库知识库（--kb）注入上下文后发起 AI 问答，或审计某次流水线的 AI Token 消耗明细
cnb ai chat "OAuth2 令牌刷新与多域名存储是如何实现的？" --kb
cnb ai audit cnb-1qa-1i3f5ecau
```

在 Claude Code、CodeBuddy、Cursor、Antigravity 或 Claude Desktop 中接入零 Node 依赖的原生 `cnb mcp`：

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

内置 8 个 MCP 工具：`cnb_status`、`cnb_login`（非阻塞返回授权链接并后台轮询落盘）、`cnb_logout`、`cnb_run`、`cnb_guide`、`cnb_ws_list`、`cnb_ws_sync`、`cnb_ws_exec`，让本地 AI Agent 直接将本地改动热同步至 CNB 云端容器并执行编译测试。

### 4. 结构化输出：`--json`、内置 `--jq` 与 Go `--template`

所有查询与列表命令统一支持 `--json [<FIELDS>]`、`-q / --jq <EXPR>`（内置纯 Rust `jq` 引擎，无需系统安装 `jq`）、`-t / --template <TEMPLATE>`、`-L / --limit <N>` 与 `--paginate`（详见 [脚本化输出与 CI/CD 自动化](./docs/scripting-and-automation.md)）：

```bash
# 按字段裁剪并执行 jq 表达式（字符串自动无引号输出，与 gh --jq / jq -r 一致）
cnb pr list --json number,title,author -q '.[] | "#\(.number) \(.title) (@\(.author.username))"'

# Go 模板渲染（支持 {{"\n"}} 字面量转义、{{- -}} 空白裁剪、autocolor/color/timeago/pluck/join/tablerow）
cnb pr list --json number,title,state \
  --template '{{range .}}{{tablerow .number .title (autocolor .state)}}{{end}}'

# 底层 OpenAPI 请求：注意 cnb api 中 -q 为 --query 查询参数，jq 过滤使用长选项 --jq
cnb api user --jq '.username'
cnb api -i repos/OWNER/REPO/-/pulls -q state=open
```

---

## 配置文件、环境变量与退出码

### 状态文件布局

```text
~/.cnb/config.yml     # 全局设置与 cnb ws profile 算力/镜像预设（0600 原子写入）
~/.cnb/token          # 多域名 OAuth2 凭据（`{"auths": {"cnb.cool": ...}}`，与 @cnbcool/cnb-cli 共享）
~/.cnb/known_hosts    # CNB 云原生开发机专用 SSH 主机密钥库
```

### 常用配置项（`cnb config`）

| 配置键 | 默认值 | 说明 |
| --- | --- | --- |
| `host` | `cnb.cool` | 默认目标 CNB 实例域名 |
| `browser` | 自动探测 | `cnb auth login` 与 `cnb browse` 调用的浏览器程序 |
| `git_protocol` | `https` | Git 传输协议（CNB Git 远端仅支持 `https`） |
| `editor` | `$EDITOR` / `$VISUAL` | 编辑 Issue / PR 正文时调用的文本编辑器 |
| `pager` | 自动 | 长文本分页器（设为空或 `cat` 禁用分页） |
| `no_color` | `false` | 是否禁用 ANSI 彩色输出 |
| `profiles` | `{}` | `cnb ws profile` 保存的云原生开发机算力与镜像预设表 |

### 核心环境变量

| 环境变量 | 作用说明 |
| --- | --- |
| `CNB_TOKEN` | 显式访问令牌，优先级高于本地凭据文件（推荐 CI 使用） |
| `CNB_TOKEN_FOR_CODEBUDDY` | 云端托管开发环境自动注入的次级环境变量令牌 |
| `CNB_HOST` | 覆盖 `config.yml` 中的目标 CNB 实例域名 |
| `CNB_API_ENDPOINT` | 显式指定完整 API 基地址（如 `https://api.cnb.cool`） |
| `CNB_REPO_SLUG` | 仓库路径 `OWNER/REPO`（CNB 流水线自动注入） |
| `CNB_BUILD_ID`、`CNB_BRANCH`、`CNB_COMMIT` | 当前流水线构建号（`SN`）、分支名与提交 SHA（流水线自动注入） |
| `CNB_PULL_REQUEST_IID`、`CNB_ISSUE_NUMBER` | 触发当前构建的 PR / Issue 编号（流水线自动注入） |
| `CNB_CONFIG_DIR` | 覆盖默认的 `~/.cnb` 配置与凭据目录 |
| `CNB_DEBUG` | API 报错时在标准错误输出附带请求 URL 诊断信息 |
| `NO_COLOR`、`CLICOLOR` | 控制终端彩色输出（`NO_COLOR` 非空或 `CLICOLOR=0` 关闭颜色） |

### 稳定退出码（Exit Codes）

| 退出码 | 含义 |
| --- | --- |
| `0` | 执行成功 |
| `1` | 通用运行错误（网络、I/O、解码异常等） |
| `2` | 命令用法或参数校验错误（Usage Error） |
| `4` | 认证或权限凭据错误（未登录、令牌过期且无法刷新、未信任域名） |
| `8` | 远端 OpenAPI 业务拒绝（4xx / 5xx API 错误） |
| `130` | 用户主动中断或取消操作（Ctrl-C / 交互确认拒绝） |

---

## Shell 自动补全

支持 `bash`、`zsh`、`fish`、`power-shell`、`elvish` 五种 Shell（注意 PowerShell 参数拼写为 `power-shell`）：

```bash
cnb completion zsh > "${fpath[1]}/_cnb"
cnb completion bash > /etc/bash_completion.d/cnb
cnb completion fish > ~/.config/fish/completions/cnb.fish
cnb completion power-shell > cnb.ps1
cnb completion elvish > ~/.config/elvish/lib/cnb.elv
```

---

## 本地开发、构建、测试与自动化发版（CI / Release）

### 本地构建与验证

```bash
cargo build                                # 编译 Debug 二进制（target/debug/cnb）
cargo build --release                      # 编译优化后的 Release 二进制（LTO + strip）
cargo test --all-targets                   # 运行全量单元测试 + 本地 Mock HTTP/OAuth/MCP 端到端集成测试
cargo clippy --all-targets -- -D warnings  # 零警告 Clippy 静态检查
cargo fmt --all -- --check                 # 代码格式一致性检查
```

### 持续集成与一键多架构发版流水线

仓库同时配置了 GitHub Actions（`.github/workflows/ci.yml` + `.github/workflows/release.yml`，全部基于原生 Node 24 Actions，零 Node 20 弃用告警）与 CNB 云原生流水线（`.cnb.yml` + `.cnb/web_trigger.yml` + `scripts/package-release.sh`）：

* **日常 CI 与打包预演**：
  * `main` 推送与所有 PR 在 GitHub Actions（Linux / macOS / Windows 矩阵）与 CNB 流水线上同步执行 `rustfmt`、`clippy -D warnings` 与全量单测/E2E 测试。
  * **GitHub 5 平台打包预演**：执行 `gh workflow run release.yml -R lbyxiaolizi/cnb-cli -f dry_run=true`（原生 `macos-latest` / `windows-latest` / Linux 构建，不创建 GitHub Release）。
  * **CNB 5 平台打包预演**：任意分支在 CNB Web 界面点击 **「全平台打包预演 (Dry-Run)」**（`web_trigger_package_check`，包含基于 `cargo-zigbuild` 的 macOS 双架构交叉编译与 MinGW Windows 打包校验）。
* **GitHub Releases 自动化发版（覆盖全部 5 个目标平台 + `SHA256SUMS.txt`）**：
  1. **推送 Git 版本标签至 GitHub**：
     ```bash
     git tag v0.1.0 && git push github v0.1.0
     ```
  2. **通过 GitHub Actions `workflow_dispatch` 手动触发**：
     ```bash
     gh workflow run release.yml -R lbyxiaolizi/cnb-cli -f tag=v0.1.0 -f prerelease=false
     ```
* **CNB Releases 与多架构 Docker 自动化发版**（协同 `amd64` + `arm64:v8` 原生构建节点与 `cargo-zigbuild` 产出全部 5 个目标平台共 10 个附件，并通过 `cnbcool/manifest` 推送多架构 Docker 镜像 `docker.cnb.cool/lbyxiaolizi/cnb-cli:<tag>` 及 `:latest`）：
  1. **推送 Git 版本标签至 CNB**：
     ```bash
     git tag v0.1.0 && git push origin v0.1.0
     ```
  2. **CNB Web 界面按钮发版**：在 `main` 分支页面点击 **「发布新版本 (Release)」**（`web_trigger_release`），填写 `RELEASE_TAG`（如 `v0.1.0`）并选择是否为预发布版本。
  3. **通过 `cnb` 命令行 API 远程触发发版**：
     ```bash
     cnb run rerun -R lbyxiaolizi/cnb-cli -b main \
       -e api_trigger_release \
       --env RELEASE_TAG=v0.1.0 \
       --env PRE_RELEASE=false \
       --env MAKE_LATEST=true
     ```

## 开源许可

[MIT](./LICENSE)
