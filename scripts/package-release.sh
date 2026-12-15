#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="${ROOT_DIR}/dist"
STAGE_ROOT=""

cleanup_stage() {
  if [[ -n "${STAGE_ROOT:-}" && -d "${STAGE_ROOT}" ]]; then
    rm -rf "${STAGE_ROOT}"
  fi
}
trap cleanup_stage EXIT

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
    local digest=""
    if command -v sha256sum >/dev/null 2>&1; then
      digest="$(sha256sum -b "$file" | awk '{print $1}' | tr -d '\r')"
    elif command -v shasum >/dev/null 2>&1; then
      digest="$(shasum -a 256 -b "$file" | awk '{print $1}' | tr -d '\r')"
    else
      echo "error: neither sha256sum nor shasum found in PATH" >&2
      exit 1
    fi
    if [[ -z "$digest" ]]; then
      echo "error: failed to compute SHA-256 digest for ${file}" >&2
      exit 1
    fi
    printf '%s  %s\n' "$digest" "$file" > "${file}.sha256"
  )
}

create_zip_archive() {
  local stage_root="$1"
  local pkg_dir_name="$2"
  local dest_zip="$3"

  if command -v zip >/dev/null 2>&1; then
    (
      cd "$stage_root"
      zip -rq "$dest_zip" "$pkg_dir_name"
    )
  elif command -v 7z >/dev/null 2>&1; then
    local out_path="$dest_zip"
    if command -v cygpath >/dev/null 2>&1; then
      out_path="$(cygpath -w "$dest_zip")"
    fi
    (
      cd "$stage_root"
      7z a -tzip -bso0 -bsp0 "$out_path" "$pkg_dir_name"
    )
  else
    local ps_cmd=""
    if command -v powershell.exe >/dev/null 2>&1; then
      ps_cmd="powershell.exe"
    elif command -v pwsh >/dev/null 2>&1; then
      ps_cmd="pwsh"
    else
      echo "error: none of zip, 7z, powershell.exe, or pwsh found in PATH to create .zip archive" >&2
      exit 1
    fi
    local src_path="${stage_root}/${pkg_dir_name}"
    local out_path="$dest_zip"
    if command -v cygpath >/dev/null 2>&1; then
      src_path="$(cygpath -w "$src_path")"
      out_path="$(cygpath -w "$out_path")"
    fi
    local ps_src="${src_path//\'/\'\'}"
    local ps_out="${out_path//\'/\'\'}"
    "$ps_cmd" -NoProfile -NonInteractive -Command \
      "Compress-Archive -LiteralPath '${ps_src}' -DestinationPath '${ps_out}' -Force"
  fi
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

  local host_os
  host_os="$(uname -s)"
  if [[ "$target" == *-apple-darwin && "$host_os" != "Darwin" ]]; then
    if [[ -z "${SDKROOT:-}" ]]; then
      local sdk_dir
      shopt -s nullglob
      local sdk_candidates=( /opt/MacOSX*.sdk )
      shopt -u nullglob
      for sdk_dir in "${sdk_candidates[@]}"; do
        if [[ -d "$sdk_dir" ]]; then
          export SDKROOT="$sdk_dir"
          break
        fi
      done
    fi
    if ! command -v cargo-zigbuild >/dev/null 2>&1 || ! cargo-zigbuild --version >/dev/null 2>&1; then
      echo "error: cross-compiling '${target}' on '${host_os}' requires cargo-zigbuild ('cargo-zigbuild --version' failed)" >&2
      exit 1
    fi
    if ! command -v zig >/dev/null 2>&1; then
      echo "error: cross-compiling '${target}' on '${host_os}' requires zig in PATH" >&2
      exit 1
    fi
    # Disable Cargo's post-link Linux llvm-strip pass so Zig's ad-hoc Mach-O LC_CODE_SIGNATURE stays valid on Apple Silicon.
    cargo zigbuild --release --locked --target "$target" --config 'profile.release.strip="none"'
  else
    cargo build --release --locked --target "$target"
  fi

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

  STAGE_ROOT="$(mktemp -d)"

  local pkg_dir_name="cnb-${tag}-${target}"
  local pkg_dir="${STAGE_ROOT}/${pkg_dir_name}"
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
    create_zip_archive "$STAGE_ROOT" "$pkg_dir_name" "${DIST_DIR}/${archive_name}"
  else
    archive_name="${pkg_dir_name}.tar.gz"
    rm -f "${DIST_DIR}/${archive_name}" "${DIST_DIR}/${archive_name}.sha256"
    tar -C "$STAGE_ROOT" -czf "${DIST_DIR}/${archive_name}" "$pkg_dir_name"
  fi

  compute_sha256 "$DIST_DIR" "$archive_name"
  echo "Packaged ${DIST_DIR}/${archive_name} (+ .sha256)"
}

target_platform_label() {
  case "$1" in
    x86_64-unknown-linux-musl)  echo "Linux (x86_64, static musl)" ;;
    aarch64-unknown-linux-musl) echo "Linux (ARM64, static musl)" ;;
    aarch64-apple-darwin)       echo "macOS (Apple Silicon, ARM64)" ;;
    x86_64-apple-darwin)        echo "macOS (Intel, x86_64)" ;;
    x86_64-pc-windows-msvc)     echo "Windows (x86_64, MSVC)" ;;
    x86_64-pc-windows-gnu)      echo "Windows (x86_64)" ;;
    aarch64-pc-windows-msvc)    echo "Windows (ARM64, MSVC)" ;;
    *)                          echo "$1" ;;
  esac
}

archive_target_triple() {
  local tag="$1"
  local base="$2"
  local rest="${base#"cnb-${tag}-"}"
  rest="${rest%.tar.gz}"
  rest="${rest%.zip}"
  echo "$rest"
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

  shopt -s nullglob
  local found_archives=(
    "${DIST_DIR}/cnb-${tag}-"*.tar.gz
    "${DIST_DIR}/cnb-${tag}-"*.zip
  )
  shopt -u nullglob

  local archive_table_rows=""
  local checksum_note=""

  if [[ ${#found_archives[@]} -gt 0 ]]; then
    local arch_path arch_base
    for arch_path in "${found_archives[@]}"; do
      arch_base="$(basename "$arch_path")"
      if [[ ! -f "${DIST_DIR}/${arch_base}.sha256" ]]; then
        compute_sha256 "$DIST_DIR" "$arch_base"
      fi
    done

    local canonical_targets=(
      x86_64-unknown-linux-musl
      aarch64-unknown-linux-musl
      aarch64-apple-darwin
      x86_64-apple-darwin
      x86_64-pc-windows-msvc
      x86_64-pc-windows-gnu
    )

    local ordered_bases=()
    local t ext candidate_base
    for t in "${canonical_targets[@]}"; do
      for ext in tar.gz zip; do
        candidate_base="cnb-${tag}-${t}.${ext}"
        if [[ -f "${DIST_DIR}/${candidate_base}" ]]; then
          ordered_bases+=("$candidate_base")
        fi
      done
    done

    local extra_bases=()
    local already_listed existing
    for arch_path in "${found_archives[@]}"; do
      arch_base="$(basename "$arch_path")"
      already_listed=0
      for existing in "${ordered_bases[@]}"; do
        if [[ "$existing" == "$arch_base" ]]; then
          already_listed=1
          break
        fi
      done
      if [[ $already_listed -eq 0 ]]; then
        extra_bases+=("$arch_base")
      fi
    done

    if [[ ${#extra_bases[@]} -gt 0 ]]; then
      while IFS= read -r arch_base; do
        [[ -n "$arch_base" ]] && ordered_bases+=("$arch_base")
      done < <(LC_ALL=C printf '%s\n' "${extra_bases[@]}" | sort)
    fi

    : > "${DIST_DIR}/SHA256SUMS.txt"
    for arch_base in "${ordered_bases[@]}"; do
      if [[ -f "${DIST_DIR}/${arch_base}.sha256" ]]; then
        tr -d '\r' < "${DIST_DIR}/${arch_base}.sha256" >> "${DIST_DIR}/SHA256SUMS.txt"
      fi
    done

    # Build table rows in canonical order (including the 3 sibling release-arm64 targets on CNB multi-node builds).
    archive_table_rows=""
    local matched_target
    for t in "${canonical_targets[@]}"; do
      matched_target=0
      for ext in tar.gz zip; do
        candidate_base="cnb-${tag}-${t}.${ext}"
        if [[ -f "${DIST_DIR}/${candidate_base}" ]]; then
          archive_table_rows+="| $(target_platform_label "$t") | \`${t}\` | \`${candidate_base}\` | \`${candidate_base}.sha256\` |"$'\n'
          matched_target=1
        fi
      done
      if [[ $matched_target -eq 0 \
        && -n "${CNB_BUILD_ID:-}" \
        && -z "${GITHUB_REPOSITORY:-}" ]]; then
        case "$t" in
          aarch64-unknown-linux-musl|aarch64-apple-darwin|x86_64-apple-darwin)
            candidate_base="cnb-${tag}-${t}.tar.gz"
            archive_table_rows+="| $(target_platform_label "$t") | \`${t}\` | \`${candidate_base}\` | \`${candidate_base}.sha256\` |"$'\n'
            ;;
        esac
      fi
    done
    if [[ ${#extra_bases[@]} -gt 0 ]]; then
      while IFS= read -r arch_base; do
        if [[ -n "$arch_base" ]]; then
          t="$(archive_target_triple "$tag" "$arch_base")"
          archive_table_rows+="| $(target_platform_label "$t") | \`${t}\` | \`${arch_base}\` | \`${arch_base}.sha256\` |"$'\n'
        fi
      done < <(LC_ALL=C printf '%s\n' "${extra_bases[@]}" | sort)
    fi
    archive_table_rows="${archive_table_rows%$'\n'}"

    if [[ -z "${CNB_BUILD_ID:-}" || -n "${GITHUB_REPOSITORY:-}" ]]; then
      checksum_note=$'\n\nCombined SHA-256 checksums for all built archives are also provided in `SHA256SUMS.txt`.'
    fi
  else
    archive_table_rows="$(cat <<EOF
| Linux (x86_64, static musl) | \`x86_64-unknown-linux-musl\` | \`cnb-${tag}-x86_64-unknown-linux-musl.tar.gz\` | \`cnb-${tag}-x86_64-unknown-linux-musl.tar.gz.sha256\` |
| Linux (ARM64, static musl) | \`aarch64-unknown-linux-musl\` | \`cnb-${tag}-aarch64-unknown-linux-musl.tar.gz\` | \`cnb-${tag}-aarch64-unknown-linux-musl.tar.gz.sha256\` |
| macOS (Apple Silicon, ARM64) | \`aarch64-apple-darwin\` | \`cnb-${tag}-aarch64-apple-darwin.tar.gz\` | \`cnb-${tag}-aarch64-apple-darwin.tar.gz.sha256\` |
| macOS (Intel, x86_64) | \`x86_64-apple-darwin\` | \`cnb-${tag}-x86_64-apple-darwin.tar.gz\` | \`cnb-${tag}-x86_64-apple-darwin.tar.gz.sha256\` |
| Windows (x86_64) | \`x86_64-pc-windows-gnu\` | \`cnb-${tag}-x86_64-pc-windows-gnu.zip\` | \`cnb-${tag}-x86_64-pc-windows-gnu.zip.sha256\` |
EOF
)"
  fi

  local repo_slug="${CNB_REPO_SLUG:-lbyxiaolizi/cnb-cli}"
  local repo_slug_lower="${CNB_REPO_SLUG_LOWERCASE:-lbyxiaolizi/cnb-cli}"
  local docker_registry="${CNB_DOCKER_REGISTRY:-docker.cnb.cool}"
  local notes_file="${DIST_DIR}/RELEASE_NOTES.md"

  local quick_install_block=""
  if [[ -n "${GITHUB_REPOSITORY:-}" ]]; then
    quick_install_block="$(cat <<EOF
\`\`\`bash
# Option 1: Download with GitHub CLI (gh)
gh release download ${tag} -R ${GITHUB_REPOSITORY} -p "*x86_64-unknown-linux-musl*" -p "SHA256SUMS.txt"

# Option 2: Download directly via curl (Linux / macOS)
curl -fsSLO https://github.com/${GITHUB_REPOSITORY}/releases/download/${tag}/cnb-${tag}-x86_64-unknown-linux-musl.tar.gz
curl -fsSLO https://github.com/${GITHUB_REPOSITORY}/releases/download/${tag}/SHA256SUMS.txt

# Option 3: Download from CNB Release with an existing cnb binary
cnb release download ${tag} -R ${repo_slug} -p "*x86_64-unknown-linux-musl*"

# Verify SHA-256 checksum & install (on macOS, use: shasum -a 256 -c SHA256SUMS.txt --ignore-missing)
sha256sum -c SHA256SUMS.txt --ignore-missing
tar -xzf cnb-${tag}-x86_64-unknown-linux-musl.tar.gz
sudo install -m 0755 cnb-${tag}-x86_64-unknown-linux-musl/cnb /usr/local/bin/cnb
cnb --version
\`\`\`
EOF
)"
  else
    quick_install_block="$(cat <<EOF
\`\`\`bash
# Download with an existing cnb binary (or curl from Release attachments)
cnb release download ${tag} -R ${repo_slug} -p "*x86_64-unknown-linux-musl*"

# Verify SHA-256 checksum & install
sha256sum -c cnb-${tag}-x86_64-unknown-linux-musl.tar.gz.sha256
tar -xzf cnb-${tag}-x86_64-unknown-linux-musl.tar.gz
sudo install -m 0755 cnb-${tag}-x86_64-unknown-linux-musl/cnb /usr/local/bin/cnb
cnb --version
\`\`\`
EOF
)"
  fi

  cat > "$notes_file" <<EOF
## cnb-cli ${tag}

$(if [[ -n "$prev_tag" ]]; then echo "Changes since \`${prev_tag}\`:"; else echo "Initial release highlights:"; fi)

${changelog}

---

### Prebuilt Archives / 预编译二进制包

| Platform / 平台 | Target | Archive / 压缩包 | Checksum / 校验文件 |
| :--- | :--- | :--- | :--- |
${archive_table_rows}

Each archive bundles \`cnb\` (\`cnb.exe\`), \`LICENSE\`, \`README.md\`, \`README.en.md\`, and pre-generated shell completions (\`completions/{cnb.bash,_cnb,cnb.fish,_cnb.ps1,cnb.elv}\`).${checksum_note}

### Quick Install & Checksum Verification / 快速安装与校验

${quick_install_block}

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
