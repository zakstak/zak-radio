#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "usage: $0 [--output DIRECTORY] [--arch amd64|arm64] [--timed-lyrics-root DIRECTORY] [--upload-identity-header HEADER] [--recording-lan CIDR] [--allowed-hosts HOSTS --allowed-origins ORIGINS --trusted-proxies NETWORKS --trusted-ingress NETWORKS]" >&2
  exit 2
}

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$repo_root/target/browser-tools/bin:$PATH"
output=""
output_explicit=0
arch="${ZAK_RADIO_KILN_ARCH:-${ZAK_RADIO_KILN_GOARCH:-amd64}}"
allowed_hosts="loopback"
allowed_origins="loopback"
trusted_proxies=""
trusted_ingress="*"
timed_lyrics_root=""
upload_identity_header=""
recording_lan=""
deployment_configured=0

while [[ "$#" -gt 0 ]]; do
  case "$1" in
    --output)
      [[ "$#" -ge 2 ]] || usage
      output="$(realpath -m "$2")"
      output_explicit=1
      shift 2
      ;;
    --arch | --goarch)
      [[ "$#" -ge 2 ]] || usage
      arch="$2"
      shift 2
      ;;
    --allowed-hosts)
      [[ "$#" -ge 2 ]] || usage
      allowed_hosts="$2"
      deployment_configured=1
      shift 2
      ;;
    --allowed-origins)
      [[ "$#" -ge 2 ]] || usage
      allowed_origins="$2"
      deployment_configured=1
      shift 2
      ;;
    --trusted-proxies)
      [[ "$#" -ge 2 ]] || usage
      trusted_proxies="$2"
      deployment_configured=1
      shift 2
      ;;
    --trusted-ingress)
      [[ "$#" -ge 2 ]] || usage
      trusted_ingress="$2"
      deployment_configured=1
      shift 2
      ;;
    --recording-lan)
      [[ $# -ge 2 ]] || usage
      recording_lan="$2"
      shift 2
      ;;
    --upload-identity-header)
      [[ "$#" -ge 2 ]] || usage
      upload_identity_header="$2"
      shift 2
      ;;
    --timed-lyrics-root)
      [[ "$#" -ge 2 ]] || usage
      timed_lyrics_root="$(realpath "$2")"
      shift 2
      ;;
    *)
      usage
      ;;
  esac
done

if [[ -n "$timed_lyrics_root" ]]; then
  [[ -d "$timed_lyrics_root" && "$timed_lyrics_root" != "/" ]] || usage
  if find "$timed_lyrics_root" -mindepth 1 \
    \( -type l -o -type d -o \( ! -type f ! -type d \) -o \
    -type f ! -name '*.json' \) -print -quit | grep . >/dev/null; then
    echo "timed lyrics bundle must contain only flat regular JSON files" >&2
    exit 1
  fi
  while IFS= read -r name; do
    [[ "$name" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*[.]json$ ]] || {
      echo "timed lyrics bundle contains an unsafe track filename: $name" >&2
      exit 1
    }
  done < <(find "$timed_lyrics_root" -mindepth 1 -maxdepth 1 -type f -printf '%f\n')
fi

[[ "$arch" =~ ^[a-z0-9_]+$ ]] || usage
[[ "$allowed_hosts" =~ ^[A-Za-z0-9.,:_-]+$ ]] || usage
[[ "$allowed_origins" =~ ^[A-Za-z0-9.,:/_-]+$ ]] || usage
[[ -z "$trusted_proxies" || "$trusted_proxies" =~ ^[A-Fa-f0-9.,:/]+$ ]] || usage
[[ "$trusted_ingress" == "*" || "$trusted_ingress" =~ ^[A-Fa-f0-9.,:/]+$ ]] || usage

recording_args=""
if [[ -n "$recording_lan" ]]; then
  [[ "$recording_lan" =~ ^[0-9.]+/[0-9]+$ && -n "$upload_identity_header" ]] || usage
  recording_args=", \"--recording-lan\", \"$recording_lan\""
fi
if [[ -n "$upload_identity_header" ]]; then
  [[ "$upload_identity_header" =~ ^[Xx]-[A-Za-z0-9-]+$ && ${#upload_identity_header} -le 100 && -n "$trusted_proxies" ]] || usage
  case "${upload_identity_header,,}" in
    x-real-ip | x-kiln-ingress | x-radio-link | x-forwarded-*) usage ;;
  esac
fi

if [[ "$deployment_configured" == "1" ]] &&
  [[ "$allowed_hosts" == "loopback" || "$allowed_origins" == "loopback" ||
    -z "$trusted_proxies" || -z "$trusted_ingress" ]]; then
  echo "external packages require all four exact routing and ingress settings" >&2
  exit 2
fi

case ",$allowed_hosts," in
  *,loopback,*) ;;
  *) allowed_hosts="$allowed_hosts,loopback" ;;
esac
case ",$allowed_origins," in
  *,loopback,*) ;;
  *) allowed_origins="$allowed_origins,loopback" ;;
esac

if [[ "$output_explicit" == "1" ]]; then
  [[ "$output" != "/" && "$output" != "$repo_root" ]] || usage
  case "$output/" in
    "$repo_root/static/"*)
      echo "package output must not be inside public static assets" >&2
      exit 2
      ;;
  esac
fi

case "$arch" in
  amd64 | x86_64) target=x86_64-unknown-linux-musl ;;
  arm64 | aarch64) target=aarch64-unknown-linux-musl ;;
  *) usage ;;
esac

# Bundled SQLite uses a target C compiler in addition to the Rust standard library.
if [[ "$target" != "$(uname -m)-unknown-linux-musl" ]]; then
  compiler_variable="CC_${target//-/_}"
  compiler="${!compiler_variable:-${target%-unknown-linux-musl}-linux-musl-gcc}"
  command -v "$compiler" >/dev/null || {
    echo "Cross-compiling for $target requires $compiler or $compiler_variable." >&2
    exit 1
  }
  export "$compiler_variable=$compiler"
  linker_variable="CARGO_TARGET_${target^^}_LINKER"
  linker_variable="${linker_variable//-/_}"
  export "$linker_variable=${!linker_variable:-$compiler}"
fi
for source_dir in src shared browser/src static; do
  if find "$repo_root/$source_dir" -mindepth 1 \
    \( -type l -o \( ! -type f ! -type d \) \) -print -quit | grep . >/dev/null; then
    echo "$source_dir package inputs must contain only regular files and directories" >&2
    exit 1
  fi
done

"$repo_root/scripts/build-browser.sh" >&2

scratch="$(mktemp -d)"
staging=""
cleanup() {
  rm -rf -- "$scratch"
  if [[ -n "$staging" && -d "$staging" ]]; then
    rm -rf -- "$staging"
  fi
}
trap cleanup EXIT

source_identity="$scratch/SOURCE.IDENTITY"
(
  cd "$repo_root"
  {
    printf 'target=%s\n' "$target"
    rustc --version
    wasm-bindgen --version
    printf 'arch=%s\n' "$arch"
    printf 'allowed_hosts=%s\n' "$allowed_hosts"
    printf 'allowed_origins=%s\n' "$allowed_origins"
    printf 'trusted_proxies=%s\n' "$trusted_proxies"
    printf 'trusted_ingress=%s\n' "$trusted_ingress"
    printf 'recording_lan=%s\n' "$recording_lan"
    printf 'upload_identity_header=%s\n' "$upload_identity_header"
    if [[ -n "$timed_lyrics_root" ]]; then
      printf 'timed_lyrics=bundled\n'
      (
        cd "$timed_lyrics_root"
        find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum
      )
    else
      printf 'timed_lyrics=none\n'
    fi
    {
      printf '%s\0' Cargo.toml Cargo.lock rust-toolchain.toml package.json package-lock.json browser/Cargo.toml browser/Cargo.lock scripts/{prepare-kiln-package,build-browser}.sh
      find src shared browser/src -type f -print0
      find static -type f -print0
    } |
      LC_ALL=C sort -z |
      xargs -0 sha256sum
  }
) >"$source_identity"
release_id="$(sha256sum "$source_identity" | cut -d' ' -f1)"

package_root="$repo_root/.kiln-packages"
if [[ "$output_explicit" != "1" ]]; then
  output="$package_root/$release_id"
fi
staging_parent="$(dirname -- "$output")"
mkdir -p "$staging_parent"
staging="$(mktemp -d "$staging_parent/.zak-radio-kiln.XXXXXX")"

install -m 0644 "$source_identity" "$staging/SOURCE.IDENTITY"
schema_version="$(sed -n 's/^pub const VERSION: i64 = \([0-9]*\);$/\1/p' \
  "$repo_root/src/db.rs")"
[[ "$schema_version" =~ ^[0-9]+$ ]] || {
  echo "could not determine the application schema version" >&2
  exit 1
}
printf '%s\n' "$schema_version" >"$staging/SCHEMA_VERSION"

(
  cd "$repo_root"
  target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
  ZAK_RADIO_RELEASE="$release_id" cargo build --locked --release --target "$target" --target-dir "$target_dir"
  install -m 0755 "$target_dir/$target/release/zak-radio" "$scratch/zak-radio"
)
chmod 0755 "$scratch/zak-radio"
tar --format=ustar --sort=name --mtime='@0' --owner=0 --group=0 --numeric-owner \
  -cf - -C "$scratch" zak-radio | gzip -n -9 >"$staging/zak-radio.tar.gz"
chmod 0644 "$staging/zak-radio.tar.gz"

install -d -m 0755 "$staging/static"
cp -R "$repo_root/static/." "$staging/static/"
rm -f "$staging/static/styles.tailwind.css"
find "$staging/static" -type d -exec chmod 0755 {} +
find "$staging/static" -type f -exec chmod 0644 {} +
install -d -m 0755 "$staging/timed-lyrics"
if [[ -n "$timed_lyrics_root" ]]; then
  cp -R "$timed_lyrics_root/." "$staging/timed-lyrics/"
fi
find "$staging/timed-lyrics" -type f -exec chmod 0644 {} +

cat >"$staging/Dockerfile" <<EOF
FROM scratch

ADD zak-radio.tar.gz /
COPY static /static
COPY timed-lyrics /timed-lyrics

ENV ZAK_RADIO_METADATA_ROOT=/data/zak-radio \\
    ZAK_RADIO_ARCHIVE=/data/zak-radio/suno-organized-2026-06-27 \\
    ZAK_RADIO_DB=/data/zak-radio/station.sqlite3 \\
    ZAK_RADIO_READER_LIBRARY=/data/zak-radio/reader-library \\
    ZAK_RADIO_STATIC=/static \\
    ZAK_RADIO_TIMED_LYRICS=/timed-lyrics \\
    ZAK_RADIO_CLIENT_IPV6_PREFIX=64 \\
    ZAK_RADIO_DEFER_STARTUP_AUDIT=1 \\
    ZAK_RADIO_DROP_PRIVILEGES=0 \\
    ZAK_RADIO_ALLOW_ROOTLESS_CONTAINER=1

EXPOSE 8787
USER 0:0
ENTRYPOINT ["/zak-radio"]
CMD ["--host", "0.0.0.0", "--port", "8787", "--allowed-hosts", "$allowed_hosts", "--allowed-origins", "$allowed_origins", "--trusted-proxies", "$trusted_proxies", "--trusted-ingress", "$trusted_ingress", "--upload-identity-header", "$upload_identity_header"$recording_args]
EOF
chmod 0644 "$staging/Dockerfile"

cat >"$staging/apphost.vnext.toml" <<'EOF'
schema = "apphost.vnext.manifest.v1"
name = "music"
shape = "web-service"
retention = "promoted"
owner = "saga"

[web-service]
context = "."
port = 8787
health-path = "/live"

[[volumes]]
mount-path = "/data/zak-radio"
retention = "retainOnDestroy"
backup-policy = "require"
shape = "directory"
read-only = false
EOF
chmod 0644 "$staging/apphost.vnext.toml"

touch "$staging/.zak-radio-kiln-package"
printf '%s\n' "$release_id" >"$staging/RELEASE"
(
  cd "$staging"
  find . -type f \
    ! -path './.zak-radio-kiln-package' \
    ! -path './RELEASE' \
    ! -path './PACKAGE.SHA256SUMS' \
    -print0 |
    LC_ALL=C sort -z |
    xargs -0 sha256sum
) >"$staging/PACKAGE.SHA256SUMS"
chmod 0644 "$staging/RELEASE" "$staging/PACKAGE.SHA256SUMS"

if [[ -e "$output" ]]; then
  [[ -d "$output" && ! -L "$output" ]] || usage
  if find "$output" -mindepth 1 -print -quit | grep . >/dev/null; then
    [[ -f "$output/.zak-radio-kiln-package" ]] || {
      echo "refusing to replace non-generated package directory: $output" >&2
      exit 2
    }
    existing_release="$("$repo_root/scripts/verify-release-package.sh" "$output")"
    if [[ "$existing_release" == "$release_id" ]]; then
      echo "$output/apphost.vnext.toml"
      exit 0
    fi
    echo "refusing to replace immutable Kiln package: $output" >&2
    exit 2
  fi
  rmdir "$output"
fi

mv -T "$staging" "$output"
staging=""
echo "$output/apphost.vnext.toml"
