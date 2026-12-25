# 云原生开发机与四层镜像复用指南（`cnb workspace`）

[← 返回项目主页](../README.md) · [文档中心](./README.md) · [认证与配置](./auth-and-config.md) · [全量命令参考](./commands-reference.md) · [AI / NPC 与 MCP](./ai-npc-and-mcp.md) · [脚本与自动化](./scripting-and-automation.md)

---

`cnb workspace`（可见简写别名 **`cnb ws`**、**`cnb cs`**、**`cnb dev`**，以及兼容别名 `cnb codespace`）将 CNB 云原生开发环境从“浏览器里的 WebIDE”升级为**可从本地终端随时调度、同步、执行命令、转发端口并跨仓库复用镜像的远程云端算力引擎**。

借助 `cnb ws`，你可以保持本地熟悉的编辑器、Shell 与 AI Agent 工作流不变，在几秒钟内按需借用云端 **最高 64 核 / 128 GiB 内存**、**ARM64 原生节点** 或 **48 GB 显存 GPU / L40 节点** 完成重型编译、容器构建与模型推理。

---

## 目录

1. [架构原理与核心机制](#1-架构原理与核心机制)
   - [本质：`services: [vscode]` 云原生流水线](#11-本质services-vscode-云原生流水线)
   - [双轨启动路径（标准启动 vs 动态内联流水线）](#12-双轨启动路径标准启动-vs-动态内联流水线)
   - [`vscode:go` 延迟可用门控感知](#13-vscodego-延迟可用门控感知)
   - [目标开发机智能解析优先级](#14-目标开发机智能解析优先级)
2. [完整生命周期管理命令](#2-完整生命周期管理命令)
   - [`cnb ws list` (`ls`)：查询开发机列表](#21-cnb-ws-list-ls查询开发机列表)
   - [`cnb ws view` (`info`)：查看详情与可用 IDE](#22-cnb-ws-view-info查看详情与可用-ide)
   - [`cnb ws create` (`up` / `start`)：创建或拉起开发机](#23-cnb-ws-create-up--start创建或拉起开发机)
   - [`cnb ws stop`：停止开发机并触发自动备份](#24-cnb-ws-stop停止开发机并触发自动备份)
   - [`cnb ws rebuild`：无缝重建与规格升降级](#25-cnb-ws-rebuild无缝重建与规格升降级)
   - [`cnb ws delete` (`rm` / `remove`)：历史清理与未恢复备份保护](#26-cnb-ws-delete-rm--remove历史清理与未恢复备份保护)
   - [`cnb ws logs`：查看或流式跟踪启动日志](#27-cnb-ws-logs查看或流式跟踪启动日志)
3. [免改 `.cnb.yml` 动态算力规格调度](#3-免改-cnbyml-动态算力规格调度)
4. [四层 Docker 镜像复用体系](#4-四层-docker-镜像复用体系)
   - [第 1 层：仓库配置自动继承、锁文件哈希缓存与 OverlayFS CoW 卷](#41-第-1-层仓库配置自动继承锁文件哈希缓存与-overlayfs-cow-卷)
   - [第 2 层：制品库镜像发现与跨仓免密简写（`cnb ws image list`）](#42-第-2-层制品库镜像发现与跨仓免密简写cnb-ws-image-list)
   - [第 3 层：云端预构建与环境镜像固化（`cnb ws image build`）](#43-第-3-层云端预构建与环境镜像固化cnb-ws-image-build)
   - [第 4 层：可复用算力与镜像预设 Profile（`cnb ws profile`）](#44-第-4-层可复用算力与镜像预设-profilecnb-ws-profile)
5. [远程连接、命令执行与本地协同](#5-远程连接命令执行与本地协同)
   - [`cnb ws ssh`：托管指纹认证、交互登录与 `--config`](#51-cnb-ws-ssh托管指纹认证交互登录与---config)
   - [`cnb ws exec` (`run`)：远程命令执行与退出码透传](#52-cnb-ws-exec-run远程命令执行与退出码透传)
   - [`cnb ws sync` 与 `cnb ws cp`：增量工作区热同步与文件传输](#53-cnb-ws-sync-与-cnb-ws-cp增量工作区热同步与文件传输)
   - [`cnb ws open` 与 `cnb ws code`：全量 16 种 IDE / WebIDE 唤起](#54-cnb-ws-open-与-cnb-ws-code全量-16-种-ide--webide-唤起)
   - [`cnb ws ports`：本地 SSH 端口转发与 `.cnb.run` 公网预览](#55-cnb-ws-ports本地-ssh-端口转发与-cnbrun-公网预览)
6. [自动回收策略、代码备份与文件漫游](#6-自动回收策略代码备份与文件漫游)

---

## 1. 架构原理与核心机制

### 1.1 本质：`services: [vscode]` 云原生流水线

在 CNB 平台上，云原生开发机底层与云原生构建（CI）共享同一套容器调度引擎——**任何声明了 `services: [vscode]` 的流水线，都会被调度至云原生开发节点并挂载为远程开发环境**：

* **默认工作区路径**：容器内代码检出目录固定为 **`/workspace`**。
* **默认开发镜像**：未指定自定义镜像或 Dockerfile 时，平台默认使用 `cnbcool/default-dev-env:latest`（内置 `code-server`、`openssh-server`、常用构建工具链及 `cnb-welcome` 插件）。
* **标识句柄（`SN`）**：每台开发机实例由创建它的流水线构建序列号 `SN`（例如 `cnb-1qa-1i3f5ecau`）唯一标识。
* **所需令牌权限**：
  * 查询开发机列表、停止、删除（`/workspace/*`）：`account-engage:r` / `account-engage:rw`
  * 启动环境与查看流水线状态（`/{repo}/-/workspace/start`、`/{repo}/-/build/*`）：`repo-cnb-trigger:r` / `repo-cnb-trigger:rw`
  * 获取 SSH 与 16 种 IDE 连接串（`/{repo}/-/workspace/detail/{sn}`）：`repo-cnb-detail:r`
  * 可随时运行 `cnb auth status` 检查当前令牌是否具备完整 Workspace 权限（详见 [认证与配置指南](./auth-and-config.md)）。

### 1.2 双轨启动路径（标准启动 vs 动态内联流水线）

`cnb ws create`（`cnb ws up`）根据命令行参数自动选择最优启动接口：

| 启动模式 | 触发条件 | 调用的 OpenAPI 接口 | 行为特点 |
| :--- | :--- | :--- | :--- |
| **标准启动** (`standard`) | 未传入任何算力、镜像、缓存卷、环境变量或 `-P/--profile` 覆盖参数 | `POST /{repo}/-/workspace/start` | 若目标分支已有运行中的环境则直接复用并返回入口地址；否则按仓库分支现有的 `.cnb.yml`（`vscode` 事件）或 `.ide/Dockerfile` 启动新环境。 |
| **动态内联流水线** (`custom_pipeline`) | 传入 `--cpus`、`--arch`、`--gpu`、`--gpu-l40`、`--dind`、`--keep-alive`、`-i/--image`、`-f/--dockerfile`、`--cache-by`、`--cache-volume`、`-P/--profile`、`-e/--env` 任一参数 | `POST /{repo}/-/build/start`（`event: "api_trigger_cnb_ws"`） | 自动探测并继承仓库原有 `.cnb.yml` / `.ide/Dockerfile` / 锁文件配置，动态合成完整的 `.cnb.yml` 通过 `config` 字段内联下发，**无需修改或提交 `.cnb.yml` 即可定制任意 CPU/GPU 规格与镜像缓存**。 |

> **提示**：在任意 `cnb ws up` 或 `cnb ws image build` 命令后附加 `--dry-run`，即可在本地（甚至未登录状态下）直接打印生成的 `.cnb.yml` 内联流水线内容而不发起远端请求。

### 1.3 `vscode:go` 延迟可用门控感知

当传入 `-w/--wait`、`--ssh` 或 `--ide`（以及连接命令触发 `-a/--auto-start`）时，CLI 会在终端 `stderr` 渲染 `indicatif` 阶段进度 Spinner（非 TTY 管道模式自动隐藏，绝不污染 JSON 输出），并发轮询 `GET /{repo}/-/build/status/{sn}` 与 `GET /{repo}/-/workspace/detail/{sn}`：

* **默认就绪时机**：未声明 `vscode:go` 时，开发环境在 `prepare` 阶段完成、`stages` 脚本执行前即可连接；一旦 `workspace/detail/{sn}` 返回有效连接信息，CLI 立即放行进入。
* **`vscode:go` 门控模式**：若仓库 `.cnb.yml` 的 `stages` 中配置了内置步骤 `vscode:go`（用于确保依赖安装或代码生成完成后再允许进入开发机），CLI 会严格等待 `vscode:go` 阶段状态变为 `success` 后才放行连接；若 `vscode:go` 之前的任何阶段执行失败，开发环境会被平台销毁，CLI 会立即中断等待并提示运行 `cnb ws logs <SN>` 排查。

### 1.4 目标开发机智能解析优先级

所有针对单台开发机的子命令（`ssh`、`exec`、`cp`、`sync`、`open`、`code`、`ports`、`view`、`stop`、`logs`）均支持省略 `SN`，并按以下优先级自动定位目标实例：

1. **显式构建号 `SN`**：通过位置参数 `[SN]` 或脚本选项 `--sn <SN>` 指定的实例（未传 `-R/--repo` 且不在本地 Git 仓库内时，自动从 `/workspace/list` 反查所属仓库）。
2. **当前仓库 + 目标分支精确匹配**：匹配 `-R/--repo`（省略时从 `CNB_REPO_SLUG` 或本地 Git 远程 URL 推断）与 `-b/--branch`（省略且未传 `-R` 时纯 Rust 读取本地 `.git/HEAD` 当前分支或 `CNB_BRANCH`）下状态为 `running` 的开发机。
3. **单候选自动选中 / 多候选 TTY 交互选择**：若存在多台候选运行中开发机，在交互式终端（TTY）下弹出编号与关键字过滤选择器；在非交互式 CI/脚本中则返回明确的 `Usage` 错误（退出码 `2`），避免误连。
4. **按需自动拉起（`-a/--auto-start` / `--up`）**：在 `ssh`、`exec`、`cp`、`sync`、`open`、`code`、`ports` 中传入 `-a/--auto-start`（或传入 `-P/--profile` 时自动隐含开启），若目标仓库与分支尚无运行中开发机，CLI 会自动按指定分支与 Profile 拉起新实例并等待就绪后无缝继续执行后续操作。

---

## 2. 完整生命周期管理命令

所有生命周期只读与变更命令均支持全局参数 `-R/--repo <OWNER/REPO>`、`--host <HOST>`、`--debug`、`--no-color`，以及标准输出格式化参数 `--json [<FIELDS>]`、`-q/--jq <EXPR>`、`-t/--template <TEMPLATE>`、`-L/--limit <N>`、`--paginate`（详见 [脚本与自动化指南](./scripting-and-automation.md)）。

### 2.1 `cnb ws list` (`ls`)：查询开发机列表

默认分页查询当前登录用户名下**跨所有仓库**的云原生开发机列表（调用 `GET /workspace/list`）。

| 参数 | 说明 |
| :--- | :--- |
| `-R, --repo <OWNER/REPO>` | 仅筛选指定仓库的开发机 |
| `-c, --current-repo` | 仅筛选当前工作目录所在 Git 仓库的开发机 |
| `-b, --branch <BRANCH>` | 按 Git 分支名筛选 |
| `-s, --status <STATUS>` | 按状态筛选：`running`、`closed` 或 `all` |
| `--running` | 仅显示运行中（`running`）的开发机（与 `--closed` 互斥） |
| `--closed` | 仅显示已关闭（`closed`）的开发机（与 `--running` 互斥） |
| `--start <TIME>` | 查询起始时间（格式 `YYYY-MM-DD HH:mm:ssZZ`） |
| `--end <TIME>` | 查询结束时间（格式 `YYYY-MM-DD HH:mm:ssZZ`） |
| `-L, --limit <N>` / `--paginate` | 限制返回条数（默认单页 20 条）或自动翻页拉取全部记录 |
| `--json` / `-q, --jq` / `-t, --template` | 结构化 JSON 投影、内置 `jaq` 过滤或 Go 模板渲染 |

表格输出中的 `BACKUP` 列会直观标注未提交代码的备份状态，例如 `3f/1c (unrestored)` 表示有 3 个未提交文件与 1 个未推送提交尚未恢复，`restored` 表示已被后续重建环境恢复。

```bash
# 查看我当前所有正在运行的开发机
cnb ws ls --running

# 查看当前 Git 仓库的所有历史与运行中开发机
cnb ws ls -c

# 用内置 jq 提取运行中开发机的 SN 与仓库路径
cnb ws ls --running --json sn,slug,branch -q '.[] | "\(.sn)\t\(.slug)@\(.branch)"'
```

### 2.2 `cnb ws view` (`info`)：查看详情与可用 IDE

同时汇总开发机历史记录（备份文件数、持续时长、创建时间）与实时连接端点（SSH 登录命令、WebIDE 地址、入口页 `jumpUrl` 以及当前镜像可用的全部 IDE 客户端列表）。

| 参数 | 说明 |
| :--- | :--- |
| `[SN]` | 目标开发机构建号；省略时按当前仓库/分支自动推断 |
| `-R, --repo <OWNER/REPO>` | 指定目标仓库 |
| `-b, --branch <BRANCH>` | 省略 `SN` 时按分支过滤 |
| `-w, --web` | 在浏览器中打开该开发机入口选择页（`jumpUrl` / `webide`）或已关闭记录的构建日志页 |

```bash
# 查看当前分支开发机详情
cnb ws view

# 以 JSON 查看指定 SN 的所有 IDE 连接 URI
cnb ws info cnb-1qa-1i3f5ecau --json
```

### 2.3 `cnb ws create` (`up` / `start`)：创建或拉起开发机

启动云原生开发机的主入口，支持标准启动、动态算力定制、镜像复用与启动后直连。

| 参数 | 说明 |
| :--- | :--- |
| `-R, --repo <OWNER/REPO>` | 目标仓库（省略时从本地 Git 仓库或 `CNB_REPO_SLUG` 解析） |
| `-b, --branch <BRANCH>` | 启动分支或 Tag（省略时取本地当前 Git 分支，跨仓时查询仓库默认分支） |
| `--ref <GIT_REF>` | 标准启动模式下显式指定完整 Git 引用（如 `refs/heads/main` 或 `refs/tags/v1.0.0`） |
| `-P, --profile <PROFILE>` | 应用 `~/.cnb/config.yml` 中保存的算力与镜像预设 Profile |
| `--cpus <CORES>` | 请求 CPU 核数（`amd64` 支持 `1..=64`；`arm64` 支持 `1..=16`；内存 = `cpus × 2 GiB`） |
| `--arch <ARCH>` | 构建节点架构：`amd64` 或 `arm64` |
| `--gpu` | 调度至标准 GPU 开发节点（`cnb:arch:amd64:gpu`，16 核 / 48 GB 显存） |
| `--gpu-l40` | 调度至 L40 GPU 开发节点（`cnb:arch:amd64:gpu:L40`，16 核 / 48 GB 显存） |
| `--dind` | 开启容器内 Docker-in-Docker 服务（注入 `services: [docker]`） |
| `--keep-alive <DURATION>` | 自定义离线闲置保活时长（支持 `ms`、`s`、`m`、`h`，如 `30m`、`2h`） |
| `-i, --image <IMAGE>` | 指定开发容器镜像（支持 `@repo[:tag]`、`@org/pkg[:tag]` 简写或完整镜像地址） |
| `-f, --dockerfile <PATH>` | 指定仓库相对路径 Dockerfile 进行带哈希缓存的 `docker.build` |
| `--cache-by <FILES>` | 参与 `docker.build` 缓存版本哈希计算的依赖文件列表（英文逗号分隔） |
| `--cache-volume <SPEC>` | 声明节点级缓存卷（别名 `--volume`，如 `/root/.cargo:cow`，可重复传入） |
| `-e, --env <KEY=VALUE>` | 向开发机流水线注入环境变量（可重复传入） |
| `-w, --wait` | 阻塞等待容器及 `vscode:go` 阶段就绪后再返回 |
| `--ssh` | 等待就绪后立即进入交互式 SSH 终端 |
| `--ide <IDE>` | 等待就绪后立即唤起指定本地 IDE 或 WebIDE（支持全部 16 种目标） |
| `--jetbrains-ide <PRODUCT>` | 当 `--ide jetbrains` 时指定具体产品（如 `goland`、`rustrover`、`idea`） |
| `--timeout <SECS>` | `--wait` / `--ssh` / `--ide` 的最大等待超时秒数（默认：`900`） |
| `--dry-run` | 仅在本地打印生成的 `.cnb.yml` 流水线配置，不触发远端创建 |

```bash
# 1. 标准启动当前仓库当前分支的开发机，就绪后直接进入 SSH
cnb ws up --ssh

# 2. 动态申请 32 核 / 64 GiB 内存 + DinD + Rust CoW 缓存卷，就绪后打开 Cursor
cnb ws up --cpus 32 --dind --cache-volume /root/.cargo:cow --ide cursor

# 3. 预览将要生成的动态 .cnb.yml 配置（无需联网）
cnb ws up --cpus 64 --gpu-l40 --image @repo:cuda12 --dry-run
```

### 2.4 `cnb ws stop`：停止开发机并触发自动备份

调用 `POST /workspace/stop` 优雅关闭正在运行的开发机（兼容别名 `cnb ws down`）。关闭过程中平台会自动提取 `/workspace` 内未提交的代码改动与非工作区漫游配置。

| 参数 | 说明 |
| :--- | :--- |
| `[SN]` | 要停止的开发机构建号；省略时自动定位当前仓库/分支的运行中实例 |
| `--pipeline-id <ID>` | 按子流水线 ID（`pipelineId`）而非 `SN` 停止环境 |
| `-R, --repo <OWNER/REPO>` | 省略 `SN` 时限定目标仓库 |
| `-b, --branch <BRANCH>` | 省略 `SN` 时限定目标分支 |

```bash
# 停止当前分支运行中的开发机
cnb ws stop

# 按指定 SN 停止
cnb ws stop cnb-1qa-1i3f5ecau
```

### 2.5 `cnb ws rebuild`：无缝重建与规格升降级

`cnb ws rebuild [SN]` 支持与 `cnb ws create` 完全相同的全部算力、镜像与连接选项，自动执行 **`stop` -> 等待旧容器落盘备份 -> `create` 新实例**：

1. 若目标分支存在运行中的旧实例，先调用 `POST /workspace/stop` 并轮询确认旧实例退出，确保未提交代码完成打包备份。
2. 使用新的算力规格、最新提交的 `.ide/Dockerfile` 或新的 `-P/--profile` 重新启动同分支环境；平台会在新环境初始化时自动将刚才备份的未提交代码原样恢复进 `/workspace`。

```bash
# 编码写完后，将当前 8 核开发机原地升级为 64 核 / 128 GiB 机器并自动恢复未提交改动，随后直连 SSH
cnb ws rebuild --cpus 64 --ssh
```

### 2.6 `cnb ws delete` (`rm` / `remove`)：历史清理与未恢复备份保护

调用 `POST /workspace/delete` 删除已关闭的开发机历史记录及关联定时备份压缩包。支持按单条 `SN` 删除或通过 `--closed` 批量清理过期记录。

| 参数 | 说明 |
| :--- | :--- |
| `[SN]` | 要删除的开发机构建号 |
| `--pipeline-id <ID>` | 按子流水线 ID 删除 |
| `-R, --repo <OWNER/REPO>` | 按仓库筛选（用于校验或 `--closed` 批量清理） |
| `-b, --branch <BRANCH>` | 按分支筛选 |
| `--closed` | 批量删除已关闭（`status=closed`）的开发机历史记录 |
| `--days <DAYS>` | 配合 `--closed` 使用，仅删除创建时间距今超过 `<DAYS>` 天的旧记录 |
| `-f, --force` | 强制删除：跳过交互确认，允许停止并删除运行中实例，或强制删除含**未恢复备份**的记录 |

#### 未恢复备份防误删保护（Un-restored Backup Guard）

当开发机回收时若包含未提交文件、未 push 的 commit 或 git stash，平台会在记录上标记 `file_count` / `commit_count` / `remote_stash_count`，且在下次重建恢复成功前 **`restore_id` 为空字符串**。为防止误删尚未找回的定时备份包：

* **单条删除**：若检测到 `(file_count > 0 || commit_count > 0 || remote_stash_count > 0) && restore_id == ""` 且未传 `-f/--force`，`cnb ws delete` 会**立即拒绝执行并返回退出码 `2`**，提示先在该分支运行 `cnb ws up` 恢复代码，或确认无用后显式添加 `--force`。
* **批量清理（`--closed`）**：默认**自动跳过**所有含未恢复备份的记录并在 `stderr` 打印跳过提示（JSON 输出中通过 `skipped_backups` 字段汇总数量），仅清理安全的历史记录。

```bash
# 安全清理当前账号下超过 14 天的已关闭开发机记录（自动保护未恢复备份）
cnb ws delete --closed --days 14 -f
# 注：传入 -f 会连同未恢复备份一并强制清理；若希望保留备份保护且免交互，可在脚本外先用 cnb ws ls --closed 预览，或在交互终端运行：
cnb ws delete --closed --days 14
```

### 2.7 `cnb ws logs`：查看或流式跟踪启动日志

当自定义 `.ide/Dockerfile` 构建失败或 `stages` 初始化脚本报错时，无需打开浏览器即可直接在终端查看或跟踪各阶段的完整日志（底层读取 `/{repo}/-/build/status/{sn}` 与 `/{repo}/-/build/logs/stage/{sn}/{pipelineId}/{stageId}`）。

| 参数 | 说明 |
| :--- | :--- |
| `[SN]` | 目标构建号；省略时自动选取当前仓库/分支最新（优先运行中，其次最近关闭）的开发机记录 |
| `-R, --repo <OWNER/REPO>` | 指定目标仓库 |
| `-b, --branch <BRANCH>` | 省略 `SN` 时按分支过滤 |
| `--pipeline <PIPELINE>` | 仅输出匹配该流水线 ID 或名称的日志 |
| `--stage <STAGE>` | 仅输出匹配该阶段 ID 或名称的日志 |
| `-f, --follow` | 增量流式输出各阶段新增日志，直至流水线进入终态 |

```bash
# 查看最近一次开发机启动失败的阶段日志
cnb ws logs

# 实时跟踪指定开发机的初始化阶段输出
cnb ws logs cnb-1qa-1i3f5ecau -f
```

---

## 3. 免改 `.cnb.yml` 动态算力规格调度

传统方式下，若想临时将开发机从默认 8 核切到 64 核或挂载 L40 GPU，往往需要编辑 `.cnb.yml`、提交污染 Git 历史、用完再回滚。`cnb ws up` 通过内联流水线合成器彻底消除了这一痛点。

### CNB 云原生节点规格与参数映射表

| CLI 参数 | 生成的 `runner.tags` | 架构 | 支持的 `--cpus` 范围 | 内存配比（`cpus × 2 GiB`） | GPU 显存 | 单次最长保持 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| 默认 / `--arch amd64` | `cnb:arch:amd64` | x86_64 (`amd64`) | **`1..=64`**（平台默认 8） | 2 GiB ~ **128 GiB** | - | 18 小时 |
| `--arch arm64` | `cnb:arch:arm64:v8` | ARM64 (`arm64/v8`) | **`1..=16`**（平台默认 8） | 2 GiB ~ **32 GiB** | - | 18 小时 |
| `--gpu` | `cnb:arch:amd64:gpu` | x86_64 (`amd64`) | 节点固定 16 核（亦支持显式 `--cpus`） | 32 GiB+ | **48 GB** | 18 小时 |
| `--gpu-l40` | `cnb:arch:amd64:gpu:L40` | x86_64 (`amd64`) | 节点固定 16 核（亦支持显式 `--cpus`） | 32 GiB+ | **48 GB (L40)** | 18 小时 |

> **参数校验保护**：CLI 会在本地严格校验核数与架构组合——例如 `--arch arm64 --cpus 32`（超出 ARM64 16 核上限）或 `--arch arm64 --gpu`（CNB GPU 节点仅提供 `amd64` 架构）会在发起 API 调用前直接拦截并给出清晰报错。

### 进阶运行环境开关

* **Docker-in-Docker（`--dind`）**：在生成的 `services` 数组中追加 `docker`，容器内自动注入 `dockerd` 守护进程与 `docker` / `docker buildx` CLI，且平台会自动执行 `docker login` 登录至当前 CNB Docker 制品库，可直接在开发机内执行 `docker compose up` 或构建多架构镜像。
* **自定义闲置保活时长（`--keep-alive <DURATION>`）**：默认情况下开发机断开 WebIDE/SSH 心跳 **10 分钟**（`600000` ms）后自动回收。传入 `--keep-alive 2h`（支持 `ms`、`s`、`m`、`h` 单位）会自动生成结构化服务声明：
  ```yaml
  services:
    - name: vscode
      options:
        keepAliveTimeout: 2h
  ```
* **流水线环境变量（`-e, --env KEY=VALUE`）**：可重复传入，同时注入 `POST /{repo}/-/build/start` 请求体 `env` 与生成的内联 Pipeline `env` 块（例如 `-e CNB_WELCOME_CMD="cargo check"`）。

---

## 4. 四层 Docker 镜像复用体系

动态拉起高配 CPU/GPU 开发机时，最忌讳的是“换了算力却丢了项目原本的开发环境与依赖缓存”。`cnb ws` 设计了从**零配置自动继承**到**团队预构建共享**再到**跨仓一键预设**的四层镜像复用体系：

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ 第 4 层：可复用环境预设 Profile (`cnb ws profile` / `-P <name>`)        │
│   ~/.cnb/config.yml 持久化「镜像 + CPU/GPU + CoW 缓存卷 + 保活 + IDE」  │
├─────────────────────────────────────────────────────────────────────────┤
│ 第 3 层：云端预构建与镜像固化 (`cnb ws image build`)                    │
│   云端 DinD 推送 docker.cnb.cool/<repo>/dev-env:<tag> 或 docker:cache   │
├─────────────────────────────────────────────────────────────────────────┤
│ 第 2 层：制品库镜像发现与跨仓免密简写 (`cnb ws image list` / `@repo`)   │
│   @repo[:tag] / @org/pkg[:tag] 自动展开 + 平台自动注入临时拉取凭据      │
├─────────────────────────────────────────────────────────────────────────┤
│ 第 1 层：仓库环境自动探测继承 + 内容寻址构建缓存 + OverlayFS CoW 卷     │
│   继承 .cnb.yml / .ide/Dockerfile / devcontainer + 锁文件哈希与节点缓存 │
└─────────────────────────────────────────────────────────────────────────┘
```

### 4.1 第 1 层：仓库配置自动继承、锁文件哈希缓存与 OverlayFS CoW 卷

当你执行 `cnb ws up --cpus 32` 等动态算力命令时，CLI 会自动扫描目标仓库根目录（若在当前仓库本地 Git 检出目录内运行则**直接读取本地磁盘，零网络延迟**；若通过 `-R OWNER/REPO` 跨仓调用则自动通过 `GET /{repo}/-/git/contents` 最佳努力探测）：

#### 1. 容器镜像源自动继承优先级

从高到低依次为：

1. **命令行显式指定**：`-f/--dockerfile` 或 `-i/--image`
2. **Profile 预设指定**：`-P/--profile` 中的 `dockerfile` 或 `image`
3. **继承仓库 `.cnb.yml` 中的 `vscode` 流水线**：按「目标分支精确匹配 → `**` / `(**)` → `$` 兜底」解析 `vscode` 事件配置，不仅继承 `docker`（`image` / `build` / `devcontainer` / `volumes`），还会**完整保留原有的 `stages`、`endStages`、`imports`、`git`、`env` 及 `services` 中的 `docker` / `keepAliveTimeout`**！
4. **自动探测 `.ide/Dockerfile`**：若存在则生成 `docker.build`（并附带 `image: cnbcool/default-dev-env:latest` 作为构建失败回退镜像）。
5. **自动探测 `.devcontainer/devcontainer.json`**（或根目录 `.devcontainer.json`）：生成 `docker.devcontainer` 配置。
6. **平台默认镜像兜底**：`docker.image: cnbcool/default-dev-env:latest`。

> **注意优先级细节**：在 CNB 语法中 `docker.build > docker.devcontainer > docker.image`。因此当你显式传入 `--image @repo:cuda` 时，CLI 会自动剥离继承来的 `build` / `devcontainer` 字段，确保你指定的预构建镜像真正生效而不会被 Dockerfile 重新构建覆盖。

#### 2. 锁文件感知的内容寻址镜像缓存（`docker.build.by` & `versionBy`）

当使用 Dockerfile 构建环境（无论是继承 `.ide/Dockerfile` 还是传入 `-f/--dockerfile`）时，CNB 会根据 `sha1(Dockerfile + versionBy + buildArgs + target + arch)` 计算镜像哈希并自动推送到项目制品库缓存。

* CLI 会自动探测仓库根目录下的主流锁文件与清单文件：**`Cargo.lock`**（配对 `Cargo.toml`）、**`package-lock.json`**（配对 `package.json`）、**`pnpm-lock.yaml`**（配对 `package.json`）、**`uv.lock`**（配对 `pyproject.toml`）、**`go.sum`**（配对 `go.mod`）、**`requirements.txt`**。
* 自动将清单 + 锁文件填入 `docker.build.by`（确保 Dockerfile 中 `COPY Cargo.toml Cargo.lock ./` 等预装依赖指令能读取上下文），并将锁文件填入 `docker.build.versionBy`——**只要锁文件未变，后续任意分支启动高配开发机均直接秒级命中缓存镜像，零重复构建**。
* 你也可以通过 `--cache-by Cargo.toml,Cargo.lock,rust-toolchain.toml` 显式覆盖参与构建上下文与哈希计算的文件列表。

#### 3. OverlayFS 写时复制节点缓存卷（`docker.volumes`）

为避免容器重建后重新下载数 GB 的语言包缓存，CLI 会根据探测到的锁文件自动注入基于 OverlayFS 的 `copy-on-write`（简写 `cow`）节点缓存卷，并支持通过 `--cache-volume`（别名 `--volume`）自定义追加：

| 探测到的语言文件 | 自动注入的默认 CoW 节点卷 |
| :--- | :--- |
| `Cargo.lock` / `Cargo.toml` | `/root/.cargo:copy-on-write` |
| `package-lock.json` | `/root/.npm:copy-on-write` |
| `pnpm-lock.yaml` | `/root/.local/share/pnpm/store:copy-on-write` |
| `uv.lock` | `/root/.cache/uv:copy-on-write` |
| `requirements.txt`（无 `uv.lock` 时） | `/root/.cache/pip:copy-on-write` |
| `go.sum` / `go.mod` | `/go/pkg/mod:copy-on-write` |

**卷格式与安全去重规则**：
* `--cache-volume` 支持 `<path>`（无冒号时自动补全 `:copy-on-write`）、`<path>:<type>`（如 `/root/.cargo:cow`、`/data:rw`、`/cfg:ro`、`/tmp/share:data`）以及带隔离分组的 `<group>:<path>:<type>`（如 `main:/root/.gradle:copy-on-write`）。
* CNB 平台严格禁止同一流水线声明超过 **32 个数据卷**或**存在路径相等/父子包含关系的卷**（例如 `/root/.cargo` 与 `/root/.cargo/registry` 不能并存）。CLI 的卷合并器会按「CLI `--cache-volume` > Profile `volumes` > `.cnb.yml` 继承卷 > 自动推断卷」优先级自动剔除重复或存在父子嵌套关系的低优先级卷，确保生成的 `.cnb.yml` 永远合法。

---

### 4.2 第 2 层：制品库镜像发现与跨仓免密简写（`cnb ws image list`）

#### 查询组织内可复用的 Docker 开发镜像

`cnb ws image list`（别名 `cnb ws image ls`）对接 `GET /{owner}/-/packages?type=docker` 与 `GET /{owner}/-/packages/docker/{name}/-/tags`，列出当前仓库所属根组织（或 `-g/--group` 指定组织）下的全部 Docker 镜像、最新标签、拉取次数及对应的 CLI 简写：

| 参数 | 说明 |
| :--- | :--- |
| `-R, --repo <OWNER/REPO>` | 指定参考仓库（用于推导默认 `owner` 及生成 `@repo` 简写） |
| `-g, --group <GROUP>` | 直接查询指定组织/群组路径（如 `cnb` 或 `cnb/team`）下的制品库 |
| `--name <NAME>` | 按镜像包名称子串过滤 |
| `-L, --limit <N>` / `--json` / `-q` / `-t` | 条数限制与 JSON / jq / Go 模板输出 |

```bash
# 查看当前仓库所属组织的可用开发镜像及 @简写
cnb ws image ls

# 搜索名称包含 cuda 的镜像并输出 JSON
cnb ws image ls --name cuda --json
```

#### `@` 镜像简写展开与平台免密拉取机制

在 `cnb ws up -i/--image` 和 `cnb ws profile save -i/--image` 中，支持两种零样板简写（自动根据当前 `--host` 域名展开，默认 `cnb.cool` -> `docker.cnb.cool`，路径自动转为符合 Docker 规范的小写）：

| 简写形式 | 展开后的完整镜像地址 | 示例（假设仓库为 `MyOrg/Engine`，域名 `cnb.cool`） |
| :--- | :--- | :--- |
| `@repo` | `docker.<host>/<owner>/<repo>/dev-env:latest` | `docker.cnb.cool/myorg/engine/dev-env:latest` |
| `@repo:<tag>` | `docker.<host>/<owner>/<repo>/dev-env:<tag>` | `@repo:cuda12` → `docker.cnb.cool/myorg/engine/dev-env:cuda12` |
| `@<org>/<pkg>` | `docker.<host>/<org>/<pkg>:latest` | `@teama/base-rust` → `docker.cnb.cool/teama/base-rust:latest` |
| `@<org>/<pkg>:<tag>` | `docker.<host>/<org>/<pkg>:<tag>` | `@teama/sub/pytorch:2.4` → `docker.cnb.cool/teama/sub/pytorch:2.4` |

> **跨仓免密复用原理**：当 `docker.image` 指向当前 CNB 实例的 Docker 制品库（`docker.<host>/...`）时，平台会以触发者身份**自动注入具备制品读取权限的临时拉取令牌**，无需配置 `dockerUser`/`dockerPassword` 或密钥仓库。私有仓库的开发机可直接跨仓库拉取你有权访问的任意组织私有基础镜像（公开仓库基于安全隔离原则仅可拉取公开制品）。

---

### 4.3 第 3 层：云端预构建与环境镜像固化（`cnb ws image build`）

如果项目的 `.ide/Dockerfile` 需要编译大型 C++ 工具链、CUDA 扩展或十几个 JetBrains/VS Code 插件，与其在首次启动开发机时等待构建，不如用 `cnb ws image build` 在云端高配节点上**提前预构建并推送固化为制品库镜像**，供全团队通过 `cnb ws up -i @repo` 秒级拉起。

| 参数 | 说明 |
| :--- | :--- |
| `-R, --repo <OWNER/REPO>` | 目标仓库 |
| `-b, --branch <BRANCH>` | 构建所用代码分支（默认取本地当前分支或仓库默认分支） |
| `-f, --dockerfile <PATH>` | 要构建的 Dockerfile 相对路径（默认：`.ide/Dockerfile`） |
| `-T, --tag <TAG>` | 发布到 `docker.<host>/<repo>/dev-env:<TAG>` 的镜像标签（默认：`latest`；注意使用大写 `-T`，小写 `-t` 为 `--template`） |
| `--mode <MODE>` | 预构建模式：`push`（默认）或 `cache` |
| `--cache-by <FILES>` | `--mode cache` 下参与 `docker:cache` 的 `by` / `versionBy` 依赖文件（英文逗号分隔；省略时自动探测锁文件） |
| `--build-arg <KEY=VALUE>` | 传递 Docker `--build-arg` 构建参数（可重复传入） |
| `--arch <ARCH>` | 构建节点架构（`amd64` 或 `arm64`） |
| `--cpus <CORES>` | 为镜像构建流水线指定 CPU 核数加速编译（`1..=64` / `1..=16`） |
| `-w, --wait` | 阻塞跟踪云端构建进度直至完成（若失败则返回非零退出码） |
| `--timeout <SECS>` | `--wait` 最大等待秒数（默认：`1800`） |
| `--dry-run` | 仅在本地打印生成的预构建 `.cnb.yml`，不触发远端流水线 |

#### 两种预构建模式对比

* **`--mode push`（默认，推荐团队共享）**：启动带 `services: [docker]` 的云端 DinD 流水线（`event: "api_trigger_cnb_image_build"`），自动执行 `docker build` 与 `docker push`，将镜像固化发布至 `docker.<host>/<repo_slug_lower>/dev-env:<tag>`。发布完成后，任何成员运行 `cnb ws up -i @repo:<tag>` 即可直接拉取镜像秒级进容器。
* **`--mode cache`（跨节点内容寻址缓存预热）**：调用 CNB 内置插件任务 `type: docker:cache`（设置 `sync: true` 等待推送完成），根据 `Dockerfile + versionBy + buildArgs + arch` 预热平台级跨节点构建缓存，供使用 `docker.build` 的流水线与开发机直接命中。

```bash
# 使用云端 32 核节点预构建 .ide/Dockerfile 并推送至 docker.cnb.cool/<owner>/<repo>/dev-env:rust-1.85，全程等待完成
cnb ws image build -f .ide/Dockerfile -T rust-1.85 --cpus 32 --wait

# 构建完成后，一键秒级拉起基于该预构建镜像的开发机
cnb ws up -i @repo:rust-1.85 --ssh

# 使用 docker:cache 模式预热锁文件关联的跨节点构建缓存
cnb ws image build --mode cache --cache-by Cargo.toml,Cargo.lock --wait
```

---

### 4.4 第 4 层：可复用算力与镜像预设 Profile（`cnb ws profile`）

`cnb ws profile` 将常用的「容器镜像 / Dockerfile + CPU/架构/GPU 规格 + CoW 缓存卷 + 保活时长 + 偏好 IDE + 环境变量」持久化保存在 `~/.cnb/config.yml` 的 `profiles` 字段下。`profile` 子命令纯本地读写配置文件，**无需联网或登录即可管理**。

#### 子命令一览

* **`cnb ws profile list`**（别名 `ls`）：列出所有已保存的预设 Profile。
* **`cnb ws profile save <NAME>`**（别名 `set`）：新建或更新预设（支持 `-i/--image`、`-f/--dockerfile`、`--cache-by`、`--cache-volume`/`--volume`、`--arch`、`--cpus`、`--gpu`、`--gpu-l40`、`--dind`、`--keep-alive`、`--ide`、`-e/--env`）。
* **`cnb ws profile show <NAME>`**（别名 `view`）：查看单个预设的详细字段（支持 `--json`）。
* **`cnb ws profile delete <NAME>`**（别名 `rm`、`remove`）：删除预设（支持 `-f/--force` 忽略不存在报错、`-y/--yes`）。

```bash
# 1. 保存一套 Rust 64 核高配编译预设（注意 @repo 简写在保存时原样保留，跨任意仓库使用时自动展开为对应仓库的 dev-env 镜像！）
cnb ws profile save rust-64c \
  --cpus 64 \
  --dind \
  --image @repo:latest \
  --cache-volume /root/.cargo:cow \
  --keep-alive 2h \
  --ide cursor \
  -e RUST_BACKTRACE=1

# 2. 保存一套 AI 训练 / 大模型推理 L40 GPU 预设
cnb ws profile save llm-l40 \
  --gpu-l40 \
  --image @ai-team/pytorch-cuda:2.4 \
  --cache-volume /root/.cache/huggingface:cow \
  --cache-volume /root/.cache/uv:cow \
  --keep-alive 4h

# 3. 查看已保存的预设
cnb ws profile ls

# 4. 在任意仓库一键应用预设拉起开发机（命令行显式参数可随时覆盖预设中的同名项）
cnb ws up -P rust-64c --cpus 32 --ssh
```

写入 `~/.cnb/config.yml` 后的结构清晰可读，支持直接用文本编辑器或版本库同步维护：

```yaml
host: cnb.cool
git_protocol: https
profiles:
  rust-64c:
    image: "@repo:latest"
    volumes:
      - /root/.cargo:cow
    cpus: 64
    dind: true
    keep_alive: 2h
    ide: cursor
    env:
      RUST_BACKTRACE: "1"
```

**参数合并优先级**：`命令行显式参数 > Profile 预设 (-P/--profile) > 仓库 .cnb.yml / .ide/Dockerfile 自动探测继承 > 平台默认值`。

---

## 5. 远程连接、命令执行与本地协同

### 5.1 `cnb ws ssh`：托管指纹认证、交互登录与 `--config`

通过本地系统的 OpenSSH 客户端直连远程开发机容器。

| 参数 | 说明 |
| :--- | :--- |
| `[SN]` | 开发机构建号（省略时自动定位当前仓库/分支运行中实例） |
| `-R, --repo <OWNER/REPO>` | 指定目标仓库 |
| `-b, --branch <BRANCH>` | 指定目标分支 |
| `-a, --auto-start` | 若无运行中开发机则自动启动并等待就绪（别名 `--up`） |
| `-P, --profile <PROFILE>` | 自动启动时使用的算力/镜像预设（传入 `-P` 自动开启 `--auto-start`） |
| `-w, --workdir <DIR>` | 登录进入的远程目录（交互式终端默认自动进入 `/workspace`） |
| `--config` | 不建立连接，直接向标准输出打印标准 OpenSSH `Host` 配置片段 |
| `-- <SSH_ARGS>...` | 传递给 `ssh` 的额外参数或远程命令 |

#### 安全解析与官方 SSH 指纹托管（`~/.cnb/known_hosts`）

1. **零 Shell 注入**：服务端返回的 `ssh` / `remoteSsh` 字符串绝不交给本地 Shell 拼接执行，而是经过严格词法校验（仅允许合法用户名、主机名、端口及白名单保活选项，拒绝一切 Shell 元字符与 `ProxyCommand`/`LocalCommand`/`Include` 等危险指令）。
2. **动态端口免冲突 + 官方主机指纹校验**：云原生开发机每次销毁重建可能分配到网关的不同动态端口。`cnb ws` 使用独立托管的 **`~/.cnb/known_hosts`**（`0600` 权限，可通过 `CNB_CONFIG_DIR` 覆盖），既不污染你的 `~/.ssh/known_hosts`，又会在连接前自动清理同一网关端口上的过期主机密钥，并在连接 `cnb.cool` / `cnb.space` 官方网关后通过 `ssh-keygen -lf` 校验主机密钥是否匹配 CNB 官方公钥指纹：
   ```text
   SHA256:fnWZvpqd+VAIRJxaZdV1KVMFfDgcCjYrP2VSWQ68T/E
   ```
   一旦发现指纹异常立即吊销条目并报错阻断，兼顾重建零摩擦与防中间人攻击。

#### 常见用法与 `--config` 集成

* `--` 后的首个参数若**以 `-` 开头**（如 `-- -v` 或 `-- -D 1080`），作为本地 `ssh` 客户端选项注入在目标地址之前；否则作为远程命令在 `-w/--workdir`（默认 `/workspace`）下执行。

```bash
# 交互式登录当前分支开发机（若未启动则自动拉起），默认进入 /workspace
cnb ws ssh -a

# 生成 OpenSSH Host 配置并追加到 ~/.ssh/config，供本地任意 SSH 工具/SFTP/IDE 直接使用
cnb ws ssh --config >> ~/.ssh/config
# 输出示例：
# Host cnb-1qa-1i3f5ecau
#   # CNB workspace org/repo
#   HostName cnb.space
#   Port 2201
#   User cnb-1qa-1i3f5ecau
#   UserKnownHostsFile ~/.cnb/known_hosts
#   StrictHostKeyChecking accept-new
#   ServerAliveInterval 30
#   ServerAliveCountMax 6

# 通过 -- 传递原生 OpenSSH 动态 SOCKS5 代理参数
cnb ws ssh -- -N -D 1080
```

---

### 5.2 `cnb ws exec` (`run`)：远程命令执行与退出码透传

在不离开本地终端的前提下，直接在云端开发机的 `/workspace` 目录内运行编译、测试、训练脚本，实时流式输出 `stdout`/`stderr`，并**原样透传远端命令的进程退出码**。

| 参数 | 说明 |
| :--- | :--- |
| `<COMMAND>...` | 要在远端执行的命令与参数（建议用 `--` 分隔以防命令自身带 `-` 选项被本地解析） |
| `--sn <SN>` | 指定目标开发机构建号 |
| `-R, --repo <OWNER/REPO>` | 指定目标仓库 |
| `-b, --branch <BRANCH>` | 指定目标分支 |
| `-w, --workdir <DIR>` | 远端执行目录（默认：`/workspace`） |
| `-a, --auto-start` | 无运行中开发机时自动拉起（别名 `--up`） |
| `-P, --profile <PROFILE>` | 自动拉起时应用的预设 Profile（传入 `-P` 自动开启 `--auto-start`） |
| `--sync` | 执行命令前，自动将本地工作区未忽略改动增量热同步至远端 `/workspace` |
| `-e, --env <KEY=VAL>` | 在远端命令执行前 `export` 环境变量（可重复传入） |
| `--stop-after` | 命令执行完毕（无论成功或失败）后自动调用 `POST /workspace/stop` 停止开发机以节省配额 |
| `--tty` | 为远端交互式程序（如 `htop`、`ipython`、`bash`）分配伪终端（`ssh -t`） |

#### 实战范式：本地轻量编辑 + 云端 64 核 / L40 GPU 算力借用

```bash
# 本地改完代码无需 git commit/push：一键自动拉起（或复用）64 核云端机器 -> 增量同步本地改动 -> 跑全量测试
cnb ws exec -P rust-64c --sync -- cargo test --workspace --all-targets

# 一次性批处理跑完即停：借用 L40 GPU 跑完微调/基准测试脚本后自动关机省配额
cnb ws exec -P llm-l40 --sync --stop-after -e CUDA_VISIBLE_DEVICES=0 -- python scripts/bench.py

# 启动远端交互式 TUI 工具
cnb ws exec --tty -- htop
```

> **AI Agent 集成提示**：`cnb mcp` 原生内置了 `cnb_ws_sync` 与 `cnb_ws_exec` 工具，Claude Code、Cursor、CodeBuddy、Antigravity 等本地 AI Agent 可直接通过 MCP 调用上述能力借用云端算力跑测试（详见 [AI / NPC 与 MCP 指南](./ai-npc-and-mcp.md)）。

---

### 5.3 `cnb ws sync` 与 `cnb ws cp`：增量工作区热同步与文件传输

#### `cnb ws sync`：`.gitignore` 感知的工作区增量热同步

将本地代码树（含已追踪修改与未追踪的新增文件，自动排除 `.git` 目录与 `.gitignore` 忽略项）高速增量同步至远端开发机：

| 参数 | 说明 |
| :--- | :--- |
| `[SN]` | 目标开发机构建号 |
| `-R, --repo` / `-b, --branch` | 指定目标仓库与分支 |
| `-a, --auto-start` / `-P, --profile` | 无运行中环境时按需自动拉起（别名 `--up`） |
| `-s, --source <DIR>` | 本地源目录（默认取当前 Git 仓库根目录，非 Git 目录取当前工作目录） |
| `-d, --dest <DIR>` | 远端目标目录（默认：`/workspace`） |
| `-n, --dry-run` | 仅预览将要同步的文件列表，不修改远端文件系统 |
| `--delete` | 删除远端存在而本地不存在的多余文件（`rsync --delete`） |
| `-x, --exclude <PATTERN>` | 额外排除匹配路径或通配符模式的文件/目录（可重复传入） |

**双引擎自动降级机制**：
1. **首选 `rsync` 引擎**：执行 `rsync -az --filter=':- .gitignore' --exclude=.git` over SSH，仅传输变化的字节块，毫秒级完成同步。
2. **自动无缝降级 `git ls-files + tar` 引擎**：若本地机器或远端极简自定义容器镜像未安装 `rsync`（例如 `rsync` 返回退出码 `12`/`127`），CLI 会自动回退为 `git ls-files -co --exclude-standard -z | tar --null -T - -czf - | ssh ... "mkdir -p '/workspace' && tar -xzf - -C '/workspace'"`（macOS 下自动设置 `COPYFILE_DISABLE=1` 抑制 `._*` AppleDouble 扩展属性文件）。

```bash
# 先预览本次将同步哪些文件
cnb ws sync -n

# 排除本地数据集目录并将改动增量同步至远端 /workspace
cnb ws sync -x "datasets/*" -x "*.onnx"
```

#### `cnb ws cp`：双向文件与目录拷贝

基于 `scp` 在本地磁盘与远端容器之间双向拷贝构建产物、模型权重或日志。远端路径统一加 **`remote:`** 前缀：

* **相对路径自动锚定 `/workspace`**：`remote:` 或 `remote:.` 解析为 `/workspace`；`remote:target/release/cnb` 解析为 `/workspace/target/release/cnb`。
* **绝对路径与主目录保持原样**：`remote:/var/log/app.log` 或 `remote:~/.bashrc` 直接按原路径访问。

| 参数 | 说明 |
| :--- | :--- |
| `<SOURCES>... <DEST>` | 源路径（可多个）与目标路径；传输方向必须明确（本地 → `remote:...` 或 `remote:...` → 本地） |
| `--sn <SN>` / `-R` / `-b` | 指定目标开发机 |
| `-a, --auto-start` / `-P, --profile` | 无运行中环境时自动拉起 |
| `-r, --recursive` | 递归拷贝整个目录（`scp -r`） |

```bash
# 将云端 64 核机器编译好的二进制拉回本地当前目录
cnb ws cp remote:target/release/cnb ./cnb-linux-amd64

# 将本地测试夹具目录递归上传到远端 /workspace/fixtures
cnb ws cp -r ./fixtures remote:fixtures
```

---

### 5.4 `cnb ws open` 与 `cnb ws code`：全量 16 种 IDE / WebIDE 唤起

#### `cnb ws open` 参数

| 参数 | 说明 |
| :--- | :--- |
| `[SN]` | 目标开发机构建号 |
| `-R, --repo` / `-b, --branch` | 指定目标仓库与分支 |
| `-a, --auto-start` / `-P, --profile` | 无运行中环境时自动拉起（若未传 `-i` 且 Profile 中配置了 `ide`，优先采用 Profile 的偏好 IDE） |
| `-i, --ide <IDE>` | 要打开的客户端目标（省略时默认为 `web`） |
| `--jetbrains-ide <PRODUCT>` | 使用 JetBrains Gateway 时指定产品（如 `goland`、`idea`、`rustrover`、`pycharm`） |
| `-n, --print-only` | 仅在终端打印解析后的 URI Scheme / URL 而不调用系统打开（别名 `--no-browser`） |

#### `cnb ws code`（VS Code 快捷命令）参数

默认直接唤起桌面版 **VS Code**（`vscode://`），支持 `--insiders` 切换 **VS Code Insiders**（`vscode-insiders://`）、`-w/--web` 切换浏览器 **WebIDE**，以及 `-n/--print-only`、`-a/--auto-start`、`-P/--profile`、`-b/--branch`。

#### 全部 16 种 `--ide` 目标对照表

| `--ide` 取值（及支持的别名） | 打开目标 | 对应 `WorkspaceDetailResult` 字段 | 是否要求容器安装 `openssh-server` |
| :--- | :--- | :--- | :--- |
| `web`（`webide`、`browser`，默认） | 浏览器 WebIDE (`code-server`) | `webide`（回退 `jumpUrl`） | 否 |
| `vscode`（`code`、`vs-code`） | VS Code 桌面客户端 | `vscode` | **是** |
| `vscode-insiders`（`insiders`、`code-insiders`） | VS Code Insiders 预览版 | `vscode-insiders` | **是** |
| `cursor` | Cursor 客户端 | `cursor` | **是** |
| `windsurf` | Windsurf 客户端 | `windsurf` | **是** |
| `windsurf-next` | Windsurf Next 预览版 | `windsurf-next` | **是** |
| `zed` | Zed 客户端（原生 SSH 远程） | `zed` | **是** |
| `antigravity`（`agy`） | Antigravity 客户端 | `antigravity` | **是** |
| `codebuddy`（`codebuddy-intl`） | CodeBuddy 国际版桌面客户端 | `codebuddy` | **是** |
| `codebuddycn`（`codebuddy-cn`） | CodeBuddy 国内版桌面客户端 | `codebuddycn` | **是** |
| `codebuddyweb`（`codebuddy-web`） | CodeBuddy Web 浏览器版 | `codebuddyweb` | 否（需安装 `@tencent-ai/codebuddy-code`） |
| `trae` | Trae 国际版客户端 | `trae` | **是** |
| `trae-cn`（`traecn`） | Trae 国内版客户端 | `trae-cn` | **是** |
| `qoder` | Qoder 客户端 | `qoder` | **是** |
| `jetbrains`（`gateway`，或直接传产品名如 `goland`、`rustrover`） | JetBrains Gateway 远程开发 | `jetbrains.<product>` | **是**（且镜像 `/ide_cnb` 目录需解压对应 IDE） |
| `jump`（`jumpurl`、`portal`） | CNB 网页端 IDE 入口选择页 | `jumpUrl`（回退 `webide`） | 否 |

**支持的 JetBrains 产品标识（`--jetbrains-ide <PRODUCT>` 或直接 `--ide <PRODUCT>`）**：
`idea`（`intellij`、`ideaiu`）、`goland`、`pycharm`、`webstorm`、`phpstorm`、`rubymine`、`clion`、`rustrover`、`rider`。

#### 自定义镜像前置要求提醒

1. **桌面 Remote-SSH 客户端与 SSH/Exec/Sync**：自定义 `.ide/Dockerfile` 必须预装 **`openssh-server`**（例如 Debian/Ubuntu 系执行 `apt-get update && apt-get install -y openssh-server`，Alpine 系执行 `apk add openssh-server`）。若镜像未安装 `openssh-server`，CLI 会给出明确诊断提示，并引导使用 `cnb ws open --ide web` 或 `cnb ws code --web`。
2. **JetBrains Gateway**：除本地安装 JetBrains Gateway 且镜像安装 `openssh-server` 外，还必须在 `.ide/Dockerfile` 中创建 **`/ide_cnb`** 目录并将 Linux 版 JetBrains IDE 发行包解压至 `/ide_cnb` 下，平台才会自动识别并生成 `jetbrains` Gateway URI。

```bash
# 用 Cursor 打开当前分支开发机（未启动则自动拉起）
cnb ws open -a --ide cursor

# 用 JetBrains Gateway 打开远端 RustRover
cnb ws open --ide jetbrains --jetbrains-ide rustrover

# 仅打印 Antigravity 连接 URI Scheme（支持搭配 --json）
cnb ws open --ide antigravity -n
```

---

### 5.5 `cnb ws ports`：本地 SSH 端口转发与 `.cnb.run` 公网预览

在云端开发机启动 Web 服务、API 后端或前端热更新服务后，可通过以下两种方式在本地访问：

#### 方式一：`cnb ws ports forward`（安全 SSH 本地端口隧道）

底层执行 `ssh -N -o ExitOnForwardFailure=yes -L <bind>:<local>:127.0.0.1:<remote>`，支持一次同时转发多个端口，无需将服务暴露至公网（即使远端服务仅监听 `127.0.0.1` 亦可正常访问）：

| 参数 | 说明 |
| :--- | :--- |
| `<REMOTE[:LOCAL]>...` | 端口映射列表：`3000` 等价于远端 `3000` → 本地 `3000`；`8080:9000` 表示远端 `8080` → 本地 `9000` |
| `--all-interfaces` | 本地监听 `0.0.0.0`（允许局域网设备访问），默认仅绑定 `127.0.0.1` |
| `--sn <SN>` / `-R` / `-b` / `-a` / `-P` | 目标开发机选择与自动启动选项 |

```bash
# 同时把远端 3000 转发到本地 3000、远端 8080 转发到本地 18080（按 Ctrl-C 停止）
cnb ws ports forward 3000 8080:18080
```

#### 方式二：`cnb ws ports preview`（生成 `.cnb.run` 公网业务预览地址）

通过 SSH 读取容器内平台注入的 `CNB_VSCODE_PROXY_URI` 环境变量（形如 `https://fjisdofi21-{{port}}.cnb.run`；当镜像无 SSH 时自动从 `webide` 域名推导），将 `{{port}}` 替换为目标端口号并输出公网 HTTPS 预览 URL：

| 参数 | 说明 |
| :--- | :--- |
| `<PORT>` | 远端业务服务监听端口（`1..=65535`） |
| `-o, --open` | 生成预览 URL 后立即在本地浏览器中打开 |
| `--sn <SN>` / `-R` / `-b` / `-a` / `-P` | 目标开发机选择与自动启动选项 |

> **重要注意事项**：使用 `.cnb.run` 公网业务预览时，**远端开发机内的服务必须绑定在 `0.0.0.0:<PORT>` 上**（例如 `vite --host 0.0.0.0`、`uvicorn app:app --host 0.0.0.0`）。若服务仅监听 `127.0.0.1` 或 `localhost`，CNB 边缘反向代理网关将无法连通并返回 502（此场景可改用 `cnb ws ports forward`）。

```bash
# 获取远端 5173 端口的公网预览 URL 并直接在浏览器打开
cnb ws ports preview 5173 --open
```

---

## 6. 自动回收策略、代码备份与文件漫游

理解 CNB 平台的资源回收与数据持久化边界，可以确保使用云端开发机时既节省核时额度又绝不丢代码：

### 6.1 自动回收三条规则

1. **无心跳闲置回收（默认 10 分钟）**：
   * 开发机创建完成后，若 **10 分钟**内未进入 WebIDE 页面且无活跃 SSH 连接；或关闭 WebIDE / 断开 SSH 后超过 **10 分钟**无活动连接，系统自动回收环境。
   * 如需运行后台长耗时任务或延长离线保留窗口，启动时传入 `--keep-alive 2h`（或在 Profile 中配置 `keep_alive`）。
2. **单次最大保持时间（默认 18 小时）**：持续保持活跃连接时，单次环境最长运行 **18 小时**（具体上限以集群动态管控为准）。
3. **环境不过夜策略**：当单次累计使用时长**超过 8 小时**，且系统时间处于**凌晨 04:00 至 06:00** 期间，平台将执行强制回收。

### 6.2 工作区未提交代码备份（File Keeper）

* **备份范围**：环境正常停止（`cnb ws stop`）或被平台自动回收时，系统自动打包 `/workspace` 目录内的 **Git stash**、**未 push 的本地 commit**，以及**未被 `.gitignore` 忽略的工作区/暂存区改动与未追踪新文件**；运行期间每 **5 分钟**还会额外生成一份定时备份归档（可在网页端「我的云原生开发」列表手动下载）。
* **容量上限（100 MB）**：单个文件或单份 diff 超过 **100 MB** 会被自动过滤；若备份压缩包总体积超过 **100 MB** 则不会执行备份（大体积数据集、模型权重或构建产物请务必加入 `.gitignore` 或挂载至 `--cache-volume`）。
* **单次恢复与覆盖语义**：
  * 每个用户在每个分支保留最新一份用于自动恢复的代码备份（同一用户在同一分支并发开启多台开发机时，后销毁的备份会覆盖先销毁的；推荐一人一分支开发）。
  * 当同一用户在该分支再次运行 `cnb ws up` 或 `cnb ws rebuild` 时，平台基于分支最新代码启动并自动下载恢复备份；**恢复成功后该份远端恢复备份即被消费清理**（列表记录的 `restore_id` 随之填入新流水线 ID）。
  * **高危提醒**：**删除 Git 分支**会连带永久删除该分支下所有用户的未提交代码备份且无法找回；删除分支前请务必确认改动已提交推送。

### 6.3 非工作区个人配置漫游（File Roaming）

工作区 `/workspace` 以外的个人工具配置走**跨项目、跨环境持久保留**的文件漫游机制（恢复后远端漫游副本不会销毁，供所有仓库后续新建环境持续复用）：

* **默认漫游路径**（`~` 通常为 `/root`）：
  * `~/.gitconfig`（若自定义镜像已预置该文件则跳过漫游，建议自定义镜像写 `/etc/gitconfig`）
  * `~/.local/share/code-server/User/settings.json`、`keybindings.json`、`snippets/*`
* **自定义漫游路径**：可在 CNB 网页端「个人设置 → 云原生开发」中配置绝对路径或 Glob（例如 `/root/.bashrc`、`/root/.config/`、`/root/.cnb/.env.local`）。
* **退出方式注意**：漫游与未提交代码备份均在环境正常销毁流程中提取保存。**切勿在容器内执行 `kill 1` 强杀主进程**，日常关闭请始终使用 `cnb ws stop`（或 `cnb ws exec --stop-after`）。

---

## 延伸阅读

* [认证、多站点凭据与 `~/.cnb/config.yml` 配置详解](./auth-and-config.md)
* [全量命令参考手册（仓库 / PR / Issue / 流水线 / 组织 / API）](./commands-reference.md)
* [AI 对话、NPC 触发与原生 Rust MCP Server（让本地 AI Agent 借用云端开发机算力）](./ai-npc-and-mcp.md)
* [JSON / `--jq` / Go Template 输出引擎与 CI/CD 自动化脚本指南](./scripting-and-automation.md)
