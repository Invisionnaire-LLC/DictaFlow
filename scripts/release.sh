#!/usr/bin/env bash
# Release a new version of DictaFlow for macOS, Windows and Linux:
#
#   ./scripts/release.sh 1.0.1 --notes "- What changed"
#   ./scripts/release.sh 1.0.1 --from-tag      # finish one that is tagged but not fully uploaded
#   ./scripts/release.sh --test-build          # build and test only; publishes nothing
#
# 1. Checks everything that could go wrong, and runs the tests.
# 2. Commits and pushes the version.
# 3. Builds all three at once and starts each to see that it works. The Mac app is built, signed
#    and notarized here; the build machine makes the Windows and Linux ones (build-on-server.sh).
#    If one fails, nothing is published.
# 4. Tags the commit and pushes the tag.
# 5. Uploads the files, and last of all latest.json, so no app hears about a version before
#    its files are there. Installed apps offer it within four hours, or when they next start.
#
# Outside the repository, in ~/.config/dictaflow:
#   updater.key     signs updates. Without it, installed apps refuse every new version.
#   release-s3.env  the upload key: AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY,
#                   DICTAFLOW_RELEASE_ENDPOINT, DICTAFLOW_RELEASE_BUCKET
#   build-host      the SSH name of the build machine, set up with build-server-setup.sh
#
# release-progress.json says how far it is, for CodeForge's Release module.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONFIG_DIR="$HOME/.config/dictaflow"
UPDATER_KEY="$CONFIG_DIR/updater.key"
S3_ENV="$CONFIG_DIR/release-s3.env"
BUILD_HOST="$(cat "$CONFIG_DIR/build-host" 2>/dev/null || true)"
SERVER=/srv/dictaflow
PUBLIC_URL="https://storage.bml.gg/dictaflow-releases"
CONF="$ROOT/src-tauri/tauri.conf.json"
BUNDLE="$ROOT/src-tauri/target/release/bundle"
APP="$BUNDLE/macos/DictaFlow.app"
OUT="$ROOT/src-tauri/target/release-files"

# shellcheck source=signing-common.sh
source "$ROOT/scripts/signing-common.sh"

die() { echo "Error: $*" >&2; exit 1; }
step() { printf '\n== %s ==\n' "$*"; }
progress() { $TEST_BUILD || python3 "$ROOT/scripts/release_progress.py" "$@" || true; }

# --- Arguments ---

VERSION="" NOTES="" FROM_TAG=false TEST_BUILD=false
while [[ $# -gt 0 ]]; do
  case "$1" in
    --notes) NOTES="${2:?--notes needs text}"; shift ;;
    --from-tag) FROM_TAG=true ;;
    --test-build) TEST_BUILD=true ;;
    -*) die "unknown option $1" ;;
    *) VERSION="$1" ;;
  esac
  shift
done

current_version() { python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$CONF"; }
if $TEST_BUILD; then VERSION="$(current_version)"; fi
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "give a version, like 1.0.1"
TAG="v$VERSION"
cd "$ROOT"

# --- Checks before anything is built ---

step "Checks"
[[ "$(uname -sm)" == "Darwin arm64" ]] || die "releases are made on a Mac with Apple silicon"
[[ -f "$UPDATER_KEY" ]] || die "$UPDATER_KEY is missing"
load_release_env "$ROOT"
IDENTITY="$(resolve_developer_id_identity || true)"
[[ -n "$IDENTITY" ]] || die "no Developer ID certificate in the keychain"
export_notary_env || die "no notarization key in scripts/apple-release.env"

# The upload key is only ever passed to `aws`, never to the build.
s3() {
  (
    unset AWS_PROFILE AWS_SESSION_TOKEN
    set -a
    # shellcheck disable=SC1090
    source "$S3_ENV"
    set +a
    AWS_REGION=us-east-1 AWS_EC2_METADATA_DISABLED=true \
      aws --endpoint-url "$DICTAFLOW_RELEASE_ENDPOINT" "$@"
  )
}
bucket() { ( source "$S3_ENV" && echo "$DICTAFLOW_RELEASE_BUCKET" ); }
build_host() { ssh -o BatchMode=yes -o ConnectTimeout=10 "$BUILD_HOST" "$@"; }
published() { curl -fsS -o /dev/null -I "$PUBLIC_URL/$1" 2>/dev/null; }

if ! $FROM_TAG; then
  [[ -n "$BUILD_HOST" ]] || die "$CONFIG_DIR/build-host is missing"
  build_host "test -e $SERVER/toolchain/ready" \
    || die "the build machine does not answer, or is not set up (build-server-setup.sh)"
  git diff --quiet HEAD || die "there are uncommitted changes"
fi

if ! $TEST_BUILD; then
  [[ -f "$S3_ENV" ]] || die "$S3_ENV is missing"
  command -v aws >/dev/null || die "the aws command is not installed"
  gh auth status >/dev/null 2>&1 || die "gh is not signed in to GitHub"
  s3 s3 ls "s3://$(bucket)/" >/dev/null || die "the storage server does not answer (releases only work on the home network)"

  # Never replace or go below what people already have.
  LATEST="$(curl -fsS "$PUBLIC_URL/latest.json" 2>/dev/null \
    | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])' 2>/dev/null || true)"
  if [[ -n "$LATEST" ]]; then
    [[ "$LATEST" != "$VERSION" ]] || die "$VERSION is already out"
    [[ "$(printf '%s\n' "$LATEST" "$VERSION" | sort -V | tail -1)" == "$VERSION" ]] \
      || die "$LATEST is already out, and it is newer than $VERSION"
  fi

  git fetch -q --tags origin
  if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
    $FROM_TAG || die "the tag $TAG exists already (use --from-tag to finish it)"
    [[ -f "$OUT/$VERSION/latest.json" ]] || die "the files of $VERSION are not in $OUT any more"
  else
    ! $FROM_TAG || die "there is no tag $TAG"
    [[ "$(git branch --show-current)" == main ]] || die "releases are made from main"
    # Untracked notes are fine; an untracked file that would end up in the app is not.
    [[ -z "$(git ls-files --others --exclude-standard dist src-tauri scripts)" ]] \
      || die "there are untracked files in dist, src-tauri or scripts"
    git push --dry-run -q origin main || die "cannot push to origin"
  fi
fi

# --- Build ---

FILES="$OUT/$VERSION"
APP_ARCHIVE="DictaFlow-$VERSION-arm64.app.tar.gz"
DMG="DictaFlow-$VERSION-arm64.dmg"
SETUP="DictaFlow-$VERSION-x64-setup.exe"
APPIMAGE="DictaFlow-$VERSION-x64.AppImage"

if [[ -z "$NOTES" ]]; then
  if $FROM_TAG; then
    NOTES="$(git tag -l --format='%(contents:body)' "$TAG")"
  else
    LAST="$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true)"
    NOTES="$(git log --no-merges --format='- %s' ${LAST:+"$LAST..HEAD"} | grep -Ev '^- DictaFlow [0-9.]+$' || true)"
  fi
fi

# Builds and tests one of the other two on the build machine, and brings the file back.
build_other() {
  local platform="$1" file="$2" folder="$SERVER/work/$1" out="$SERVER/work/out-$1"
  progress start "$platform"
  build_host "systemctl is-active -q dictaflow-$platform" && { echo "another build is running"; return 1; }
  build_host "rm -rf $folder && mkdir -p $folder"
  git archive HEAD | build_host "tar -x -C $folder"
  build_host "systemd-run --quiet --collect --pipe --wait --unit=dictaflow-$platform --property=Nice=10 \
    $SERVER/enter bash /work/$platform/scripts/build-on-server.sh $platform $(git rev-parse --short HEAD) /work/out-$platform"
  if [[ "$platform" == windows ]]; then
    build_host "timeout -k 10 600 bash $folder/scripts/smoke-wine.sh $out/*-setup.exe"
  else
    build_host "timeout -k 10 400 $SERVER/enter bash -c '/work/linux/scripts/smoke-linux.sh /work/out-linux/*.AppImage'"
  fi
  build_host "cat $out/*" >"$FILES/$file"
  sign_update "$file"
  progress end "$platform"
}

# The key never leaves this Mac, so files from the build machine are signed here.
sign_update() {
  TAURI_SIGNING_PRIVATE_KEY="$(<"$UPDATER_KEY")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
    cargo tauri signer sign "$FILES/$1" >/dev/null
  [[ -s "$FILES/$1.sig" ]]
}

build_mac() {
  progress start mac
  (
    cd src-tauri
    TAURI_SIGNING_PRIVATE_KEY="$(<"$UPDATER_KEY")"
    export TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD=""
    # Only this build makes the update package; it needs the key that ordinary builds don't have.
    cargo tauri build --bundles app,dmg \
      --config "$(write_tauri_signing_config "$ROOT" "$IDENTITY")" \
      --config '{"bundle":{"createUpdaterArtifacts":true}}' \
      -- --locked
  )
  codesign --verify --deep --strict "$APP"
  spctl --assess --type execute "$APP" || die "macOS would not open this app"
  xcrun stapler validate -q "$APP" || die "the notarization ticket is missing"
  mv "$BUNDLE/macos/DictaFlow.app.tar.gz" "$FILES/$APP_ARCHIVE"
  mv "$BUNDLE/macos/DictaFlow.app.tar.gz.sig" "$FILES/$APP_ARCHIVE.sig"
  mv "$BUNDLE"/dmg/DictaFlow_*.dmg "$FILES/$DMG"
  "$ROOT/scripts/smoke-macos.sh" "$APP"
  rm -rf "$APP" # or Spotlight shows two
  progress end mac
}

# Whatever stops the release from here on shows in the module.
if $FROM_TAG; then
  progress begin "$VERSION" "$NOTES" upload
else
  progress begin "$VERSION" "$NOTES" tests mac windows linux tag upload
fi
$TEST_BUILD || progress beat $$ &
trap 'progress fail "The release stopped. Its output says why."' EXIT

if ! $FROM_TAG; then
  step "Tests"
  progress start tests
  (
    cd src-tauri
    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
  )
  progress end tests

  if ! $TEST_BUILD && [[ "$(current_version)" != "$VERSION" ]]; then
    step "Version $VERSION"
    python3 - "$ROOT/src-tauri" "$(current_version)" "$VERSION" <<'PY'
import sys
folder, old, new = sys.argv[1:]
for name, before, after in [
    ("tauri.conf.json", f'"version": "{old}"', f'"version": "{new}"'),
    ("Cargo.toml", f'name = "dictaflow"\nversion = "{old}"', f'name = "dictaflow"\nversion = "{new}"'),
    ("Cargo.lock", f'name = "dictaflow"\nversion = "{old}"', f'name = "dictaflow"\nversion = "{new}"'),
]:
    path = f"{folder}/{name}"
    text = open(path).read()
    if text.count(before) != 1:
        sys.exit(f"version {old} not found in {name}")
    open(path, "w").write(text.replace(before, after))
PY
    git commit -q -m "DictaFlow $VERSION" -- src-tauri/tauri.conf.json src-tauri/Cargo.toml src-tauri/Cargo.lock
  fi
  $TEST_BUILD || git push -q origin main

  step "Build and test for Mac, Windows and Linux"
  rm -rf "$BUNDLE" "$FILES"
  mkdir -p "$FILES"
  LOGS="$OUT/logs"
  rm -rf "$LOGS"
  mkdir -p "$LOGS"
  (set -e; build_mac) >"$LOGS/mac.log" 2>&1 &
  MAC=$!
  (set -e; build_other windows "$SETUP") >"$LOGS/windows.log" 2>&1 &
  WINDOWS=$!
  (set -e; build_other linux "$APPIMAGE") >"$LOGS/linux.log" 2>&1 &
  LINUX=$!
  FAILED=""
  for build in "mac $MAC" "windows $WINDOWS" "linux $LINUX"; do
    name="${build% *}"
    if wait "${build#* }"; then
      echo "$name: built and tested"
    else
      FAILED="$FAILED $name"
      echo "$name FAILED. The end of $LOGS/$name.log:" >&2
      tail -25 "$LOGS/$name.log" >&2
      progress fail "$(tail -25 "$LOGS/$name.log")" "$name"
    fi
  done
  [[ -z "$FAILED" ]] || die "nothing was published; these failed:$FAILED"

  python3 - "$FILES" "$VERSION" "$PUBLIC_URL" "$NOTES" \
    "darwin-aarch64=$APP_ARCHIVE" "windows-x86_64=$SETUP" "linux-x86_64=$APPIMAGE" <<'PY'
import datetime, json, sys
folder, version, public, notes, *files = sys.argv[1:]
platforms = {}
for entry in files:
    platform, name = entry.split("=")
    signature = open(f"{folder}/{name}.sig").read().strip()
    platforms[platform] = {"signature": signature, "url": f"{public}/{name}"}
feed = {
    "version": version,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": platforms,
}
json.dump(feed, open(f"{folder}/latest.json", "w"), indent=2, ensure_ascii=False)
PY
fi

if $TEST_BUILD; then
  trap - EXIT
  printf '\nBuilt and tested. Nothing was published. Files: %s\n' "$FILES"
  exit 0
fi

if ! $FROM_TAG; then
  progress start tag
  git tag -a "$TAG" -m "DictaFlow $VERSION" -m "$NOTES"
  git push -q origin "$TAG"
  progress end tag
fi

# --- Publish ---

step "Upload"
progress start upload
put() { s3 s3 cp --no-progress "$1" "s3://$(bucket)/$2" "${@:3}"; }
put "$FILES/$APP_ARCHIVE" "$APP_ARCHIVE"
put "$FILES/$DMG" "$DMG"
put "$FILES/$SETUP" "$SETUP"
put "$FILES/$APPIMAGE" "$APPIMAGE"
# Permanent links to the newest, for the README and the website.
put "$FILES/$DMG" "DictaFlow-arm64.dmg" --cache-control no-cache
put "$FILES/$SETUP" "DictaFlow-Setup.exe" --cache-control no-cache
put "$FILES/$APPIMAGE" "DictaFlow.AppImage" --cache-control no-cache
for file in "$APP_ARCHIVE" "$DMG" "$SETUP" "$APPIMAGE"; do
  published "$file" || die "$PUBLIC_URL/$file does not download. Nothing was announced; run again with --from-tag"
done
# Last: from here on, installed apps see the version.
put "$FILES/latest.json" "latest.json" --content-type application/json --cache-control no-cache

step "GitHub release page"
# GitHub gets the notes and a link; the files stay on our own server.
if gh release view "$TAG" >/dev/null 2>&1; then
  echo "$TAG is already there"
else
  gh release create "$TAG" --verify-tag --title "DictaFlow $VERSION" --notes "$NOTES

**Download:** [Mac (Apple silicon)]($PUBLIC_URL/$DMG) · [Windows 10 and 11]($PUBLIC_URL/$SETUP) · [Linux (AppImage)]($PUBLIC_URL/$APPIMAGE)" \
    || echo "The version is out, but its GitHub page is not. Run: gh release create $TAG"
fi

progress end upload
progress finish
trap - EXIT
printf '\nReleased DictaFlow %s for Mac, Windows and Linux: %s\n' "$VERSION" "$PUBLIC_URL"
