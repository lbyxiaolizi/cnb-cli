# `cnb-cli` 中文文档中心

[返回项目中文首页（`README.md`）](../README.md) | [English README (`README.en.md`)](../README.en.md)

欢迎查阅 `cnb-cli` 官方风格技术文档。`cnb-cli`（二进制命令名 `cnb`）是一款面向 [CNB 云原生构建平台](https://cnb.cool) 的 Rust 原生命令行工具，兼具 GitHub CLI（`gh`）的一致交互体验与 CNB 平台独有的云原生开发机调度、四层 Docker 镜像复用、AI NPC 协同及零 Node 原生 MCP Server 能力。

---

## 1. 文档全景导航

全套文档由 **项目首页 + 6 篇深度专题指南** 组成：

| 文档路径 | 适用读者 | 核心内容摘要 |
| --- | --- | --- |
| [项目总览（`../README.md`）](../README.md) | 所有用户 | 安装方式、5 分钟快速上手、20 个顶层命令速查表与高频示例 |
| **本文档（`./README.md`）** | 所有用户 | 阅读路线图、CNB 平台核心概念对照、与官方 `@cnbcool/cnb-cli` 共存机制、常见故障排查 FAQ |
| [认证、凭据安全与配置管理（`./auth-and-config.md`）](./auth-and-config.md) | 初次使用者、企业/私有化运维 | `cnb auth` 全子命令、三级 Token 优先级、`~/.cnb/token` 多域名结构、`cnb git-credential` 域名白名单安全模型、`config.yml` 与 16 个环境变量 |
| [云原生开发机与四层镜像复用（`./workspaces.md`）](./workspaces.md) | 日常研发、重算力/GPU 用户 | `cnb workspace`（`ws`/`cs`/`dev`）生命周期、免改 `.cnb.yml` 动态 64 核/ARM64/L40 GPU 算力、四层 Docker 镜像复用、SSH/Exec/Sync/CP、16 种 IDE 唤起与端口转发/预览 |
| [核心命令全量参考手册（`./commands-reference.md`）](./commands-reference.md) | 日常研发、仓库管理员 | 全局选项与仓库自动推断，以及 `status`、`repo`、`pr`/`co`、`issue`/`label`、`release`、`run`、`org`、`user`、`search`、`browse`、`api`、`completion` 的精确参数与实战命令 |
| [AI 助手、NPC 智能体与原生 MCP Server（`./ai-npc-and-mcp.md`）](./ai-npc-and-mcp.md) | AI 辅助编程用户、Agent 开发者 | `cnb npc` 数字员工触发与观测、`cnb ai` 知识库 RAG 对话与流水线 Token 审计、零 Node 原生 `cnb mcp` 8 工具协议与主流 AI IDE 配置 |
| [脚本化输出、模板与 CI/CD 自动化（`./scripting-and-automation.md`）](./scripting-and-automation.md) | DevOps 工程师、流水线编写者 | `--json` 字段投影、内置纯 Rust `--jq` 引擎、Go `--template` 语法与扩展函数、分页控制、退出码规范与 `.cnb.yml` 自动化配方 |

### 按场景推荐阅读路线

* **路线 A：新用户 10 分钟跑通日常 Git + PR 研发流**
  1. 阅读 [认证、凭据安全与配置管理](./auth-and-config.md) 完成 `cnb auth login` 与 `cnb git-credential` 配置；
  2. 阅读 [核心命令全量参考手册](./commands-reference.md) 中的 `cnb status`、`cnb repo`、`cnb pr` / `cnb co`、`cnb issue` 与 `cnb run` 章节。
* **路线 B：本地轻薄本编辑 + 云端 64 核 / GPU 容器秒级编译与调试**
  1. 用 `cnb auth status` 确认令牌具备云原生开发机权限域（详见 [认证与配置](./auth-and-config.md)）；
  2. 精读 [云原生开发机与四层镜像复用](./workspaces.md)，配置 `cnb ws profile` 并掌握 `cnb ws up`、`cnb ws sync`、`cnb ws exec` 与 `cnb ws open`。
* **路线 C：让本地 Claude Code / CodeBuddy / Cursor / Antigravity 接管 CNB 与云端算力**
  1. 直接阅读 [AI 助手、NPC 智能体与原生 MCP Server](./ai-npc-and-mcp.md) 中的 `cnb mcp` 章节，将 `{"command": "cnb", "args": ["mcp"]}` 写入客户端配置；
  2. 结合 `cnb_ws_sync` 与 `cnb_ws_exec` 工具实现本地 AI Agent 借用云端容器跑测试。
* **路线 D：编写 Shell 批处理脚本或 `.cnb.yml` 流水线步骤**
  1. 阅读 [脚本化输出、模板与 CI/CD 自动化](./scripting-and-automation.md) 掌握 `--json`、`--jq`、`--template` 与稳定退出码；
  2. 需要调用尚未封装的平台新接口时，结合 [核心命令参考手册](./commands-reference.md) 中的 `cnb api`。

---

## 2. CNB 平台核心概念速查（面向 `gh` 迁移用户）

如果你熟悉 GitHub 与 `gh`，理解以下 6 个 CNB 平台核心概念能让你零摩擦上手：

| 概念 / 标识符 | 在 CNB 与 `cnb-cli` 中的含义 |
| --- | --- |
| **`OWNER/REPO`（仓库路径 Slug）** | 仓库唯一路径（支持多级子组织路径，如 `acme/team/service`）。CNB 的 HTTPS Git 地址无需强制携带 `.git` 后缀（`https://cnb.cool/owner/repo` 与 `https://cnb.cool/owner/repo.git` 均合法）。全局 `-R / --repo` 同时支持传入 `OWNER/REPO` 或完整 `https://...` URL。 |
| **`/-/pulls/{n}`（合并请求 PR）** | CNB Web 界面称作“合并请求”，底层 OpenAPI 与 URL 路径统一为 `/{repo}/-/pulls/{number}`（Issue 为 `/-/issues/{number}`）。`cnb-cli` 沿用开发者最顺手的 `cnb pr` 与 `cnb co` 命令名。注意：CNB OpenAPI 返回的 `number` 字段在 JSON 中为**字符串类型**（如 `"42"` 而非整数 `42`）。 |
| **`SN`（构建 / 开发机流水号）** | 每次流水线构建或云原生开发机实例的全局唯一序列号（形如 `cnb-1qa-1i3f5ecau`）。在流水线容器内部由平台自动注入环境变量 `CNB_BUILD_ID`；`cnb run view/watch/logs`、`cnb ws view/ssh/logs/stop`、`cnb ai audit` 均以 `SN` 定位实例。 |
| **`services: [vscode]`（云原生开发机服务）** | CNB 云原生开发机本质上是声明了 `services: [vscode]` 的长生命周期构建流水线容器。平台会自动为其分配 SSH 接入端点、WebIDE 地址、15+ 桌面 IDE 协议链接及 `.cnb.run` 业务端口代理。`cnb ws up` 在使用 `--cpus` / `--gpu` / `--image` 等动态参数时，会自动在内存中生成合法的 `services: [vscode]` 内联 `.cnb.yml` 触发启动，无需修改代码库文件。 |
| **`/workspace`（远端标准工作目录）** | 云原生开发机容器内代码仓库检出的默认根目录。`cnb ws ssh` 默认进入该目录，`cnb ws exec` 默认在此执行命令，`cnb ws sync` 默认将本地工作区增量同步至此，`cnb ws cp` 中形如 `remote:foo/bar` 的相对路径也会自动解析为 `/workspace/foo/bar`。 |
| **`api@npc`（AI NPC 触发事件）** | CNB 平台原生的仓库数字员工调度机制。`cnb npc run @CodeBuddy -p "..."` 通过 `POST /{repo}/-/npc/start` 触发 `api@npc` 流水线：默认以**只读分析模式**运行；显式传入 `-w / --work-mode`（且调用者具备仓库 Developer 及以上权限与 `repo-npc-start:rw` 令牌权限）时，NPC 可向仓库推送分支并创建合并请求。 |

---

## 3. 与官方 `@cnbcool/cnb-cli` 的关系与共存机制

CNB 官方提供了基于 Node.js 分发的 [`@cnbcool/cnb-cli`](https://www.npmjs.com/package/@cnbcool/cnb-cli)。本项目 `cnb-cli` 在设计上与其**100% 兼容凭据存储、互补增强能力**：

| 维度 | 本项目 `cnb-cli`（Rust） | 官方 `@cnbcool/cnb-cli`（Node.js） |
| --- | --- | --- |
| **运行时与分发** | 单一原生静态编译二进制，零 Node.js / Python / 外部 `jq` 依赖，毫秒级冷启动 | 依赖 Node.js 与 npm 生态 |
| **CLI 交互范式** | 全面对齐 GitHub CLI（`gh`）：20 个资源命令组、`--json`/`--jq`/`--template` 统一输出引擎、TTY 交互选择器 | 面向平台基础操作与官方插件脚本 |
| **云原生开发机深度支持** | 原生覆盖动态 CPU/ARM64/GPU 拉起、四层 Docker 镜像复用、Profile 预设、托管 `known_hosts` 的 `ssh`/`exec`/`sync`/`cp`、16 种 IDE 唤起、端口转发与 `.cnb.run` 预览 | 基础启动与连接支持 |
| **MCP Server 形态** | 二进制内置 `cnb mcp`，自适应 NDJSON 与 `Content-Length` 双帧协议，额外提供 `cnb_ws_list` / `cnb_ws_sync` / `cnb_ws_exec` 云端算力借用工具 | 基于 Node 运行时的 MCP 封装 |
| **本地凭据存储** | `~/.cnb/token`（`{"auths": {"<host>": {...}}}`，`client_id: "cnb_cli"`） | `~/.cnb/token`（完全相同的路径、JSON 信封结构与 `client_id`） |

### 无缝共享同一份 `~/.cnb/token`

无论你此前通过官方 `@cnbcool/cnb-cli` 登录过，还是通过本工具 `cnb auth login` 登录：

1. 两者读写同一个 `~/.cnb/token` 文件中的 `auths["cnb.cool"]`（及私有化域名条目）；
2. 本工具写入凭据时采用同目录临时文件 + `0600` 权限原子替换（`rename`），并完整保留其他域名条目与官方字段（`platform_url`、`login_host`、`client_id` 等）；
3. 当存储的 OAuth2 `access_token` 距离过期不足 60 秒且包含 `refresh_token` 时，`cnb` 会在发起业务请求前自动静默刷新并回写 `~/.cnb/token`。

---

## 4. 常见故障排查（FAQ）

### Q1：为什么 `git clone git@cnb.cool:owner/repo.git` 失败，但 `cnb ws ssh` 却能用 SSH？

**原因**：CNB 平台的 **Git 代码托管远端仅支持 HTTPS 协议**，不提供 Git over SSH 服务；而 **云原生开发机（Workspace）** 是独立的云端开发容器，平台为其暴露了专用的动态端口 OpenSSH 服务。

**解决**：
* Git 仓库远端请统一使用 HTTPS URL（如 `https://cnb.cool/owner/repo`），并配置 `cnb git-credential` 免密助手（详见 [认证与配置](./auth-and-config.md)）。若本地仓库误配了 SSH remote，`cnb` 会给出明确提示：
  ```bash
  git remote set-url origin https://cnb.cool/OWNER/REPO
  ```
* 连接云端开发机容器则正常使用 `cnb ws ssh`、`cnb ws exec`、`cnb ws sync`。

---

### Q2：执行 `cnb ws up` 或 `cnb ws list` 报 `403 forbidden` 或权限不足？

**原因**：当前生效的访问令牌（例如受限的个人访问令牌 PAT，或旧版窄权限 OAuth Token）缺少云原生开发机所需的权限域（Scopes）。

**解决**：
1. 运行在线核验命令查看缺失的具体权限域：
   ```bash
   cnb auth status
   ```
   若令牌缺少云原生开发机推荐的三大基础权限域（`account-engage`、`repo-cnb-trigger`、`repo-cnb-detail`），终端会直接打印 `Workspace warning: token may lack scope(s): ...`（或使用 `cnb auth status --json` 检查 `missing_workspace_scopes` 字段）。
2. 重新执行 `cnb auth login` 完成完整授权，或在 CNB 控制台生成勾选了上述读写权限的新 Token。如果环境变量 `CNB_TOKEN` 覆盖了本地登录凭据（`Token source: CNB_TOKEN`），请先 `unset CNB_TOKEN` 或更新该环境变量。

---

### Q3：使用自定义 `.ide/Dockerfile` 启动开发机后，`cnb ws ssh` / `exec` 或桌面 IDE 提示找不到 SSH 连接信息？

**原因**：CNB 云原生开发机的 SSH 直连与 VS Code / Cursor / Zed / Antigravity Remote-SSH 均依赖开发容器内部运行 `sshd`。如果自定义镜像未安装 `openssh-server`，平台返回的详情中 `ssh` 字段为空。

**解决**：
1. **临时访问**：浏览器 WebIDE 不依赖容器内 SSH，可立即通过网页端进入容器排查：
   ```bash
   cnb ws code --web
   # 或
   cnb ws open --ide web
   ```
2. **彻底修复**：在你的 `.ide/Dockerfile` 中安装 `openssh-server`（Debian/Ubuntu 示例：`apt-get update && apt-get install -y openssh-server`），提交或预构建镜像（`cnb ws image build`）后执行 `cnb ws rebuild`。详见 [云原生开发机指南](./workspaces.md)。

---

### Q4：`cnb ws ports preview 3000 --open` 打开 `.cnb.run` 预览链接后显示 `502 Bad Gateway` 或无法连接？

**原因**：许多前端或后端开发服务器（如 Vite、Flask、cargoleptos 等）默认仅监听容器回环地址 `127.0.0.1:3000`。CNB 的 `.cnb.run` 公网反向代理从容器网卡转发流量，若服务未绑定在 `0.0.0.0` 上则无法连通。

**解决**：
* **方案 A（使用公网 `.cnb.run` 预览）**：启动容器内服务时显式监听 `0.0.0.0`（例如 `vite --host 0.0.0.0 --port 3000` 或 `python3 -m http.server 3000 --bind 0.0.0.0`），再执行 `cnb ws ports preview 3000 --open`。
* **方案 B（仅在本机浏览器 `localhost` 调试，无需改绑定地址）**：使用 SSH 隧道端口转发（远端通过容器内 `127.0.0.1` 转发）：
  ```bash
  cnb ws ports forward 3000
  # 然后在本机访问 http://127.0.0.1:3000
  ```

---

### Q5：为什么 `cnb ws delete` 拒绝删除某个已关闭的开发机记录？

**原因**：CNB 开发机在停止或超时回收时，会自动备份 `/workspace` 下小于 100MB 的未提交代码变更。当某条已关闭记录存在**尚未恢复的备份文件**（`file_count > 0` 且 `restore_id` 为空）时，`cnb ws delete` 默认触发防误删保护，避免未提交代码永久丢失。

**解决**：
* 若仍需找回其中的未提交改动，请对该分支重新拉起或执行 `cnb ws rebuild` 自动恢复备份；
* 若确认备份无需保留，显式添加 `-f / --force` 强制清理：
  ```bash
  cnb ws delete <SN> --force
  ```

---

### Q6：为什么 `cnb api user -q '.username'` 报错提示 `expected KEY=VALUE`？

**原因**：在 `cnb api` 子命令中，短选项 `-q` 被专门分配给了 URL 查询字符串参数（`-q / --query KEY=VALUE`，用于拼接 `?page=1` 等参数）。

**解决**：在 `cnb api` 中执行 jq 表达式过滤时，请使用长选项 `--jq`：

```bash
cnb api user --jq '.username'
cnb api repos/OWNER/REPO/-/pulls -q state=open --jq '.[].title'
```

（其余所有标准业务命令如 `cnb pr list`、`cnb ws list`、`cnb status` 均同时支持 `-q` 与 `--jq`。）
