# cnb-cli

English | [简体中文](./README.md)

A Rust command-line tool for [CNB (cnb.cool)](https://cnb.cool) modeled on GitHub CLI (`gh`). It covers repositories, merge requests, issues, releases, pipelines, cloud-native workspaces, AI/NPC workflows, and a built-in stdio MCP server. Repositories and branches resolve automatically from your local Git checkout.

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
| CLI ergonomics & agent-friendliness | `gh`-style resource commands (`repo`, `pr`/`co`, `issue`/`label`, `release`, `run`, `ws`, `npc`, `ai`) with repo/branch inference; non-TTY calls fail fast with a usage error instead of blocking ([`src/prompt.rs`](./src/prompt.rs)) | Generated from CNB OpenAPI / Swagger definitions; infers repo and host from Git remotes |
| Output & token efficiency | `--json [FIELDS]` (nested paths, `-field` exclusion, omits `null` fields), embedded pure-Rust `--jq`, and Go `--template`; non-TTY defaults to TSV or compact JSON (configurable via `CNB_FORMAT=json` or `config.yml` `format`); `cnb pr checks --log-failed` / `cnb run logs --failed` skip passing stages and fall back to Base64 full-pipeline logs; `cnb mcp` truncates oversized subprocess output to 100 KiB head/tail | Standard OpenAPI CLI output |
| Automation safety & exit codes | Stable exit codes ([`docs/scripting-and-automation.md`](./docs/scripting-and-automation.md#4-稳定退出码契约exit-codes)); `cnb ws delete` refuses to delete un-restored backups without `--force`; `cnb git-credential` restricts tokens to trusted hosts | Standard platform CLI and credential flow |
| Cloud-native workspaces & built-in MCP | Dynamic CPU/ARM64/GPU launches without editing `.cnb.yml`, 4-layer image/cache reuse, managed `~/.cnb/known_hosts` for `ssh`/`exec`/`sync`/`cp`, desktop/web IDE launchers, port preview, and native stdio `cnb mcp` (NDJSON and `Content-Length`) with `cnb_ws_list`, `cnb_ws_sync`, and `cnb_ws_exec` | Node.js stdio MCP server launched via `npx -y @cnbcool/cnb-cli@latest mcp` |
| Credential coexistence (`~/.cnb/token`) | Shares `~/.cnb/token` (`{"auths": {"<host>": ...}}`, `client_id: "cnb_cli"`) using atomic `0600` writes, preserving other hosts and refreshing expiring tokens | Shares the same `~/.cnb/token` envelope |

## Install

### Homebrew (macOS / Linux)

```bash
brew install lbyxiaolizi/lbyxiaolizi/cnb
```

On Homebrew 7+, trust the tap first if prompted: `brew trust --tap lbyxiaolizi/lbyxiaolizi`.

### Prebuilt release archives

GitHub Releases and CNB Releases publish archives and `.sha256` checksums for Linux (`musl` x86_64/ARM64), macOS (Apple Silicon/Intel), and Windows (x86_64):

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

### From source

Requires nightly Rust (see [`rust-toolchain.toml`](./rust-toolchain.toml)):

```bash
cargo install --path .
# or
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

Configure the built-in MCP server in your client:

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

## Documentation

Full command, configuration, workspace, MCP, and automation docs live in [`./docs/`](./docs/README.md) (Simplified Chinese):

- [Documentation hub (`docs/README.md`)](./docs/README.md) — reading paths, CNB concepts, and FAQ
- [Auth and config (`docs/auth-and-config.md`)](./docs/auth-and-config.md) — OAuth2 device flow, `~/.cnb/token`, `cnb git-credential`, `config.yml`, and env vars
- [Workspaces (`docs/workspaces.md`)](./docs/workspaces.md) — dynamic compute, 4-layer image reuse, SSH/Exec/Sync/CP, IDE launchers, and port preview
- [Commands reference (`docs/commands-reference.md`)](./docs/commands-reference.md) — global flags and resource commands
- [AI, NPC, and MCP (`docs/ai-npc-and-mcp.md`)](./docs/ai-npc-and-mcp.md) — `cnb npc`, `cnb ai`, and `cnb mcp`
- [Scripting and automation (`docs/scripting-and-automation.md`)](./docs/scripting-and-automation.md) — `--json`, `--jq`, `--template`, pagination, and exit codes

## Notes

- **Shared credentials**: Both `cnb-cli` and `@cnbcool/cnb-cli` read and write `~/.cnb/token`, so logging in with either tool works for both.
- **Git vs workspace SSH**: CNB Git remotes use HTTPS with `cnb git-credential`; cloud workspaces use a separate OpenSSH endpoint with host keys stored in `~/.cnb/known_hosts`.
- **Exit codes**: See [`docs/scripting-and-automation.md`](./docs/scripting-and-automation.md#4-稳定退出码契约exit-codes) (implemented in [`src/error.rs`](./src/error.rs)).
- **Source builds**: Building from source requires nightly Rust.

## Author & repository

[lbyxiaolizi](https://cnb.cool/lbyxiaolizi/cnb-cli) (mirror: [GitHub](https://github.com/lbyxiaolizi/cnb-cli))

## License

[MIT](./LICENSE)
