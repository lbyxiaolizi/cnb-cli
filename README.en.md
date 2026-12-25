# cnb-cli

English | [简体中文](./README.md)

A Rust command-line tool for [CNB (cnb.cool)](https://cnb.cool) modeled on GitHub CLI (`gh`). It covers repositories, merge requests, issues, releases, pipelines, cloud-native workspaces, AI/NPC workflows, and a built-in stdio MCP server. Target repositories and branches resolve automatically from your local Git checkout.

```console
$ cd my-project
$ cnb auth login
$ cnb status
$ cnb pr list --state open -q '.[] | "#\(.number)\t\(.title)"'
$ cnb ws up --cpus 32 --gpu --cache-volume /root/.cargo:cow --ssh
$ cnb ws exec --sync -- cargo test --all-targets
```

## Comparison with `@cnbcool/cnb-cli`

| Area | `cnb-cli` (this project) | Official `@cnbcool/cnb-cli` |
| --- | --- | --- |
| Runtime & distribution | Single static Rust binary; no Node.js or external `jq` required | Node.js npm package (run via `npm` or `npx`) |
| CLI ergonomics & agent-friendliness | `gh`-style 20 resource command groups (`repo`, `pr`/`co`, `issue`/`label`, `release`, `run`, `ws`, `npc`, `ai`, etc.) with automatic repo/branch inference; non-TTY calls fail fast with a usage error instead of blocking ([`src/prompt.rs`](./src/prompt.rs)) | Generated from CNB OpenAPI / Swagger definitions; infers repo and host from Git remotes |
| Output & token efficiency | `--json [FIELDS]` (nested paths, `-field` exclusion, omits `null` fields), embedded pure-Rust `--jq`, and Go `--template`; non-TTY defaults to borderless TSV or compact JSON (`CNB_FORMAT=auto\|table\|tsv\|json` and `config.yml` `format`); `cnb pr checks --log-failed` / `cnb run logs --failed` skip passing stages and fall back to Base64 full-pipeline logs; `cnb mcp` truncates oversized subprocess output to 100 KiB head/tail | Standard OpenAPI CLI output |
| Automation safety & exit codes | Stable exit codes ([`docs/scripting-and-automation.md`](./docs/scripting-and-automation.md#4-稳定退出码契约exit-codes)); `cnb ws delete` refuses to delete un-restored backups without `--force`; `cnb git-credential` restricts tokens to trusted hosts | Standard platform CLI and credential flow |
| Cloud-native workspaces & built-in MCP | Dynamic CPU/ARM64/GPU launches without editing `.cnb.yml`, 4-layer image/cache reuse, managed `~/.cnb/known_hosts` for `ssh`/`exec`/`sync`/`cp`, 16 desktop/web IDE targets, `.cnb.run` port preview, and native stdio `cnb mcp` (NDJSON and `Content-Length`) with `cnb_ws_list`, `cnb_ws_sync`, and `cnb_ws_exec` | Node.js stdio MCP server launched via `npx -y @cnbcool/cnb-cli@latest mcp` |
| Credential coexistence (`~/.cnb/token`) | Shares `~/.cnb/token` (`{"auths": {"<host>": ...}}`, `client_id: "cnb_cli"`) using atomic `0600` writes, preserving other hosts and refreshing expiring tokens | Shares the same `~/.cnb/token` envelope |

## Install

### Homebrew (macOS / Linux)

Install prebuilt binaries from the official tap [`lbyxiaolizi/homebrew-lbyxiaolizi`](https://github.com/lbyxiaolizi/homebrew-lbyxiaolizi), including `bash`, `zsh`, and `fish` completions out of the box:

```bash
# Direct one-liner (the lbyxiaolizi/lbyxiaolizi/cnb-cli alias works identically)
brew install lbyxiaolizi/lbyxiaolizi/cnb

# Or tap first, then install / upgrade
brew tap lbyxiaolizi/lbyxiaolizi && brew install cnb
brew upgrade cnb
```

On Homebrew 7+, trust the tap first if prompted: `brew trust --tap lbyxiaolizi/lbyxiaolizi`.

### Prebuilt release archives (5 targets)

GitHub Releases and CNB Releases publish archives, per-file `.sha256` digests, and combined `SHA256SUMS.txt` checksums (each archive bundles the binary plus completions for all 5 shells):

| Platform | Target Triple | Archive | Checksum |
| --- | --- | --- | --- |
| Linux (x86_64, static musl) | `x86_64-unknown-linux-musl` | `cnb-<tag>-x86_64-unknown-linux-musl.tar.gz` | `.tar.gz.sha256` |
| Linux (ARM64, static musl) | `aarch64-unknown-linux-musl` | `cnb-<tag>-aarch64-unknown-linux-musl.tar.gz` | `.tar.gz.sha256` |
| macOS (Apple Silicon) | `aarch64-apple-darwin` | `cnb-<tag>-aarch64-apple-darwin.tar.gz` | `.tar.gz.sha256` |
| macOS (Intel) | `x86_64-apple-darwin` | `cnb-<tag>-x86_64-apple-darwin.tar.gz` | `.tar.gz.sha256` |
| Windows (x86_64) | `x86_64-pc-windows-gnu` | `cnb-<tag>-x86_64-pc-windows-gnu.zip` | `.zip.sha256` |

```bash
TAG="<release-tag>"

# Option A: Download from GitHub Releases
gh release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*aarch64-apple-darwin*"

# Option B: Download from CNB Releases
cnb release download "$TAG" -R lbyxiaolizi/cnb-cli -p "*aarch64-apple-darwin*"

# Verify SHA-256 checksum & install (use sha256sum -c on Linux)
shasum -a 256 -c "cnb-${TAG}-aarch64-apple-darwin.tar.gz.sha256"
tar -xzf "cnb-${TAG}-aarch64-apple-darwin.tar.gz"
sudo install -m 0755 "cnb-${TAG}-aarch64-apple-darwin/cnb" /usr/local/bin/cnb
```

### Docker (`linux/amd64` & `linux/arm64`)

```bash
docker run --rm -e CNB_TOKEN="$CNB_TOKEN" \
  docker.cnb.cool/lbyxiaolizi/cnb-cli:latest status
```

### From source

Requires **stable Rust (1.91+, Edition 2024)** (see [`rust-toolchain.toml`](./rust-toolchain.toml)):

```bash
cargo install --path .
# or build the optimized release binary at target/release/cnb
cargo build --release
```

## Quick start

```bash
cnb auth login
cnb auth status

# CI or headless environments
export CNB_TOKEN="<access-token>"

# Git HTTPS credential helper
git config --global credential.https://cnb.cool.helper "!cnb git-credential"
git config --global credential.https://cnb.cool.useHttpPath true
```

Configure the built-in MCP server in your AI client (Claude Code, CodeBuddy, Cursor, Antigravity, Claude Desktop):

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

## All 20 Top-Level Commands

Every read/query command supports global `-R/--repo <OWNER/REPO>`, `--host <HOST>`, `--debug`, `--no-color`, and structured output flags `--json [<FIELDS>]`, `-q/--jq <EXPR>`, `-t/--template <TEMPLATE>`, `-L/--limit <N>`, `--paginate`:

| Command | Key Subcommands & Shortcuts | Description |
| --- | --- | --- |
| `cnb auth` | `login`, `status` (default), `refresh`, `logout`, `token` | OAuth2 device-flow login, multi-host status & scope checks, token refresh |
| `cnb status` | `cnb status [-o ORG] [--filter all\|assigned\|created]` | Concurrent cross-repository dashboard of running workspaces and open issues |
| `cnb workspace` (aliases `ws`, `cs`, `dev`) | `list`, `view`, `up`/`create`, `stop`, `rebuild`, `delete`, `logs`, `ssh`, `exec`, `sync`, `cp`, `open`, `code`, `ports`, `image`, `profile` | Cloud-native workspace lifecycle, dynamic CPU/ARM64/GPU compute, 4-layer Docker image reuse, SSH/live sync, 16 IDEs, and port previews |
| `cnb repo` | `view`, `list`, `create`, `edit`, `delete`, `clone`, `branch`, `tag`, `commits`, `compare`, `contents`, `raw`, `download`, `label`, `members`, `protection`, `archive`, `transfer`, `settings` | Repository management, remote branches/tags/files, and branch protection rules |
| `cnb pr` | `list`, `view`, `create`, `edit`, `close`, `reopen`, `ready`, `merge`, `comment(s)`, `review(s)`, `checks [--log-failed]`, `diff`, `files`, `commits`, `labels`, `assignees`, `reviewers`, `checkout` | Merge request lifecycle, reviews, diffs, and failing CI stage log drill-down |
| `cnb co` | `cnb co [NUMBER] [--merge-ref] [--dry-run]` | Check out a merge request locally (top-level shortcut for `cnb pr checkout`) |
| `cnb issue` | `list`, `view`, `create`, `edit`, `close`, `reopen`, `comment(s)`, `labels`, `assignees`, `status` | Filter, create, update, close/reopen, and comment on issues |
| `cnb label` | `list`, `create`, `update`/`edit`, `delete` | Manage repository labels (top-level shortcut for `cnb repo label`) |
| `cnb release` | `list`, `view`, `latest`, `create`, `edit`, `delete`, `upload`, `download`, `delete-asset` | Manage releases and upload/download release assets by glob pattern |
| `cnb run` | `list`, `view [--log\|--log-failed]`, `watch`, `logs [--failed] [--tail N]`, `rerun`, `cancel`, `delete` | Inspect, watch, trigger/rerun pipelines, and extract failing stage logs |
| `cnb npc` | `run <@NPC> -p "..." [--work-mode] [--watch]`, `prs`, `commits`, `actions`, `search` | Trigger cloud AI NPC agents and audit NPC-authored PRs, pushes, and invocations |
| `cnb ai` | `chat [PROMPT] [--kb]`, `audit [SN]` | Repository Knowledge Base RAG chat and pipeline AI token/credit auditing |
| `cnb mcp` | `cnb mcp [--cwd DIR]` | Zero-Node native Rust stdio MCP server (dual framing + 8 tools) |
| `cnb org` | `list`, `view`, `edit`, `delete`, `members`, `repos`, `sub-groups`, `registries`, `packages`, `settings`, `quota`, `missions`, `stars` | Manage organizations, members, Docker/NPM/Cargo packages, quotas, and missions |
| `cnb user` | `view` (default), `whoami`, `repos`, `starred`, `followers`, `following`, `groups`, `activities`, `calendar`, `emails`, `keys`, `edit` | Inspect user profile, activity feed, contribution calendar, emails, and GPG keys |
| `cnb search` | `repos`, `npc`, `trending`, `languages`, `kb` | Search public repositories, NPCs, trending rankings, and vector knowledge bases |
| `cnb browse` | `cnb browse [NUMBER] [-b BRANCH] [--workspaces] [-n]` | Open (or `-n` print) repository, branch, PR/Issue, pipeline, or workspace URLs |
| `cnb api` | `cnb api <ENDPOINT> [-X METHOD] [-F k=v] [-Q k=v] [-q EXPR] [-o FILE] [-i]` | Make authenticated OpenAPI requests with pagination, jq filtering, and raw/binary downloads |
| `cnb config` | `list` (default), `get`, `set`, `unset`, `path` | Manage `~/.cnb/config.yml` (`host`, `editor`, `pager`, `format`, `no_color`) |
| `cnb completion` | `cnb completion <bash\|zsh\|fish\|power-shell\|elvish>` | Generate shell completion scripts (`power-shell` uses a hyphen) |

> Also includes the hidden `cnb git-credential` (`get`/`store`/`erase`) helper with strict trusted-domain allowlisting for Git over HTTPS.

## Stable Exit Codes

| Exit Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Generic runtime error (network timeout, local I/O failure, JSON decode error) |
| `2` | Usage or validation error (invalid flags, missing required args in non-TTY, un-restored backup guard) |
| `4` | Authentication or trust error (logged out, refresh failure, untrusted host, or workspace SSH host key mismatch) |
| `8` | CNB OpenAPI error response (HTTP 4xx / 5xx) |
| `130` | Canceled or interrupted by user (Ctrl-C / declined prompt) |
| Remote code | `cnb ws exec` / `cnb ws ssh` forward the remote container process's exit code 1:1 |

## Documentation

Detailed guides live in [`./docs/`](./docs/README.md) (Simplified Chinese):

- [Documentation hub (`docs/README.md`)](./docs/README.md) — reading paths, CNB concepts, and FAQ
- [Auth and config (`docs/auth-and-config.md`)](./docs/auth-and-config.md) — OAuth2 device flow, `~/.cnb/token`, `cnb git-credential`, `config.yml`, and 18 env vars
- [Workspaces (`docs/workspaces.md`)](./docs/workspaces.md) — dynamic compute, 4-layer image reuse, SSH/Exec/Sync/CP, 16 IDE launchers, and port preview
- [Commands reference (`docs/commands-reference.md`)](./docs/commands-reference.md) — global flags and resource commands
- [AI, NPC, and MCP (`docs/ai-npc-and-mcp.md`)](./docs/ai-npc-and-mcp.md) — `cnb npc`, `cnb ai`, and `cnb mcp`
- [Scripting and automation (`docs/scripting-and-automation.md`)](./docs/scripting-and-automation.md) — `--json`, `--jq`, `--template`, pagination, and exit codes

## Notes

- **Shared credentials**: Both `cnb-cli` and `@cnbcool/cnb-cli` read and write `~/.cnb/token`, so logging in with either tool works for both.
- **Git vs workspace SSH**: CNB Git remotes use HTTPS with `cnb git-credential`; cloud workspaces use a separate OpenSSH endpoint with host keys stored in `~/.cnb/known_hosts`.
- **Exit codes**: See the table above and [`docs/scripting-and-automation.md`](./docs/scripting-and-automation.md#4-稳定退出码契约exit-codes) (implemented in [`src/error.rs`](./src/error.rs)).
- **Source builds**: Builds directly on stable Rust (`1.91+`); no nightly toolchain required.

## Author & repository

[lbyxiaolizi](https://cnb.cool/lbyxiaolizi/cnb-cli) (mirror: [GitHub](https://github.com/lbyxiaolizi/cnb-cli))

## License

[MIT](./LICENSE)
