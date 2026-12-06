#!/usr/bin/env bash
# Build one downloadable archive: the `clank` executable with the web
# interface beside it, built as a release that carries its own Erlang
# runtime, so the person who downloads it needs neither Rust nor Elixir.
#
#   scripts/package.sh <rust target> <archive name>
#
# Writes dist/<name>.tar.gz (or .zip for Windows) and its .sha256, after
# starting the packaged interface once to see that it serves.
set -euo pipefail

target=${1:?usage: scripts/package.sh <rust target> <archive name>}
name=${2:?usage: scripts/package.sh <rust target> <archive name>}
cd "$(dirname "$0")/.."

exe=clank
launcher=clank_hub
windows=false
case "$target" in
  *windows*) exe=clank.exe; launcher=clank_hub.bat; windows=true ;;
esac

echo "::group::clank ($target)"
cargo build --release --locked --target "$target"
echo "::endgroup::"

echo "::group::web interface"
(
  cd hub
  export MIX_ENV=prod
  mix local.hex --force --if-missing
  mix local.rebar --force --if-missing
  # Two dependencies are fetched from GitHub by git, which now and then
  # fails for a moment. Try a few times before giving up.
  for attempt in 1 2 3; do
    mix deps.get --only prod && break
    [ "$attempt" = 3 ] && { echo "::error::dependencies could not be fetched"; exit 1; }
    sleep $((attempt * 10))
  done
  mix compile
  mix assets.setup
  mix assets.deploy
  mix release --overwrite
)
echo "::endgroup::"

out="dist/$name"
rm -rf "$out"
mkdir -p "$out"
cp "target/$target/release/$exe" "$out/"
# Moved, not copied: on Windows the runtime has both `erl` and `erl.exe`,
# and a file-by-file copy under Git Bash takes them for the same file.
mv hub/_build/prod/rel/clank_hub "$out/hub"
cp README.md ROADMAP.md LICENSE LICENSE-APACHE LICENSE-MIT THIRD-PARTY.md "$out/"

# The runtime's crypto library is linked against the build machine's
# OpenSSL: the system's on Linux, Homebrew's on macOS. A machine without
# that exact library could not start the interface, so a copy travels in
# the bundle and the crypto library is pointed at it. (On Windows the
# runtime already carries its own.)
echo "::group::make the bundle self-contained"
for nif in "$out"/hub/lib/crypto-*/priv/lib/*.so; do
  dir=$(dirname "$nif")
  case "$(uname -s)" in
    Linux)
      lib=$(ldd "$nif" | awk '/libcrypto/ {print $3}')
      [ -n "$lib" ] || continue
      cp -L "$lib" "$dir/"
      patchelf --set-rpath '$ORIGIN' "$nif"
      ldd "$nif" | grep libcrypto
      ldd "$nif" | grep libcrypto | grep -q "$dir" ||
        { echo "::error::$nif does not use the bundled OpenSSL"; exit 1; }
      ;;
    Darwin)
      lib=$(otool -L "$nif" | awk '/libcrypto/ {print $1}')
      [ -n "$lib" ] || continue
      base=$(basename "$lib")
      if [ ! -f "$dir/$base" ]; then
        cp -L "$lib" "$dir/$base"
        chmod u+w "$dir/$base"
        install_name_tool -id "@loader_path/$base" "$dir/$base"
        codesign --force --sign - "$dir/$base"
      fi
      install_name_tool -change "$lib" "@loader_path/$base" "$nif"
      # Changing a binary breaks its signature, and Apple Silicon will not
      # load an unsigned one.
      codesign --force --sign - "$nif"
      ;;
  esac
done
if [ "$(uname -s)" = Darwin ]; then
  # Nothing in the bundle may point outside the system.
  stray=$(find "$out/hub" -type f \( -name '*.so' -o -name '*.dylib' -o -name 'beam.smp' \) -exec otool -L {} + |
    grep -E '^\s+(/opt/|/usr/local/)' || true)
  [ -z "$stray" ] || { echo "::error::the bundle links outside the system:"; echo "$stray"; exit 1; }
fi
echo "::endgroup::"

echo "::group::smoke test"
"$out/$exe" --version
# The interface with its built-in example data: it must refuse a request
# with no access token, and accept the token it was given.
port=47981
token=package-smoke-test-token-0123456789abcdef
PHX_SERVER=true CLANK_HUB_FAKE=1 CLANK_HUB_PORT=$port CLANK_HUB_TOKEN=$token \
  RELEASE_DISTRIBUTION=none "$out/hub/bin/$launcher" start &
hub_pid=$!
stop_hub() {
  if $windows; then
    # The launcher is a batch file; find the runtime by the port it holds.
    netstat -ano | grep ":$port " | grep LISTENING | awk '{print $NF}' | sort -u |
      while read -r pid; do taskkill //F //PID "$pid" > /dev/null 2>&1 || true; done
  else
    kill "$hub_pid" 2> /dev/null || true
  fi
}
trap stop_hub EXIT
code=000
for _ in $(seq 1 60); do
  code=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/" || true)
  [ "$code" != "000" ] && break
  sleep 1
done
signed_in=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/?token=$token" || true)
echo "without the token: $code, with it: $signed_in"
[ "$code" = "403" ] || { echo "::error::the packaged interface did not refuse a request with no token"; exit 1; }
[ "$signed_in" = "302" ] || { echo "::error::the packaged interface did not accept its token"; exit 1; }
stop_hub
trap - EXIT
echo "::endgroup::"

cd dist
if $windows; then
  archive="$name.zip"
  7z a "$archive" "$name" > /dev/null
else
  archive="$name.tar.gz"
  tar -czf "$archive" "$name"
fi
if command -v sha256sum > /dev/null; then
  sha256sum "$archive" > "$archive.sha256"
else
  shasum -a 256 "$archive" > "$archive.sha256"
fi
ls -l "$archive"
if [ -n "${GITHUB_OUTPUT:-}" ]; then
  echo "archive=dist/$archive" >> "$GITHUB_OUTPUT"
fi
