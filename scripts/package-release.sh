#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="${ROOT_DIR}/dist"

usage() {
  cat <<'EOF'
Usage:
  scripts/package-release.sh package <TAG> <TARGET> [--host-bin <PATH>]
  scripts/package-release.sh notes <TAG>
EOF
}

compute_sha256() {
  local dir="$1"
  local file="$2"
  (
    cd "$dir"
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$file" > "${file}.sha256"
    elif command -v shasum >/dev/null 2>&1; then
      shasum -a 256 "$file" > "${file}.sha256"
    else
      echo "error: neither sha256sum nor shasum found in PATH" >&2
      exit 1
    fi
  )
}

cmd_package() {
  if [[ $# -lt 2 ]]; then
    usage >&2
    exit 2
  fi

  local tag="$1"
  local target="$2"
  shift 2

  local host_bin=""
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --host-bin)
        if [[ $# -lt 2 ]]; then
          echo "error: --host-bin requires a path argument" >&2
          exit 2
        fi
        host_bin="$2"
        shift 2
        ;;
      *)
        echo "error: unknown option '$1'" >&2
        usage >&2
        exit 2
        ;;
    esac
  done

  cd "$ROOT_DIR"
  rustup target add "$target"

  case "$target" in
    x86_64-unknown-linux-musl)
      export CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-musl-gcc}"
      ;;
    aarch64-unknown-linux-musl)
      export CC_aarch64_unknown_linux_musl="${CC_aarch64_unknown_linux_musl:-musl-gcc}"
      ;;
    x86_64-pc-windows-gnu)
      export CC_x86_64_pc_windows_gnu="${CC_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-gcc}"
      export AR_x86_64_pc_windows_gnu="${AR_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-ar}"
      export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="${CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER:-x86_64-w64-mingw32-gcc}"
      ;;
  esac

  cargo build --release --locked --target "$target"

  local target_base="${CARGO_TARGET_DIR:-${ROOT_DIR}/target}"
  local release_dir="${target_base}/${target}/release"
  local bin_name="cnb"
  if [[ "$target" == *-windows-* ]]; then
    bin_name="cnb.exe"
  fi
  local bin_path="${release_dir}/${bin_name}"
  if [[ ! -f "$bin_path" ]]; then
    echo "error: expected built binary at ${bin_path}" >&2
    exit 1
  fi

  mkdir -p "$DIST_DIR"

  # Stage static musl Linux binary for docker/Dockerfile.prebuilt
  if [[ "$target" == *-unknown-linux-musl ]]; then
    mkdir -p "${DIST_DIR}/docker"
    cp "$bin_path" "${DIST_DIR}/docker/cnb"
    chmod +x "${DIST_DIR}/docker/cnb"
  fi

  local comp_bin="$bin_path"
  if [[ -n "$host_bin" ]]; then
    if [[ "$host_bin" = /* ]]; then
      comp_bin="$host_bin"
    else
      comp_bin="${ROOT_DIR}/${host_bin}"
    fi
  fi
  if [[ ! -x "$comp_bin" ]]; then
    echo "error: completion generator binary '${comp_bin}' is not executable (pass --host-bin when cross-compiling)" >&2
    exit 1
  fi

  local stage_root
  stage_root="$(mktemp -d)"
  trap 'rm -rf "${stage_root:-}"' RETURN

  local pkg_dir_name="cnb-${tag}-${target}"
  local pkg_dir="${stage_root}/${pkg_dir_name}"
  mkdir -p "${pkg_dir}/completions"

  cp "$bin_path" "${pkg_dir}/${bin_name}"
  if [[ "$bin_name" == "cnb" ]]; then
    chmod +x "${pkg_dir}/${bin_name}"
  fi

  for doc_file in LICENSE README.md README.en.md; do
    if [[ -f "${ROOT_DIR}/${doc_file}" ]]; then
      cp "${ROOT_DIR}/${doc_file}" "${pkg_dir}/${doc_file}"
    fi
  done

  "$comp_bin" completion bash > "${pkg_dir}/completions/cnb.bash"
  "$comp_bin" completion zsh > "${pkg_dir}/completions/_cnb"
  "$comp_bin" completion fish > "${pkg_dir}/completions/cnb.fish"
  "$comp_bin" completion power-shell > "${pkg_dir}/completions/_cnb.ps1"
  "$comp_bin" completion elvish > "${pkg_dir}/completions/cnb.elv"

  local archive_name
  if [[ "$target" == *-windows-* ]]; then
    archive_name="${pkg_dir_name}.zip"
    rm -f "${DIST_DIR}/${archive_name}" "${DIST_DIR}/${archive_name}.sha256"
    (
      cd "$stage_root"
      zip -rq "${DIST_DIR}/${archive_name}" "$pkg_dir_name"
    )
  else
    archive_name="${pkg_dir_name}.tar.gz"
    rm -f "${DIST_DIR}/${archive_name}" "${DIST_DIR}/${archive_name}.sha256"
    tar -C "$stage_root" -czf "${DIST_DIR}/${archive_name}" "$pkg_dir_name"
  fi

  compute_sha256 "$DIST_DIR" "$archive_name"
  echo "Packaged ${DIST_DIR}/${archive_name} (+ .sha256)"
}

cmd_notes() {
  if [[ $# -lt 1 ]]; then
    usage >&2
    exit 2
  fi

  local tag="$1"
  cd "$ROOT_DIR"
  mkdir -p "$DIST_DIR"

  local end_ref="HEAD"
  local prev_tag=""
  if git rev-parse --verify "${tag}^{commit}" >/dev/null 2>&1; then
    end_ref="$tag"
    prev_tag="$(git describe --tags --abbrev=0 "${tag}^" 2>/dev/null || true)"
  else
    local candidate
    candidate="$(git describe --tags --abbrev=0 HEAD 2>/dev/null || true)"
    if [[ -n "$candidate" && "$candidate" != "$tag" ]]; then
      prev_tag="$candidate"
    else
      prev_tag="$(git describe --tags --abbrev=0 HEAD^ 2>/dev/null || true)"
    fi
  fi

  local changelog=""
  if [[ -n "$prev_tag" ]]; then
    changelog="$(git log --no-merges "${prev_tag}..${end_ref}" --pretty=format:"- %s (%h)" || true)"
  fi
  if [[ -z "$changelog" ]]; then
    changelog="$(git log --no-merges -n 30 "${end_ref}" --pretty=format:"- %s (%h)")"
  fi

  local repo_slug="${CNB_REPO_SLUG:-lbyxiaolizi/cnb-cli}"
  local repo_slug_lower="${CNB_REPO_SLUG_LOWERCASE:-lbyxiaolizi/cnb-cli}"
  local docker_registry="${CNB_DOCKER_REGISTRY:-docker.cnb.cool}"
  local notes_file="${DIST_DIR}/RELEASE_NOTES.md"

  cat > "$notes_file" <<EOF
## cnb-cli ${tag}

$(if [[ -n "$prev_tag" ]]; then echo "Changes since \`${prev_tag}\`:"; else echo "Initial release highlights:"; fi)

${changelog}

---

### Prebuilt Archives / 预编译二进制包

| Platform / 平台 | Target | Archive / 压缩包 | Checksum / 校验文件 |
| :--- | :--- | :--- | :--- |
| Linux (x86_64, static musl) | \`x86_64-unknown-linux-musl\` | \`cnb-${tag}-x86_64-unknown-linux-musl.tar.gz\` | \`cnb-${tag}-x86_64-unknown-linux-musl.tar.gz.sha256\` |
| Linux (ARM64, static musl) | \`aarch64-unknown-linux-musl\` | \`cnb-${tag}-aarch64-unknown-linux-musl.tar.gz\` | \`cnb-${tag}-aarch64-unknown-linux-musl.tar.gz.sha256\` |
| Windows (x86_64) | \`x86_64-pc-windows-gnu\` | \`cnb-${tag}-x86_64-pc-windows-gnu.zip\` | \`cnb-${tag}-x86_64-pc-windows-gnu.zip.sha256\` |

Each archive bundles \`cnb\` (\`cnb.exe\`), \`LICENSE\`, \`README.md\`, \`README.en.md\`, and pre-generated shell completions (\`completions/{cnb.bash,_cnb,cnb.fish,_cnb.ps1,cnb.elv}\`).

### Quick Install & Checksum Verification / 快速安装与校验

\`\`\`bash
# Download with an existing cnb binary (or curl from Release attachments)
cnb release download ${tag} -R ${repo_slug} -p "*x86_64-unknown-linux-musl*"

# Verify SHA-256 checksum & install
sha256sum -c cnb-${tag}-x86_64-unknown-linux-musl.tar.gz.sha256
tar -xzf cnb-${tag}-x86_64-unknown-linux-musl.tar.gz
sudo install -m 0755 cnb-${tag}-x86_64-unknown-linux-musl/cnb /usr/local/bin/cnb
cnb --version
\`\`\`

### Multi-Arch Docker Image / 多架构容器镜像 (\`linux/amd64\`, \`linux/arm64\`)

\`\`\`bash
docker run --rm -e CNB_TOKEN="\${CNB_TOKEN}" ${docker_registry}/${repo_slug_lower}:${tag} --version
\`\`\`
EOF

  echo "Generated ${notes_file}"
}

main() {
  if [[ $# -lt 1 ]]; then
    usage >&2
    exit 2
  fi
  local subcmd="$1"
  shift
  case "$subcmd" in
    package)
      cmd_package "$@"
      ;;
    notes)
      cmd_notes "$@"
      ;;
    -h|--help|help)
      usage
      ;;
    *)
      echo "error: unknown subcommand '${subcmd}'" >&2
      usage >&2
      exit 2
      ;;
  esac
}

main "$@"
