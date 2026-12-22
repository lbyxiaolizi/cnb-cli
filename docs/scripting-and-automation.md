# 脚本、结构化输出与 CI/CD 自动化指南

[返回主文档](../README.md) · [文档中心](./README.md) · [认证与配置](./auth-and-config.md) · [云原生开发机](./workspaces.md) · [命令参考手册](./commands-reference.md) · [AI / NPC / MCP](./ai-npc-and-mcp.md)

---

`cnb` 从底层设计上同时面向**人类交互终端**与**自动化脚本 / CI 流水线 / AI Agent**：

- **零外部依赖输出三剑客**：内置字段投影 `--json`、纯 Rust 编译期嵌入的 `jaq` 引擎 `-q / --jq`，以及兼容 `gh` 的 Go 模板引擎 `-t / --template`，无需在容器或精简 CI 镜像中额外安装 `jq`。
- **严格的 stdout / stderr 分离**：结构化输出模式下，`stdout` 仅输出纯净的数据文档（空列表稳定输出 `[]`），所有进度提示与诊断日志均写入 `stderr`。
- **非交互安全承诺**：当检测到非 TTY（管道、CI、Agent 子进程）时，绝不挂起等待键盘输入，配合语义化稳定退出码让脚本分支判断清晰可靠。

---

## 目录

1. [输出格式化三剑客：`--json`、`--jq`、`--template`](#1-输出格式化三剑客--json--jq--template)
   - [1.1 `--json [<FIELDS>]`：JSON 输出与字段投影](#11---json-fieldsjson-输出与字段投影)
   - [1.2 `-q, --jq <EXPR>`：内置纯 Rust jq 过滤引擎](#12--q---jq-expr内置纯-rust-jq-过滤引擎)
   - [1.3 `-t, --template <TEMPLATE>`：Go 模板渲染与内置函数](#13--t---template-templatego-模板渲染与内置函数)
2. [分页控制：`-L / --limit` 与 `--paginate`](#2-分页控制-l----limit-与---paginate)
3. [TTY 交互模式与非交互流水线行为](#3-tty-交互模式与非交互流水线行为)
4. [稳定退出码契约（Exit Codes）](#4-稳定退出码契约exit-codes)
5. [CI/CD 与云端算力自动化实战配方](#5-cicd-与云端算力自动化实战配方)

---

## 1. 输出格式化三剑客：`--json`、`--jq`、`--template`

所有查询类命令（以及大部分创建/变更命令，如 `cnb pr create`、`cnb ws create`、`cnb run rerun`、`cnb npc run`、`cnb ai chat`）均内置统一的 `OutputArgs`。

### 1.1 `--json [<FIELDS>]`：JSON 输出与字段投影

`--json` 支持以下四种用法：

#### 1）完整 JSON 输出（不带字段参数）

直接传入裸 `--json` 会将 API 返回的模型序列化为 JSON（省略值为 `null` 的可选字段；TTY 下格式化缩进，非 TTY 下输出紧凑单行 JSON）。参数解析器将 `--json [<FIELDS>]` 限定为最多消费 `1` 个逗号分隔参数（`num_args = 0..=1`），因此传入 `--json number,title 42` 时不会吞噬后续的位置参数 `42`（若使用裸 `--json`，请置于位置参数之后、其他 `-` 选项之前，或用 `--` 分隔）。也可通过环境变量 `CNB_FORMAT=json` 或 `~/.cnb/config.yml` 中的 `format: json` 将默认输出切换为 JSON：

```bash
# 输出完整 JSON（推荐将裸 --json 放在位置参数之后，或紧跟其他选项）
cnb pr view 42 --json
cnb pr view --json -R my-org/my-repo 42

# 带逗号分隔字段列表时，仅消费 1 个字段参数，后续位置参数 42 正常解析为 PR 编号
cnb pr view --json number,title 42
```

#### 2）指定字段白名单（逗号分隔，保留声明顺序）

```bash
cnb pr list --json number,title,state
```

输出示例：

```json
[
  {
    "number": "42",
    "title": "feat: add workspace incremental sync",
    "state": "open"
  }
]
```

#### 3）点号嵌套路径提取（`a.b.c`）

支持通过 `.` 直接深入嵌套对象提取深层属性，生成的 JSON 对象以该点号路径作为键名（路径不存在时填充 `null`）：

```bash
cnb pr list --json number,title,author.username,head.ref
```

输出示例：

```json
[
  {
    "number": "42",
    "title": "feat: add workspace incremental sync",
    "author.username": "alice",
    "head.ref": "feat/ws-sync"
  }
]
```

#### 4）`-field` 字段排除（黑名单脱敏/瘦身）

当字段以 `-` 开头（且未混用正向白名单字段）时，`cnb` 会保留完整对象并剔除指定的大体积或无关字段：

```bash
# 导出议题完整字段，但剔除大段正文 body 与冗余 assignees
cnb issue list --json -body,-assignees
```

---

### 1.2 `-q, --jq <EXPR>`：内置纯 Rust jq 过滤引擎

`cnb` 内嵌纯 Rust 实现的 `jaq`（兼容 `jq` 核心语法与标准函数库），即使在没有任何外部工具的 `scratch` / `distroless` / `alpine` 容器中也能开箱执行复杂 JSON 查询。

#### 核心行为规则

1. **自动开启 JSON 模式**：传入 `-q / --jq` 时无需重复写 `--json`（当然也可以先用 `--json a,b` 投影瘦身，再交给 `-q` 处理）。
2. **`jq -r`（Raw Output）直出语义**：
   - 若表达式求值结果为**字符串**，直接输出无引号的原始文本（每条结果占一行），可直接赋值给 Shell 变量或传给 `xargs`；
   - 若求值结果为**数字、布尔值、数组或对象**，则每行输出紧凑单行 JSON。
3. **`cnb api` 参数一致**：在 `cnb api` 中，`-q / --jq <EXPR>` 同样用于 jq 过滤，URL 查询参数使用 **`-Q / --query <KEY=VALUE>`**。

#### 常用 `--jq` 实战速查

```bash
# 1. 提取单个标量（无引号，直接用于 Shell 变量赋值）
LATEST_TAG=$(cnb release latest -q '.tag_name')

# 2. 按条件筛选并格式化为 TSV（制表符分隔）供 awk / while read 消费
cnb pr list -q '.[] | select(.is_wip != true) | "\(.number)\t\(.author.username)\t\(.title)"'

# 3. 统计当前运行中的云原生开发机数量
cnb ws list --status running -q '.list | length'

# 4. 查找当前仓库 main 分支正在运行的开发机 SN
cnb ws list -q '.list[] | select(.status == "running" and .branch == "main") | .sn'

# 5. 在 cnb api 中结合 -Q（查询参数）与 -q（响应过滤）
cnb api /user/issues -Q state=open -Q page_size=50 -q '.[].title'
```

---

### 1.3 `-t, --template <TEMPLATE>`：Go 模板渲染与内置函数

当你需要生成自定义表格、Markdown 报表或带终端状态着色的摘要时，可使用 `-t / --template`（可单独使用，或与 `--json <FIELDS>` 配合使用）。

#### 支持的控制流与语法特性

| 语法 | 说明 |
| --- | --- |
| `{{.field}}` / `{{.a.b}}` | 读取当前作用域字段或嵌套字段 |
| `{{.}}` / `{{$}}` / `{{$.field}}` | `.` 表示当前作用域对象；`$` 始终指向根文档对象 |
| `{{range .}}...{{else}}...{{end}}` | 遍历数组；当数组为空或 `null` 时可选执行 `{{else}}` 分支 |
| `{{if .x}}...{{else}}...{{end}}` | 条件分支（`null`、`false`、`0`、`""`、空数组 `[]`、空对象 `{}` 视为假，其余为真） |
| `{{with .x}}...{{else}}...{{end}}` | 若 `.x` 为真则将内部作用域 `.` 切换为 `.x` |
| `{{- ... -}}` | 裁剪动作左侧（`{{-`）或右侧（` -}}`）相邻空白与换行符 |
| `{{"\n"}}` / `{{"\t"}}` / `` {{`raw`}} `` | 双引号转义字符串字面量（支持 `\n`, `\r`, `\t`, `\\`, `\"`）与反引号原始字符串 |

#### 内置模板辅助函数

| 函数 | 用法示例 | 行为说明 |
| --- | --- | --- |
| `autocolor` | `{{autocolor .state}}` | 按状态语义自动着色（仅在彩色终端生效）：`open`/`success`/`merged` 为绿色，`closed` 为品红，`draft`/`pending`/`running`/`waiting` 为黄色，`error`/`failure`/`failed` 为红色，`canceled`/`cancel`/`skipped` 为暗灰 |
| `color` | `{{color "cyan" .number}}` | 指定 ANSI 样式渲染文本；支持 `green`, `red`, `yellow`, `blue`, `magenta`/`purple`, `cyan`, `gray`/`grey`/`black+h`, `bold`/`default+b` |
| `timeago` | `{{timeago .updated_at}}` | 将 ISO-8601 时间戳转换为相对时间描述（如 `5m ago`、`2d ago`） |
| `join` | `{{join ", " (pluck "name" .labels)}}` | 使用指定分隔符拼接数组元素 |
| `pluck` | `{{pluck "username" .assignees}}` | 从对象数组中提取指定字段组成新数组 |
| `tablerow` | `{{tablerow .number .title (autocolor .state)}}` | 将多列按制表符对齐输出并自动换行（模板末尾可写兼容标记 `{{tablerender}}`） |

#### 模板实战示例

```bash
# 生成带状态着色与相对时间的合并请求摘要列表
cnb pr list -t '{{range .}}{{tablerow (color "bold" .number) (autocolor .state) .title (timeago .updated_at)}}{{else}}当前没有打开的合并请求{{"\n"}}{{end}}'

# 生成可直接粘贴到周报或 Release Notes 的 Markdown 变更清单
cnb pr list --state closed -L 20 -t '{{range .}}{{- if .is_merged}}- #{{.number}} {{.title}} (@{{.author.username}}){{"\n"}}{{end -}}{{end}}'

# 提取每个议题的标签名并以逗号拼接
cnb issue list -t '{{range .}}#{{.number}} [{{join "," (pluck "name" .labels)}}] {{.title}}{{"\n"}}{{end}}'
```

---

## 2. 分页控制：`-L / --limit` 与 `--paginate`

CNB 列表接口默认按页返回数据。`cnb` 提供一致的分页控制选项：

- **默认单页拉取**：未指定 `--paginate` 或 `-L / --limit` 时，大多数列表命令默认拉取首页（常见默认条数为 20 或 30 条）。
- **`-L, --limit <N>`**：指定最多获取 `N` 条记录。当 `N` 超过单页容量时，`cnb` 会自动翻页拉取（每页 `page_size=100`），并在凑满 `N` 条后立即停止请求并精确截断（对于 `cnb pr list --state merged -L 5` 等含客户端过滤的场景，会在过滤后精确凑够 5 条再截断）。
- **`--paginate`**：自动循环请求所有分页（`page=1, 2, ...`，每页 100 条），直到服务端返回不足一页或无更多数据为止，并将所有页合并为单一 JSON 数组或完整表格输出。
- **`cnb api` 分页节流**：在对底层接口执行大批量全量拉取时，可附加 `--sleep <SECONDS>` 在每两页请求之间休眠，避免触发网关限流：
  ```bash
  cnb api /my-org/my-repo/-/issues --paginate --sleep 1 -q '.[].number'
  ```

---

## 3. TTY 交互模式与非交互流水线行为

`cnb` 会自动检测 `stdin`、`stdout` 与 `stderr` 是否挂载在交互式终端（TTY）上，从而切换最得体的行为：

| 场景 | 交互式终端（TTY） | 非交互环境（管道 / CI / MCP Agent） |
| --- | --- | --- |
| **多候选目标选择**（如未传 `SN` 且同仓库存在多个运行中开发机，或多个 JetBrains IDE） | 在 `stderr` 弹出编号菜单（支持输入序号 `1..N`、回车选默认项、或输入关键字模糊过滤） | **绝不阻塞等待输入**，立即返回退出码 `2` 并提示传入显式标识符（如 `--sn` 或 `--jetbrains-ide`） |
| **危险操作确认**（如 `repo delete`、`label delete`、`release delete`、`ws delete`） | 在 `stderr` 询问 `[y/N]` | 建议显式传入 `-y / --yes`（`ws delete` 使用 `-f / --force`）明确授权执行 |
| **长文本输入**（如 `pr create`、`issue comment`、`ai chat`、`npc run`） | 支持 `--editor` 唤起 `$EDITOR` / `cfg.editor` | 支持 `-F / --body-file -`、`--prompt-file -` 或直接通过管道 `cat note.md \| cnb pr comment 42` 从 `stdin` 读取 |
| **默认表格与 JSON** | `UTF8_FULL` 彩色边框表格；`--json` 格式化缩进 | 自动输出紧凑无边框 TSV 或单行紧凑 JSON（省略 `null` 字段与表格末尾提示行） |
| **颜色与进度条** | 自动启用 ANSI 彩色表格与 `indicatif` 动态 Spinner（写往 `stderr`） | `stdout` 重定向时自动关闭 ANSI 颜色（或通过 `NO_COLOR=1`、`CLICOLOR=0`、`--no-color` 强制关闭） |

---

## 4. 稳定退出码契约（Exit Codes）

自动化脚本可根据 `$?` 精确区分失败根因（对齐 `gh` 退出码规范并针对 OpenAPI 与远程执行做了细化）：

| 退出码 | 错误类别 | 典型触发原因与处理建议 |
| --- | --- | --- |
| **`0`** | 成功 | 命令正常执行完毕 |
| **`1`** | 通用运行时错误 | 网络超时/DNS 失败（`Error::Network`）、本地文件读写错误（`Error::Io`）、响应 JSON 解码失败（`Error::Decode`） |
| **`2`** | 参数或用法错误（`Error::Usage`） | 命令行参数非法、非交互模式下缺少必填参数、未恢复备份保护拦截（缺少 `--force`）、自定义开发机镜像未安装 `openssh-server` |
| **`4`** | 认证与信任错误（`Error::Auth`） | 未登录且未设置 `CNB_TOKEN`、刷新令牌失效、或官方开发机 SSH 主机密钥指纹校验不匹配 |
| **`8`** | 平台 API 业务错误（`Error::Api`） | CNB 服务端返回 HTTP 4xx/5xx（如 `401` 令牌作用域不足、`403` 无仓库权限、`404` 资源不存在、`429` 触发限流） |
| **`130`** | 用户取消（`Error::Canceled`） | 交互式提示被中断或收到 `SIGINT`（Ctrl-C） |
| **远端透传码** | `cnb ws exec` / `cnb ws ssh` | 当通过 SSH 在远端云开发机内执行命令时，`cnb` 会 **1:1 原样透传远端进程的退出码**（如测试失败返回 `1`、命令未找到返回 `127`、信号终止返回 `128 + signal`） |

### Shell 错误分支判断示例

```bash
if output=$(cnb pr view "$PR_NUM" --json state,is_merged 2>/dev/null); then
  echo "查询成功: $output"
else
  code=$?
  case "$code" in
    4) echo "凭据无效或已过期，请检查 CNB_TOKEN" >&2; exit 4 ;;
    8) echo "API 拒绝或 PR #$PR_NUM 不存在" >&2; exit 8 ;;
    *) echo "执行异常 (exit=$code)" >&2; exit "$code" ;;
  esac
fi
```

---

## 5. CI/CD 与云端算力自动化实战配方

### 配方一：在 `.cnb.yml` 云原生构建流水线中自动回写 PR 评审报告

CNB 流水线容器会自动注入 `CNB_TOKEN`、`CNB_REPO_SLUG`、`CNB_PULL_REQUEST_IID`、`CNB_BUILD_ID` 等环境变量，`cnb` 可直接零配置调用：

```yaml
# .cnb.yml
main:
  pull_request:
    - stages:
        - name: 单元测试与覆盖率报告回写
          script: |
            cargo test --all-targets -- --nocapture | tee test-report.txt
            {
              echo "### 自动化测试通过"
              echo "- 构建流水线：\`${CNB_BUILD_ID}\`"
              echo '```text'
              tail -n 25 test-report.txt
              echo '```'
            } | cnb pr comment --body-file -
```

### 配方二：自动化发版、上传多平台产物并清理旧构建附件

```bash
#!/usr/bin/env bash
set -euo pipefail

TAG="${1:?用法: $0 <vX.Y.Z>}"

# 1. 基于当前 main 分支最新提交创建 Release（使用前序合并的 PR 自动生成发布说明）
NOTES=$(cnb pr list --state closed -L 30 \
  -t '{{range .}}{{- if .is_merged}}- {{.title}} (#{{.number}}){{"\n"}}{{end -}}{{end}}')

cnb release create "$TAG" \
  --title "Release $TAG" \
  --target main \
  --body "$NOTES" \
  --make-latest true \
  --no-editor

# 2. 上传编译产物（同名覆盖，临时预发布包可加 --ttl 30 自动过期）
for file in dist/*.tar.gz dist/*.sha256; do
  cnb release upload "$TAG" "$file" --overwrite
done

echo "已发布: $(cnb release view "$TAG" -q '.tag_name')"
```

### 配方三：从外部 CI（如 GitHub Actions / Jenkins）触发 CNB 构建并同步盯盘

在外部 CI Secrets 中配置 `CNB_TOKEN`（如为私有化实例再加 `CNB_HOST`），即可跨平台调度 CNB 流水线或 AI NPC Agent，并通过 `--exit-status` 将远端构建成败映射为本地 Job 状态：

```bash
#!/usr/bin/env bash
set -euo pipefail

export CNB_TOKEN="${CNB_TOKEN:?需注入 CNB_TOKEN}"
REPO="my-org/backend-service"

# 触发自定义构建事件并提取构建序列号 SN
SN=$(cnb run rerun -R "$REPO" \
  -b main \
  -e api_trigger_nightly \
  --env BENCHMARK_SUITE=full \
  -q '.sn')

echo "已触发云端流水线: $SN"

# 实时轮询直到结束；若远端流水线失败则以非零状态码退出并打印失败日志
if ! cnb run watch "$SN" -R "$REPO" --interval 5 --timeout 1800 --exit-status; then
  echo "构建失败，拉取错误日志：" >&2
  cnb run logs "$SN" -R "$REPO" >&2
  exit 1
fi

# 若流水线中使用了 AI 能力，可一键审计本次构建的 AI Token 消耗
cnb ai audit "$SN" -R "$REPO"
```

### 配方四：按需借用云端 64 核 / GPU 算力（跑完即停，零闲置浪费）

结合 `cnb ws profile` 与 `cnb ws exec --up --sync --stop-after`，本地脚本或低配笔记本可以把重度编译/模型推理任务无缝卸载到云端高配节点，**无论命令成功还是失败都会在结束后自动调用 `POST /workspace/stop` 释放计费算力**：

```bash
#!/usr/bin/env bash
set -euo pipefail

# 首次保存一个 32 核 + Rust CoW 缓存卷预设（仅写本地 ~/.cnb/config.yml）
cnb ws profile save rust-32c \
  --cpus 32 \
  --cache-volume /root/.cargo/registry:cow \
  --cache-volume /workspace/target:cow

# 自动拉起（或复用）云开发机 -> 增量同步本地未提交修改 -> 远端 32 核编译测试 -> 跑完自动停机！
cnb ws exec -P rust-32c --up --sync --stop-after -e RUSTFLAGS="-D warnings" -- \
  cargo test --release --all-targets
```

---

## 延伸阅读

- [命令参考手册](./commands-reference.md)
- [云原生开发机与四层镜像复用深度指南](./workspaces.md)
- [AI 对话、NPC 调度与原生 MCP Server 指南](./ai-npc-and-mcp.md)
- [认证、多域名凭据与配置指南](./auth-and-config.md)
