# 认证、凭据安全与配置管理（`cnb auth` / `cnb config` / `cnb git-credential`）

[返回文档中心首页（`docs/README.md`）](./README.md) | [返回项目中文首页（`README.md`）](../README.md)

本文档详细介绍 `cnb-cli` 的账号鉴权流程、三级令牌解析优先级、与官方 `@cnbcool/cnb-cli` 共享的多域名 `~/.cnb/token` 存储格式、`cnb git-credential` 域名白名单安全机制、`~/.cnb/config.yml` 配置体系、全量 18 个环境变量以及企业私有化部署接入方案。

---

## 1. 认证管理命令（`cnb auth`）

裸命令 `cnb auth`（不带子命令）默认等同于执行 `cnb auth status`。

| 子命令 | 用途简述 |
| --- | --- |
| `cnb auth login` | 通过 OAuth2 设备授权流（RFC 8628）或标准输入（`--with-token`）登录 CNB 实例 |
| `cnb auth status` | 在线核验当前身份、令牌来源、过期倒计时与权限域（含云原生开发机权限检查） |
| `cnb auth refresh` | 使用本地存储的 `refresh_token` 手动续期访问令牌 |
| `cnb auth logout` | 吊销远端令牌并移除本地对应域名（或全部域名）的持久化凭据 |
| `cnb auth token` | 向标准输出打印当前生效的访问令牌明文，供外部脚本集成 |

---

### 1.1 登录认证：`cnb auth login`

```text
Usage: cnb auth login [OPTIONS]
```

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `-H, --hostname <HOST>` | `cfg.host`（`cnb.cool`） | 指定要登录的 CNB 实例域名（支持自动规范化，如传入 `https://api.cnb.example.com/` 会归一为 `cnb.example.com`） |
| `--client-id <ID>` | `cnb_cli` | OAuth2 客户端 ID（默认与官方 CLI 一致） |
| `-s, --scopes <SCOPES>` | 服务端默认集合 | 额外申请的 OAuth2 权限域列表 |
| `-w, --web` | 交互终端自动开启 | 强制尝试打开系统浏览器访问设备授权页面（兼容 `gh auth login -w`） |
| `--no-browser` | `false` | 禁止自动打开浏览器，仅在终端打印授权 URL 与用户验证码（User Code），优先级高于 `--web` |
| `--with-token` | `false` | 不走浏览器设备流，直接从标准输入（`stdin`）读取现成的访问令牌并写入 `~/.cnb/token`，随后调用 `GET /user` 在线验活 |

#### OAuth2 设备授权流工作原理

1. **申请设备码**：向 `POST https://<host>/oauth2/device/auth` 发送 `client_id`（及可选 `scope`），获取 `device_code`、`user_code` 与预填验证码链接 `verification_uri_complete`。
2. **拉起浏览器**：当未指定 `--no-browser`，且显式传入 `--web` 或当前 `stdin` 与 `stderr` 均为交互式 TTY 时，按 `config.yml` 的 `browser` -> 环境变量 `$BROWSER` -> 系统默认处理器（macOS `open` / Linux `xdg-open` / Windows `start`）顺序打开授权链接。
3. **自适应退避轮询**：按服务端返回的 `interval`（默认 5 秒，限制在 `1..=60` 秒）轮询 `POST https://<host>/oauth2/token`（`grant_type=urn:ietf:params:oauth:grant-type:device_code`）。能够兼容解析 HTTP 200 与 HTTP 400 JSON 错误载荷：
   * 收到 `authorization_pending`：继续等待用户点击确认；
   * 收到 `slow_down`：严格遵循 RFC 8628 §3.5 自动将轮询间隔 **`+5s`** 退避（上限 60 秒）；
   * 授权成功后自动调用 `GET /user` 验证令牌有效性，并将用户名缓存至 `~/.cnb/token` 的 `login` 字段。

#### 常见登录示例

```bash
# 本地桌面终端交互登录默认站点（cnb.cool）
cnb auth login

# 在远程 SSH 服务器上登录：只打印链接与验证码，复制到本地浏览器打开
cnb auth login --no-browser

# 使用个人访问令牌（PAT）非交互式登录并持久化保存
echo "$MY_PAT" | cnb auth login --with-token

# 登录企业私有化 CNB 实例
cnb auth login --hostname cnb.corp.internal
```

---

### 1.2 状态与权限域诊断：`cnb auth status`

```text
Usage: cnb auth status [OPTIONS]
```

| 参数 | 说明 |
| --- | --- |
| `-H, --hostname <HOST>` | 检查指定 CNB 域名的认证状态 |
| `-t, --show-token` | 在输出中显示当前生效的令牌明文（JSON 模式下对应 `token` 字段） |
| `--offline` | 跳过在线 API 请求，仅根据本地凭据文件与环境变量做离线状态展示 |
| `--json [<FIELDS>]` | 以 JSON 输出结构化认证详情，支持按逗号分隔裁剪字段（可配合全局/环境或外部管道消费） |

#### 双端点在线自检与云原生开发机权限域预警

在默认在线模式（未传 `--offline`）下，`cnb auth status` 会依次请求：
1. `GET /user`：核验令牌是否真实有效、获取最新账号登录名（并自动刷新本地 `login` 缓存）；
2. `GET /user/token/introspect`：自省令牌的实际授权范围（`scope` / `scopes`）。

针对 [云原生开发机（`cnb workspace`）](./workspaces.md) 场景，`cnb auth status` 会自动检查以下 **3 个核心权限域前缀**（若 scope 为 `all` 或 `*` 则直接通过）：
* `account-engage`：查询个人名下跨仓库运行中/已关闭开发机列表（`/workspace/list`）
* `repo-cnb-trigger`：触发开发机启动、停止、重建与动态算力/镜像预构建流水线
* `repo-cnb-detail`：读取构建状态（`build/status/{sn}`）、SSH 连接详情（`workspace/detail/{sn}`）与阶段日志

若检测到缺失，人类可读输出中会明确打印告警行：

```console
$ cnb auth status
cnb.cool
  Logged in as: alice
  API endpoint: https://api.cnb.cool
  Token source: credential file
  Token scopes: repo-code:r, account-engage:r
  Workspace warning: token may lack scope(s): repo-cnb-trigger, repo-cnb-detail
  Expires in: 6 hours
  Credential file: /Users/alice/.cnb/token
```

使用 `--json` 时返回完整的结构化字段（`host`、`api_endpoint`、`logged_in`、`login`、`token_source`、`scopes`、`missing_workspace_scopes`、`expires_at`、`credential_file`、`token`、`verified_online`）：

```bash
cnb auth status --json
cnb auth status --json login,token_source,missing_workspace_scopes,verified_online
```

---

### 1.3 令牌自动续期与手动刷新：`cnb auth refresh`

* **自动提前续期**：对于存储在 `~/.cnb/token` 中且携带 `refresh_token` 的 OAuth2 凭据，每次运行任何需要鉴权的 `cnb` 命令（或 `cnb git-credential get`、`cnb auth token`）时，若距离 `expires_at` 不足 **60 秒**（`EXPIRY_LEEWAY_SECS`），`cnb` 会自动调用 `POST /oauth2/token`（`grant_type=refresh_token`）换取新令牌并原子更新 `~/.cnb/token`。
* **手动强制续期**：

```bash
cnb auth refresh
cnb auth refresh --hostname cnb.corp.internal
```

> 注：通过 `CNB_TOKEN` 环境变量或 `--with-token` 写入的静态个人访问令牌不包含 `refresh_token`，不会触发 OAuth2 刷新流程。

---

### 1.4 退出登录与读取令牌：`cnb auth logout` / `cnb auth token`

```bash
# 吊销当前默认主机（cnb.cool）的远端令牌（POST /oauth2/revoke，网络失败不阻塞本地清理）并从 ~/.cnb/token 移除该主机条目
cnb auth logout

# 仅登出指定私有化域名，保留 ~/.cnb/token 中其他域名的登录态
cnb auth logout --hostname cnb.corp.internal

# 一键清空 ~/.cnb/token 中所有已登录主机凭据
cnb auth logout --all

# 打印当前生效（必要时已自动刷新）的纯文本 Token，适合与 curl 或第三方工具集成
TOKEN="$(cnb auth token)"

# 若当前未登录也静默返回退出码 0（而不报退出码 4），适合条件探测脚本
cnb auth token --secure-storage
```

---

## 2. 令牌解析优先级与 `~/.cnb/token` 存储规范

### 2.1 三级令牌优先级（从高到低）

`cnb` 在解析请求令牌时严格按以下顺序匹配，命中首个非空值即停止：

1. **`CNB_TOKEN`（环境变量，`TokenSource::Env`）**：最高优先级。专为 CI/CD 流水线、临时身份切换或外部密钥注入设计；使用时不会读取或修改磁盘上的 `~/.cnb/token`。
2. **`CNB_TOKEN_FOR_CODEBUDDY`（环境变量，`TokenSource::CodeBuddy`）**：次高优先级。兼容云端托管开发环境与 CodeBuddy 容器自动注入的平台会话令牌。
3. **`~/.cnb/token`（本地凭据文件，`TokenSource::Keyring`）**：按规范化后的目标主机名检索 `auths["<host>"]`，并在即将过期时自动执行 OAuth2 刷新。

### 2.2 多域名 `~/.cnb/token` 文件结构与向下兼容

`~/.cnb/token`（可通过 `CNB_CONFIG_DIR` 覆盖父目录）采用与官方 `@cnbcool/cnb-cli@1.25+` 完全一致的多站点 `auths` JSON 结构：

```json
{
  "auths": {
    "cnb.cool": {
      "access_token": "eyJhbGci...",
      "refresh_token": "def50200...",
      "expires_at": 1800000000,
      "token_type": "bearer",
      "scope": "account-engage:rw,repo-cnb-trigger:rw,repo-cnb-detail:r",
      "platform_url": "https://cnb.cool",
      "client_id": "cnb_cli",
      "login_host": "https://cnb.cool",
      "login": "alice"
    },
    "cnb.corp.internal:8443": {
      "access_token": "pat_xxxx",
      "token_type": "bearer",
      "platform_url": "https://cnb.corp.internal:8443",
      "client_id": "cnb_cli",
      "login": "alice"
    }
  }
}
```

* **全方位向下兼容读取**：除标准多站点 `{"auths": {...}}` 外，`cnb` 还能透明读取旧版单对象平铺 JSON（`{"access_token": "...", "platform_url": "..."}`）、纯文本裸 Token 文件以及早期 `~/.cnb/token-<host>` 独立文件。
* **原子写入与 `0600` 权限保护**：每次保存或删除单个域名的凭据时，`cnb` 会在同目录创建 `.token.<pid>.tmp` 临时文件，设置 Unix 文件权限为仅当前用户可读写（`0o600`），再通过 `rename` 原子替换目标文件，同时完整保留 `auths` 中其他域名的凭据。

---

## 3. Git HTTPS 免密助手与防泄露安全模型（`cnb git-credential`）

CNB Git 远端采用 HTTPS 基本认证：用户名固定为 **`cnb`**，密码为访问令牌。`cnb` 内置了符合 Git Credential Helper 协议的隐藏命令 `cnb git-credential`（包含 `get`、`store`、`erase` 三个子动作，其中 `store` 与 `erase` 为安全空操作，令牌生命周期统一由 `cnb auth` 托管）。

### 3.1 推荐配置方式（按域名精准绑定）

```bash
git config --global credential.https://cnb.cool.helper "!cnb git-credential"
git config --global credential.https://cnb.cool.useHttpPath true
```

### 3.2 目标域名白名单校验（杜绝 `CNB_TOKEN` 向第三方泄露）

即使某个环境错误地将 `!cnb git-credential` 配置为了全局通配 helper，并且环境中导出了 `CNB_TOKEN`，`cnb git-credential get` 也会执行严格的 **双层安全拦截**：

1. **传输协议校验**：强制要求 `protocol=https`（仅在本地集成测试 `127.0.0.1` / `localhost` 下允许 `http`），拒绝明文 `http` 远端。
2. **受信任 CNB 域名白名单（`is_allowed_cnb_host`）**：请求的 `host` 规范化后**必须**命中以下任一受信任来源，否则立即以认证错误（退出码 `4`）拒绝提供凭据：
   * 官方默认域名 `cnb.cool`（含 `api.cnb.cool`）；
   * 当前生效的目标域名（`~/.cnb/config.yml` 的 `host` 或环境变量 `CNB_HOST`）；
   * 已在 `~/.cnb/token` 中完成登录认证的任意主机名；
   * 环境变量 `CNB_API_ENDPOINT` 对应的规范化主机名。

因此，针对 `github.com`、`gitlab.com` 或任意未知第三方域名的 Git 请求，**绝不会**从 `cnb git-credential` 获取到你的 `CNB_TOKEN`。

---

## 4. 配置管理（`cnb config` 与 `~/.cnb/config.yml`）

### 4.1 `cnb config` 子命令

裸命令 `cnb config` 默认等同于 `cnb config list`。

```bash
# 查看配置文件绝对路径（默认 ~/.cnb/config.yml）
cnb config path

# 列出当前所有配置项（--show-origin 额外展示值来自 config 文件还是环境变量如 env:CNB_HOST）
cnb config list
cnb config list --show-origin

# 读取单个配置键
cnb config get host
cnb config get editor

# 修改配置键并原子落盘（0600 权限）
cnb config set editor "code --wait"
cnb config set pager "less -FRX"
cnb config set no_color true

# 恢复某项配置为默认值（或移除自定义扩展键）
cnb config unset pager
cnb config unset no_color
```

> 注：`get`、`set`、`unset` 均支持可选的 `-H / --host <HOST>` 参数以保持与 `gh config` CLI 签名兼容。

### 4.2 `~/.cnb/config.yml` 字段说明与完整示例

| 键名 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `host` | 字符串 | `cnb.cool` | 默认连接的 CNB 实例域名（可被 `--host` 或 `CNB_HOST` 覆盖） |
| `browser` | 字符串（可选） | 未设置（自动） | 打开网页使用的浏览器可执行文件（高于 `$BROWSER` 环境变量） |
| `git_protocol` | 字符串 | `https` | Git 协议；CNB 仅支持 `https`（设为 `ssh` 会被校验拒绝） |
| `editor` | 字符串（可选） | 未设置 | 编辑多行正文使用的编辑器；未设置时依次回退 `$EDITOR` -> `$VISUAL` -> `vi`（Windows 为 `notepad`） |
| `pager` | 字符串（可选） | 未设置 | 查看长文件内容（如 `cnb repo contents`）时的分页器；设为空字符串或 `cat` 时直接输出 |
| `format` | 字符串（可选） | `auto` | 默认输出格式，支持 `auto`（TTY 表格 / 非 TTY TSV）、`table`、`tsv` 或 `json`（低于 `--json`/`-q` 与 `CNB_FORMAT`） |
| `no_color` | 布尔值 | `false` | 设为 `true`（支持 `true/1/yes/on`）时全局关闭终端彩色输出 |
| `profiles` | 映射表 | `{}` | 由 [`cnb ws profile save`](./workspaces.md) 维护的云原生开发机算力与镜像预设集合 |

完整 `~/.cnb/config.yml` 示例：

```yaml
host: cnb.cool
git_protocol: https
editor: vim
pager: less -FRX
no_color: false
profiles:
  rust-64c:
    image: "@my-org/rust-dev:1.85"
    volumes:
      - /root/.cargo:copy-on-write
      - /workspace/target:copy-on-write
    arch: amd64
    cpus: 64
    keep_alive: 4h
    ide: cursor
  ai-l40:
    dockerfile: .ide/Dockerfile.gpu
    cache_by:
      - uv.lock
    cpus: 16
    gpu: l40
    dind: true
    env:
      HF_HOME: /root/.cache/huggingface
```

---

## 5. 全量环境变量参考手册

`cnb-cli` 识别以下环境变量，涵盖鉴权、端点路由、CI 流水线上下文自动感知与终端行为控制：

| 环境变量 | 类别 | 优先级与行为说明 |
| --- | --- | --- |
| `CNB_TOKEN` | 鉴权凭据 | **最高优先级访问令牌**；非空时直接作为 `Bearer` 令牌发送，不读写 `~/.cnb/token`。 |
| `CNB_TOKEN_FOR_CODEBUDDY` | 鉴权凭据 | 次高优先级访问令牌（低于 `CNB_TOKEN`，高于 `~/.cnb/token`），由云端托管开发环境自动注入。 |
| `CNB_HOST` | 实例路由 | 覆盖 `config.yml` 中的 `host`（低于命令行显式 `--host <HOST>`）；`cnb mcp` 检测到该变量存在时会锁定平台域名防止跨租户漂移。 |
| `CNB_API_ENDPOINT` | 实例路由 | 显式覆盖 OpenAPI 请求基地址（例如 `https://api.cnb.cool` 或私有化网关地址）；同时作为 `cnb git-credential` 的白名单信任源并锁定 `cnb mcp` 域名。 |
| `CNB_REPO_SLUG` | 流水线上下文 | CNB 构建流水线自动注入的当前仓库路径（`OWNER/REPO`）。当未传 `-R / --repo` 时优先于本地 `.git/config` 使用。 |
| `CNB_BUILD_ID` | 流水线上下文 | CNB 流水线自动注入的当前构建流水号（`SN`）。在 `cnb run view/watch/logs/cancel/delete` 及 `cnb ai audit` 省略 `<SN>` 参数时自动作为默认目标。 |
| `CNB_BRANCH` | 流水线上下文 | CNB 流水线自动注入的当前构建分支名。在流水线内部运行 `cnb run rerun` 或 `cnb ws create` 未显式指定分支且无本地 `.git/HEAD` 时作为回退分支。 |
| `CNB_COMMIT` | 流水线上下文 | CNB 流水线自动注入的当前构建 Commit SHA，供 `cnb run rerun` 在流水线内重跑时自动继承目标提交。 |
| `CNB_PULL_REQUEST_IID` | 流水线上下文 | PR 触发的流水线中由平台注入的合并请求编号。使流水线内执行 `cnb pr view/comment/diff/checks` 或 `cnb browse pr` 无需手写编号。 |
| `CNB_ISSUE_NUMBER` | 流水线上下文 | Issue 相关触发的流水线中由平台注入的议题编号。使流水线内执行 `cnb issue view/comment/edit/close` 或 `cnb browse issue` 无需手写编号。 |
| `CNB_CONFIG_DIR` | 状态存储 | 覆盖默认的 `~/.cnb` 目录路径（影响 `config.yml`、`token`、`known_hosts`），常用于多账号完全隔离或自动化测试沙箱。 |
| `CNB_DEBUG` | 调试诊断 | 设置为任意值时，当 OpenAPI 请求返回错误（`Error::Api`），在标准错误输出额外打印完整请求 URL（配合 `--debug` 可输出每次请求方法与地址）。 |
| `CNB_FORMAT` | 终端显示 | 设置默认输出格式（`auto`、`table`、`tsv` 或 `json`）；优先级低于命令行 `--json`/`-q`，高于 `config.yml` 中的 `format`。 |
| `NO_COLOR` | 终端显示 | 遵循 [no-color.org](https://no-color.org) 规范：只要变量存在且**非空**，立即关闭彩色输出（低于命令行 `--no-color` 显式开关）。 |
| `CLICOLOR` | 终端显示 | 当设为 `CLICOLOR=0` 时关闭彩色输出。 |
| `EDITOR` / `VISUAL` | 外部工具 | 当 `config.yml` 未设置 `editor` 时，交互式编辑 Issue / PR 正文依次回退查找 `$EDITOR` -> `$VISUAL` -> `vi` / `notepad`。 |
| `BROWSER` | 外部工具 | 当 `config.yml` 未设置 `browser` 时，`cnb auth login` 与 `cnb browse` 优先调用 `$BROWSER` 打开链接，未设置时回退系统默认浏览器。 |

---

## 6. 企业私有化部署与多实例共存指南

如果你同时使用公有云 `cnb.cool` 与企业内部私有化部署的 CNB 实例（例如 `cnb.corp.internal` 或带自定义端口 `cnb.corp.internal:8443`）：

### 6.1 域名与 API 地址自动推导规则

`cnb` 会将任意传入的主机名规范化为去协议、去尾部斜杠、去 `api.` 前缀的小写 `host[:port]` 键：
* Web 与 OAuth 基地址默认推导为：`https://<host>`
* OpenAPI 基地址默认推导为：`https://api.<host>`
* 若你的私有化实例 **没有独立的 `api.` 子域名**（例如 API 直接挂载在特制网关地址上），只需设置 `CNB_API_ENDPOINT` 环境变量即可精确覆盖 API 基地址。

### 6.2 私有化接入四步曲

```bash
# 1. 登录私有化实例（与 cnb.cool 凭据并存于 ~/.cnb/token 的 auths 字段下，互不覆盖）
cnb auth login --hostname cnb.corp.internal
cnb auth status --hostname cnb.corp.internal

# 2. 为私有化域名单独注册 Git HTTPS 免密凭据助手
git config --global credential.https://cnb.corp.internal.helper "!cnb git-credential"
git config --global credential.https://cnb.corp.internal.useHttpPath true

# 3. 日常使用：
#    - 若主要在私有化环境工作，可将其设为默认 host：
cnb config set host cnb.corp.internal
#    - 或保持默认 cnb.cool，按需通过 --host / CNB_HOST 切换：
cnb --host cnb.corp.internal pr list
CNB_HOST=cnb.corp.internal cnb ws list

# 4. 在 AI IDE 中为私有化实例固定启动 MCP Server：
#    args: ["mcp", "--host", "cnb.corp.internal"]
```

> **多远端仓库自动识别**：当同一个本地 Git 仓库同时配置了 GitHub `upstream` 与私有化 CNB `origin` 多个 remote 时，`cnb` 会优先匹配 URL 主机名与当前生效 `host` 一致的 remote，确保 API 请求精准发往目标 CNB 实例。详见 [核心命令参考手册](./commands-reference.md) 与 [AI、NPC 与 MCP 指南](./ai-npc-and-mcp.md)。
