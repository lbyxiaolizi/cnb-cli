# cnb-cli

English | [简体中文](./README.md)

A `gh`-style command line interface for [CNB](https://cnb.cool) (cnb.cool), written in Rust — with first-class **Cloud-Native Workspace orchestration**, **4-Layer Docker Image Reuse**, **NPC / AI RAG workflows**, and a zero-Node **native stdio MCP Server**.

Work with repositories, merge requests, issues, releases, pipelines, cloud-native dev machines, organizations, and AI agents without leaving the terminal. Repositories and branches resolve automatically from your local git checkout.

```console
$ cd my-project
$ cnb status
$ cnb pr list --state open -q '.[] | "\(.number)\t\(.title)"'
$ cnb ws up --cpus 32 --gpu --cache-volume /root/.cargo:cow --ssh
$ cnb ws exec --sync -- cargo test --all-targets
$ cnb ai chat "explain the workspace lifecycle" --kb
```

## Documentation Index

| Document | Description |
| --- | --- |
| [Documentation Hub (`docs/README.md`)](./docs/README.md) | Reading paths, core CNB concepts, coexistence with `@cnbcool/cnb-cli`, and troubleshooting FAQ |
| [Authentication & Configuration (`docs/auth-and-config.md`)](./docs/auth-and-config.md) | OAuth2 device flow, multi-host `~/.cnb/token`, `cnb git-credential` host allowlist, `config.yml`, env vars, and private deployments |
| [Cloud-Native Workspaces (`docs/workspaces.md`)](./docs/workspaces.md) | Workspace lifecycle, dynamic CPU/ARM64/GPU compute, 4-Layer Docker Image Reuse, SSH/Exec/Sync/CP, 16 IDE targets, and port forwarding/preview |
| [Commands Reference (`docs/commands-reference.md`)](./docs/commands-reference.md) | Full reference for global flags, `status`, `repo`, `pr`/`co`, `issue`/`label`, `release`, `run`, `org`, `user`, `search`, `browse`, `api`, and `completion` |
| [AI, NPC & MCP Server (`docs/ai-npc-and-mcp.md`)](./docs/ai-npc-and-mcp.md) | `cnb npc` tasks & observability, `cnb ai` RAG chat & build token audit, and the native 8-tool stdio `cnb mcp` server |
| [Scripting & Automation (`docs/scripting-and-automation.md`)](./docs/scripting-and-automation.md) | `--json`, embedded `--jq`, Go `--template` helpers, pagination, exit codes, and CI/CD pipeline recipes |

## Install

### 1. Homebrew (`macOS` / `Linux`)

Install the prebuilt binary together with `bash`, `zsh`, and `fish` shell completions via the official [`lbyxiaolizi/homebrew-lbyxiaolizi`](https://github.com/lbyxiaolizi/homebrew-lbyxiaolizi) tap (`macOS` Apple Silicon / Intel & `Linux` x86_64 / ARM64):

```bash
# Direct one-liner (the `lbyxiaolizi/lbyxiaolizi/cnb-cli` alias works identically)
brew install lbyxiaolizi/lbyxiaolizi/cnb

# Or tap first, then install
brew tap lbyxiaolizi/lbyxiaolizi && brew install cnb

# Upgrade to the latest release / build from latest `main`
brew update && brew upgrade cnb
brew install --HEAD lbyxiaolizi/lbyxiaolizi/cnb
```

> **Tip (Homebrew 7+)**: If `brew` prompts `Refusing to load formula ... from untrusted tap lbyxiaolizi/lbyxiaolizi`, run `brew trust --tap lbyxiaolizi/lbyxiaolizi` before installing.

### 2. Prebuilt Release Archives

Every release publishes prebuilt binaries and SHA-256 checksums across GitHub Releases and CNB Releases (bundling `cnb`/`cnb.exe`, `LICENSE`, bilingual READMEs, and `completions/` for all 5 shells, plus a combined `SHA256SUMS.txt` on GitHub Releases):

| Platform | Target Triple | Archive | Channel |
| --- | --- | --- | --- |
| Linux x86_64 (static `musl`) | `x86_64-unknown-linux-musl` | `.tar.gz` + `.sha256` | GitHub Releases & CNB Releases |
| Linux ARM64 (static `musl`) | `aarch64-unknown-linux-musl` | `.tar.gz` + `.sha256` | GitHub Releases & CNB Releases |
| macOS Apple Silicon | `aarch64-apple-darwin` | `.tar.gz` + `.sha256` | GitHub Releases & CNB Releases |
| macOS Intel (x86_64) | `x86_64-apple-darwin` | `.tar.gz` + `.sha256` | GitHub Releases & CNB Releases |
| Windows x86_64 (MSVC / GNU) | `x86_64-pc-windows-msvc` (GitHub)<br>`x86_64-pc-windows-gnu` (CNB) | `.zip` + `.sha256` | GitHub Releases & CNB Releases |

```bash
TAG="v0.1.0"

# Option A: Download from GitHub Releases (all 5 targets + combined SHA256SUMS.txt)
gh release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*aarch64-apple-darwin*"
shasum -a 256 -c "cnb-${TAG}-aarch64-apple-darwin.tar.gz.sha256"
tar -xzf "cnb-${TAG}-aarch64-apple-darwin.tar.gz"
sudo install -m 0755 "cnb-${TAG}-aarch64-apple-darwin/cnb" /usr/local/bin/cnb

# Option B: Download from CNB Releases (also publishes all 5 Linux / macOS / Windows targets)
cnb release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*x86_64-unknown-linux-musl*"
sha256sum -c "cnb-${TAG}-x86_64-unknown-linux-musl.tar.gz.sha256"
tar -xzf "cnb-${TAG}-x86_64-unknown-linux-musl.tar.gz"
sudo install -m 0755 "cnb-${TAG}-x86_64-unknown-linux-musl/cnb" /usr/local/bin/cnb
cnb --version
```

### 3. Multi-Arch Docker Image (`linux/amd64` & `linux/arm64`)

Prebuilt Alpine image bundling `cnb`, `git`, `openssh-client`, `rsync`, and `ca-certificates`:

```bash
docker run --rm -e CNB_TOKEN="$CNB_TOKEN" \
  docker.cnb.cool/lbyxiaolizi/cnb-cli:latest status
```

### 4. Build from Source

Requires **Rust 1.85+** (edition 2024):

```bash
cargo install --path .        # install `cnb` into ~/.cargo/bin
cargo build --release         # optimized LTO + stripped binary at target/release/cnb
```

## Getting started

```bash
cnb auth login       # OAuth2 device flow, opens a browser
cnb auth status      # verify account, token source, expiry & scopes
```

In CI or headless environments, set an access token via environment variable:

```bash
export CNB_TOKEN=<your access token>
cnb status
```

### Git credentials

CNB git remotes authenticate over HTTPS with the username `cnb` and your access token (git remotes do not use SSH; cloud workspaces do). Register the built-in host-verified credential helper:

```bash
cnb auth login
git config --global credential.https://cnb.cool.helper "!cnb git-credential"
git config --global credential.https://cnb.cool.useHttpPath true
```

`cnb git-credential` strictly validates the target hostname against your configured/authenticated CNB hosts so `CNB_TOKEN` is never leaked to third-party domains.

## Commands

| Command | Aliases | Description |
| --- | --- | --- |
| `cnb auth` | | `login`, `logout`, `status`, `refresh`, `token` (bare `cnb auth` defaults to `status`) |
| `cnb status` | | Cross-repository dashboard of running cloud workspaces & open issues |
| `cnb workspace` | `ws`, `cs`, `dev`, `codespace` | Cloud-native dev environments: `list` (`ls`), `view` (`info`), `create` (`up`/`start`), `stop`, `rebuild`, `delete` (`rm`/`remove`), `logs`, `ssh`, `exec` (`run`), `sync`, `cp`, `open`, `code`, `ports`, `image`, `profile` |
| `cnb repo` | | `view`, `create`, `edit`, `delete`, `list`, `clone`, `fork`, `branch`, `tag`, `commits`, `compare`, `contents`, `raw`, `download`, `label`, `members`, `protection`, `archive`, `unarchive`, `transfer`, `settings` |
| `cnb pr` | | `list`, `view`, `create`, `edit`, `close`, `reopen`, `ready`, `merge`, `comments`, `comment`, `review`, `reviews`, `checks`, `diff`, `files`, `commits`, `labels`, `assignees`, `reviewers`, `checkout` |
| `cnb co` | | Top-level shortcut for `cnb pr checkout` |
| `cnb issue` | | `list`, `view`, `create`, `edit`, `close`, `reopen`, `comments`, `comment`, `labels`, `assignees`, `status` |
| `cnb label` | | Top-level shortcut for `cnb repo label` (`list`, `create`, `update`/`edit`, `delete`) |
| `cnb release` | | `list`, `view`, `create`, `edit`, `delete`, `latest`, `download`, `upload`, `delete-asset` |
| `cnb run` | | `list`, `view`, `watch`, `logs`, `rerun`, `cancel`, `delete` |
| `cnb npc` | | Trigger and observe CNB AI NPC agents: `run` (`start`/`trigger`), `prs`, `commits`, `actions`, `search` |
| `cnb ai` | | Repository AI `chat` (`ask`, with `--kb` RAG knowledge base context) & pipeline AI token `audit` (`usage`) |
| `cnb mcp` | | Zero-Node native Rust stdio MCP Server (NDJSON & `Content-Length` framing) |
| `cnb org` | | `list`, `view`, `edit`, `delete`, `members`, `repos`, `sub-groups`, `registries`, `packages`, `settings`, `quota`, `missions`, `stars` |
| `cnb user` | | Bare `cnb user` (defaults to `view`), `view`, `whoami`, `repos`, `starred`, `followers`, `following`, `groups`, `activities`, `calendar`, `emails`, `keys`, `edit` |
| `cnb search` | | `repos`, `npc`, `trending`, `languages`, `kb` |
| `cnb browse` | | Open repo home, `--prs`, `--issues`, `--pipelines`, `--releases`, `--settings`, `--workspaces`, `-b <branch>`, `--commit <sha>`, or `#42` in a browser |
| `cnb api` | | Authenticated raw HTTP client (`-X`, `-F`, `-f`, `-H`, `-q/--query`, `-i/--include`, `--paginate`, `--json`, `--jq`, `-t/--template`) |
| `cnb config` | | Bare `cnb config` (defaults to `list`), `get`, `set`, `list`, `unset`, `path` |
| `cnb completion` | | `bash`, `zsh`, `fish`, `power-shell`, `elvish` |

## Cloud-Native Workspaces (`cnb workspace` / `cnb ws`)

CNB cloud workspaces (`services: [vscode]`) provide on-demand Linux containers up to 64 vCPUs, ARM64 nodes, and GPU accelerators without editing `.cnb.yml` by hand.

### Lifecycle & dynamic compute specs

```bash
# List running or stopped workspaces
cnb ws list
cnb ws list --status running --json

# Standard start using the repository's default .cnb.yml
cnb ws up --wait

# Dynamic compute override (auto-generates inline .cnb.yml without touching git!)
cnb ws up --cpus 32 --arch amd64 --keep-alive 4h --wait
cnb ws up --cpus 16 --arch arm64 --dind --env RUST_LOG=debug
cnb ws up --gpu          # GPU workspace (cnb:arch:amd64:gpu)
cnb ws up --gpu-l40      # L40 GPU runner tag (cnb:arch:amd64:gpu:L40)

# Inspect, view build/container logs, stop, rebuild, or clean up
cnb ws view
cnb ws logs -f
cnb ws stop
cnb ws rebuild --wait
cnb ws delete --closed   # refuses to delete un-restored backups unless --force is passed
```

### 4-Layer Docker Image Reuse

Spinning up custom CPU/ARM64/GPU workspaces stays fast and reproducible through four composable layers:

1. **Layer 1 — Auto-Inheritance & Content-Addressed Cache**:
   When `cnb ws up` generates a dynamic compute pipeline, it automatically probes and inherits your repository's `.cnb.yml` (`vscode.docker`), `.ide/Dockerfile`, `.devcontainer/devcontainer.json`, and language lockfiles (`Cargo.lock`, `package-lock.json`, `pnpm-lock.yaml`, `uv.lock`, `go.sum`, `requirements.txt`) via `docker.build` (`by` / `versionBy` hash caching), paired with `--cache-volume <PATH[:cow|rw|ro]>` (OverlayFS Copy-on-Write node volumes):
   ```bash
   cnb ws up --cpus 32 \
     --cache-by Cargo.lock \
     --cache-volume /root/.cargo:cow \
     --cache-volume /workspace/target:cow
   ```

2. **Layer 2 — Artifact Registry Discovery & Shorthands (`cnb ws image list`)**:
   Discover prebuilt Docker dev images in your organization's CNB registry and reference them with `@repo[:tag]` (`docker.cnb.cool/<owner>/<repo>/dev-env:<tag>`) or `@org/pkg[:tag]` (`docker.cnb.cool/<org>/<pkg>:<tag>`) — CNB injects registry pull credentials automatically with zero `docker login`:
   ```bash
   cnb ws image list
   cnb ws up --image @repo:latest --cpus 16
   cnb ws up --image @my-org/rust-dev:1.85
   ```

3. **Layer 3 — Cloud Pre-Build & Environment Solidification (`cnb ws image build`)**:
   Build and push `.ide/Dockerfile` (or `--dockerfile`) in the cloud to `docker.cnb.cool/<repo>/dev-env:<tag>` (or populate `docker:cache` via `--mode cache`) so every subsequent workspace boots in seconds:
   ```bash
   cnb ws image build --tag latest --wait
   cnb ws image build --dockerfile .ide/Dockerfile.gpu --tag cuda12 --wait
   ```

4. **Layer 4 — Reusable Compute + Image Profiles (`cnb ws profile`)**:
   Save combinations of image, CPU/arch/GPU specs, CoW cache volumes, and keep-alive timeout in `~/.cnb/config.yml` and reuse them across any repository:
   ```bash
   cnb ws profile save rust-heavy --cpus 32 --image @my-org/rust-dev:latest \
     --cache-volume /root/.cargo:cow --keep-alive 4h
   cnb ws profile list
   cnb ws profile show rust-heavy
   cnb ws up -P rust-heavy --ssh
   cnb ws exec -P rust-heavy --auto-start -- cargo test --release
   ```

### SSH, Remote Execution, Hot Sync, IDEs & Port Forwarding

`cnb ws` manages CNB's official SSH host key fingerprint (`SHA256:fnWZvpqd+VAIRJxaZdV1KVMFfDgcCjYrP2VSWQ68T/E`) inside `~/.cnb/known_hosts` so container rebuilds on dynamic ports never break `~/.ssh/known_hosts`.

```bash
# Interactive SSH or emit an OpenSSH Host stanza for ~/.ssh/config
cnb ws ssh
cnb ws ssh --auto-start
cnb ws ssh --config >> ~/.ssh/config

# Run remote builds/tests in /workspace, optionally syncing uncommitted files first
cnb ws exec -- cargo check --all-targets
cnb ws exec --auto-start --sync --stop-after -- pytest -n auto

# Incremental local -> remote working tree sync (rsync over SSH with git+tar fallback)
cnb ws sync
cnb ws sync --dry-run --exclude "dist/"

# Bidirectional file copy via scp (relative remote: paths resolve under /workspace)
cnb ws cp ./local.env remote:.env
cnb ws cp -r remote:target/criterion ./criterion-report

# Open in 16 desktop & web IDE targets (VS Code, Cursor, Windsurf, Zed, Antigravity,
# CodeBuddy, Trae, Qoder, JetBrains Gateway, or WebIDE)
cnb ws code
cnb ws code --insiders
cnb ws code --web
cnb ws open --ide cursor
cnb ws open --ide antigravity
cnb ws open --ide jetbrains --jetbrains-ide RustRover

# Forward remote ports to localhost or generate/open public .cnb.run preview URLs
cnb ws ports forward 3000 8080:8000
cnb ws ports preview 3000 --open
```

## AI, NPC Agents & Native MCP Server

### Workspace dashboard (`cnb status`)

```bash
cnb status
cnb status --json
```

### CNB NPC Agents (`cnb npc`)

```bash
# Trigger an NPC agent in the cloud and watch its pipeline execution
cnb npc run @CodeBuddy -p "Fix failing edge cases in parser" --work-mode --watch

# Inspect NPC-authored merge requests, commits, invocation history, or search public NPCs
cnb npc prs
cnb npc commits
cnb npc actions
cnb npc search codebuddy
```

### AI Chat & Token Audit (`cnb ai`)

```bash
# Ask questions with optional repository Knowledge Base (--kb) RAG retrieval
cnb ai chat "How are OAuth tokens refreshed and stored?" --kb

# Audit AI model token consumption for a pipeline build
cnb ai audit cnb-xxx-12345
```

### Zero-Node Native MCP Server (`cnb mcp`)

`cnb mcp` runs a pure-Rust JSON-RPC 2.0 MCP server over `stdio`, auto-detecting both newline-delimited JSON-RPC and `Content-Length` framing for seamless integration with Claude Code, CodeBuddy, Cursor, Antigravity, and Claude Desktop — with zero Node.js runtime required.

Configure in your MCP client (`mcpServers`):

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

Exposed MCP tools:
* `cnb_status` / `cnb_login` / `cnb_logout` — check auth or perform non-blocking OAuth2 device login
* `cnb_run` — invoke any `cnb` CLI subcommand safely with structured output handling
* `cnb_guide` — query embedded CNB `.cnb.yml`, workspace, 4-layer Docker caching, and CLI reference guides
* `cnb_ws_list` / `cnb_ws_sync` / `cnb_ws_exec` — let local AI coding agents sync code and run heavy builds/tests on remote CNB cloud compute

## Scripting: `--json`, `--jq`, and `--template`

Every read/list command supports `--json [fields]`, `-q / --jq <expr>` (powered by an embedded pure-Rust `jq` engine, no external `jq` binary required), `-t / --template <tpl>`, `-L / --limit <N>`, and `--paginate`:

```bash
# Built-in --jq filtering (raw strings emitted unquoted, like `gh --jq` / `jq -r`)
cnb pr list --json number,title,author -q '.[] | "#\(.number) \(.title) (@\(.author.username))"'

# Go templates with quoted literals (`"\n"`), `{{- -}}` whitespace trimming, and `tablerow`
cnb pr list --json number,title,state \
  --template '{{range .}}{{tablerow .number .title (autocolor .state)}}{{end}}'

# Raw API requests with response headers (`-i`) and `--jq`
cnb api user --jq '.username'
cnb api -i repos/OWNER/REPO/-/pulls -q state=open
```

Exit codes are stable:

| Code | Meaning |
| --- | --- |
| 0 | success |
| 1 | generic failure |
| 2 | usage error (bad flag or argument) |
| 4 | authentication error |
| 8 | API error (server rejected the request) |
| 130 | interrupted |

## Configuration

Stored in `~/.cnb/config.yml`:

```bash
cnb config set editor vim
cnb config get host
cnb config list --show-origin
cnb config path
```

| Key | Default | Description |
| --- | --- | --- |
| `host` | `cnb.cool` | CNB instance hostname |
| `browser` | auto | browser used by `cnb auth login` & `cnb browse` |
| `git_protocol` | `https` | protocol for git operations (CNB git remotes use HTTPS) |
| `editor` | `$EDITOR` | editor for issue/PR bodies |
| `pager` | auto | pager for long output |
| `no_color` | `false` | disable colour output |
| `profiles` | `{}` | saved `cnb ws profile` compute & image presets |

### Environment variables

| Variable | Description |
| --- | --- |
| `CNB_TOKEN` | access token; takes precedence over stored credentials |
| `CNB_TOKEN_FOR_CODEBUDDY` | token injected by hosted dev environments |
| `CNB_HOST` | hostname, overrides `config.yml` |
| `CNB_API_ENDPOINT` | full API base URL, e.g. `https://api.cnb.cool` |
| `CNB_REPO_SLUG` | repository slug, injected by CNB pipelines |
| `CNB_BUILD_ID` | build serial number (`SN`), injected by CNB pipelines |
| `CNB_BRANCH`, `CNB_COMMIT` | active branch & commit SHA inside CNB pipelines |
| `CNB_PULL_REQUEST_IID`, `CNB_ISSUE_NUMBER` | default PR/issue number inside CNB pipelines |
| `CNB_CONFIG_DIR` | override the `~/.cnb` state directory |
| `CNB_DEBUG` | include failing API request URLs in diagnostics |
| `NO_COLOR`, `CLICOLOR` | control colour output |

### Files

```text
~/.cnb/config.yml     # settings & workspace profiles
~/.cnb/token          # multi-host credentials (`{"auths": {"cnb.cool": ...}}`), shared with @cnbcool/cnb-cli
~/.cnb/known_hosts    # managed SSH host keys for CNB cloud workspaces
```

## Shell completion

```bash
cnb completion zsh > "${fpath[1]}/_cnb"
cnb completion bash > /etc/bash_completion.d/cnb
cnb completion fish > ~/.config/fish/completions/cnb.fish
cnb completion power-shell > cnb.ps1
cnb completion elvish > ~/.config/elvish/lib/cnb.elv
```

## Building, Testing & Automated CI / Releases

### Local Build & Verification

```bash
cargo build                              # debug binary
cargo build --release                    # optimized, stripped, LTO binary
cargo test --all-targets                 # unit + mock-server E2E integration tests
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
```

### Continuous Integration & Multi-Arch Release Pipelines

The repository ships both GitHub Actions (`.github/workflows/ci.yml` + `.github/workflows/release.yml`, 100% Node 24-native with zero Node 20 deprecation warnings) and CNB cloud-native pipelines (`.cnb.yml` + `.cnb/web_trigger.yml` + `scripts/package-release.sh`):

* **CI & Dry-Run Packaging**:
  * Every push to `main` and pull request runs `rustfmt`, `clippy -D warnings`, and full unit + E2E tests on both GitHub Actions (Linux, macOS, Windows) and CNB.
  * **GitHub 5-Target Dry-Run**: `gh workflow run release.yml -R lbyxiaolizi/cnb-cli -f dry_run=true` builds and verifies all 5 platform archives natively (`macos-latest`, `windows-latest`, Linux) without creating a GitHub Release.
  * **CNB 5-Target Dry-Run**: Click **"全平台打包预演 (Dry-Run)"** (`web_trigger_package_check`) on any branch in the CNB Web UI (verifies Linux `musl`, MinGW Windows, and `cargo-zigbuild` macOS `arm64`/`x86_64` archives).
* **Automated GitHub Releases (all 5 Linux / macOS / Windows targets + `SHA256SUMS.txt`)**:
  1. **Push a Git tag to GitHub**:
     ```bash
     git tag v0.1.0 && git push github v0.1.0
     ```
  2. **Manual `workflow_dispatch` via GitHub Actions / `gh`**:
     ```bash
     gh workflow run release.yml -R lbyxiaolizi/cnb-cli -f tag=v0.1.0 -f prerelease=false
     ```
* **Automated CNB Releases & Multi-Arch Docker Images** (coordinating native `amd64` + `arm64:v8` builders and `cargo-zigbuild` to publish all 5 platform archives + `.sha256` checksums — 10 attachments total — plus multi-arch Docker manifests at `docker.cnb.cool/lbyxiaolizi/cnb-cli:<tag>` and `:latest`):
  1. **Push a Git tag to CNB**:
     ```bash
     git tag v0.1.0 && git push origin v0.1.0
     ```
  2. **CNB Web UI Button**: On `main`, click **"发布新版本 (Release)"** (`web_trigger_release`) and enter `RELEASE_TAG` (e.g. `v0.1.0`).
  3. **CLI / API Trigger**:
     ```bash
     cnb run rerun -R lbyxiaolizi/cnb-cli -b main \
       -e api_trigger_release \
       --env RELEASE_TAG=v0.1.0 \
       --env PRE_RELEASE=false \
       --env MAKE_LATEST=true
     ```

## License

[MIT](./LICENSE)
