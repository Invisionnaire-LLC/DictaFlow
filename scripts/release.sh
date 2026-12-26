#!/usr/bin/env bash
# Release a new version of DictaFlow for macOS, Windows and Linux:
#
#   ./scripts/release.sh 1.0.1 --notes "- What changed"
#   ./scripts/release.sh 1.0.1                       # again: only the platforms not out yet
#   ./scripts/release.sh 1.0.1 --platforms windows   # only these (comma-separated)
#   ./scripts/release.sh --test-build [--platforms windows]   # build and test; publishes nothing
#
# 1. Checks everything that could go wrong, and runs the tests.
# 2. Commits and pushes the version.
# 3. Builds all three at once and starts each to see that it works. The Mac app is built, signed
#    and notarized here; the build machine makes the Windows and Linux ones (build-on-server.sh).
# 4. Publishes each platform that passed. One that fails never holds back the others: fix it,
#    commit, and run the same command, which does only what is missing.
#
# Publishing a platform uploads its files and, last of all, its update feed, so no app hears about
# a version before its files are there. Installed apps offer it within four hours, or when they
# next start. The first platform out tags the commit v<version>. One that needed a later commit
# also gets v<version>-<platform>, so it is known what each was built from.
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

VERSION="" NOTES="" ONLY="" TEST_BUILD=false
while [[ $# -gt 0 ]]; do
  case "$1" in
    --notes) NOTES="${2:?--notes needs text}"; shift ;;
    --platforms) ONLY="${2:?--platforms needs names, like mac,windows}"; shift ;;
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

# The Mac and Linux builds finish first, so they are out while Windows is still being tested.
PLATFORMS="mac linux windows"
if [[ -n "$ONLY" ]]; then
  for platform in ${ONLY//,/ }; do
    [[ " $PLATFORMS " == *" $platform "* ]] || die "\"$platform\" is not mac, windows or linux"
  done
  WANTED=""
  for platform in $PLATFORMS; do
    [[ ",$ONLY," != *",$platform,"* ]] || WANTED="$WANTED $platform"
  done
  PLATFORMS="$WANTED"
fi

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
put() { s3 s3 cp --no-progress "$1" "s3://$(bucket)/$2" "${@:3}"; }
tagged() { git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; }

# What a platform is called in the update feed.
feed_key() {
  case "$1" in
    mac) echo darwin-aarch64 ;;
    windows) echo windows-x86_64 ;;
    linux) echo linux-x86_64 ;;
  esac
}

if [[ "$PLATFORMS" == *windows* || "$PLATFORMS" == *linux* ]]; then
  [[ -n "$BUILD_HOST" ]] || die "$CONFIG_DIR/build-host is missing"
  build_host "test -e $SERVER/toolchain/ready" \
    || die "the build machine does not answer, or is not set up (build-server-setup.sh)"
fi
git diff --quiet HEAD || die "there are uncommitted changes"
mkdir -p "$OUT"

if ! $TEST_BUILD; then
  [[ -f "$S3_ENV" ]] || die "$S3_ENV is missing"
  command -v aws >/dev/null || die "the aws command is not installed"
  gh auth status >/dev/null 2>&1 || die "gh is not signed in to GitHub"

  # latest.json says what is out. Never replace that or go below it.
  LIVE="$OUT/live.json"
  live() { s3 s3 cp --quiet "s3://$(bucket)/latest.json" "$LIVE"; }
  live || die "the storage server does not answer (releases only work on the home network)"
  ALREADY="$(python3 - "$LIVE" "$VERSION" <<'PY'
import json, sys
live, version = json.load(open(sys.argv[1])), sys.argv[2]
number = lambda text: [int(part) for part in text.split(".")]
if number(live["version"]) > number(version):
    sys.exit(f"Error: {live['version']} is already out, and it is newer than {version}")
if live["version"] == version:
    print(" ".join(live["platforms"]))
PY
  )" || exit 1
  WANTED=""
  for platform in $PLATFORMS; do
    if [[ " $ALREADY " == *" $(feed_key "$platform") "* ]]; then
      echo "$platform: $VERSION is already out"
    else
      WANTED="$WANTED $platform"
    fi
  done
  PLATFORMS="$WANTED"
  [[ -n "$PLATFORMS" ]] || die "there is nothing left to release for $VERSION"

  git fetch -q --tags origin
  [[ "$(git branch --show-current)" == main ]] || die "releases are made from main"
  if tagged; then
    [[ "$(current_version)" == "$VERSION" ]] \
      || die "the code is at $(current_version) by now: release that version instead"
    git merge-base --is-ancestor "$TAG" HEAD || die "main does not contain $TAG"
  fi
  # Untracked notes are fine; an untracked file that would end up in the app is not.
  [[ -z "$(git ls-files --others --exclude-standard dist src-tauri scripts)" ]] \
    || die "there are untracked files in dist, src-tauri or scripts"
  git push --dry-run -q origin main || die "cannot push to origin"
fi

# --- Build ---

FILES="$OUT/$VERSION"
if $TEST_BUILD; then FILES="$OUT/test"; fi
APP_ARCHIVE="DictaFlow-$VERSION-arm64.app.tar.gz"
DMG="DictaFlow-$VERSION-arm64.dmg"
SETUP="DictaFlow-$VERSION-x64-setup.exe"
APPIMAGE="DictaFlow-$VERSION-x64.AppImage"

# The files of a platform; the first is the one that updates install.
files_of() {
  case "$1" in
    mac) echo "$APP_ARCHIVE $DMG" ;;
    windows) echo "$SETUP" ;;
    linux) echo "$APPIMAGE" ;;
  esac
}

if [[ -z "$NOTES" ]]; then
  if tagged; then
    NOTES="$(git tag -l --format='%(contents:body)' "$TAG")"
  else
    LAST="$(git describe --tags --abbrev=0 --match 'v*' --exclude '*-*' 2>/dev/null || true)"
    NOTES="$(git log --no-merges --format='- %s' ${LAST:+"$LAST..HEAD"} | grep -Ev '^- DictaFlow [0-9.]+$' || true)"
  fi
fi

# Builds and tests one of the other two on the build machine, and brings the file back.
build_other() {
  local platform="$1" file="$2" folder="$SERVER/work/$1" out="$SERVER/work/out-$1"
  build_host "systemctl is-active -q dictaflow-$platform" && { echo "another build is running"; return 1; }
  build_host "rm -rf $folder && mkdir -p $folder"
  git archive "$COMMIT" | build_host "tar -x -C $folder"
  build_host "systemd-run --quiet --collect --pipe --wait --unit=dictaflow-$platform --property=Nice=10 \
    $SERVER/enter bash /work/$platform/scripts/build-on-server.sh $platform $(git rev-parse --short "$COMMIT") /work/out-$platform"
  if [[ "$platform" == windows ]]; then
    build_host "timeout -k 10 600 bash $folder/scripts/smoke-wine.sh $out/*-setup.exe"
  else
    build_host "timeout -k 10 400 $SERVER/enter bash -c '/work/linux/scripts/smoke-linux.sh /work/out-linux/*.AppImage'"
  fi
  build_host "cat $out/*" >"$FILES/$file"
  sign_update "$file"
}

# The key never leaves this Mac, so files from the build machine are signed here.
sign_update() {
  TAURI_SIGNING_PRIVATE_KEY="$(<"$UPDATER_KEY")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
    cargo tauri signer sign "$FILES/$1" >/dev/null
  [[ -s "$FILES/$1.sig" ]]
}

build_mac() {
  rm -rf "$BUNDLE"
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
  git diff --quiet "$COMMIT" -- dist src-tauri || die "the code changed while the Mac app was being built"
  codesign --verify --deep --strict "$APP"
  spctl --assess --type execute "$APP" || die "macOS would not open this app"
  xcrun stapler validate -q "$APP" || die "the notarization ticket is missing"
  mv "$BUNDLE/macos/DictaFlow.app.tar.gz" "$FILES/$APP_ARCHIVE"
  mv "$BUNDLE/macos/DictaFlow.app.tar.gz.sig" "$FILES/$APP_ARCHIVE.sig"
  mv "$BUNDLE"/dmg/DictaFlow_*.dmg "$FILES/$DMG"
  "$ROOT/scripts/smoke-macos.sh" "$APP"
  rm -rf "$APP" # or Spotlight shows two
}

build() {
  if [[ "$1" == mac ]]; then build_mac; else build_other "$1" "$(files_of "$1")"; fi
  echo "$COMMIT" >"$FILES/$1.ready"
}

# Built and tested from this same commit by an earlier run that could not upload it.
ready() { ! $TEST_BUILD && [[ "$(cat "$FILES/$1.ready" 2>/dev/null)" == "$COMMIT" ]]; }

# --- Publish ---

publish() {
  local platform="$1" key file newest
  key="$(feed_key "$platform")"
  tagged || git tag -a "$TAG" "$COMMIT" -m "DictaFlow $VERSION" -m "$NOTES"
  git push -q origin "refs/tags/$TAG"

  for file in $(files_of "$platform"); do put "$FILES/$file" "$file"; done
  for file in $(files_of "$platform"); do
    [[ "$(curl -fsS "$PUBLIC_URL/$file" | shasum -a 256)" == "$(shasum -a 256 <"$FILES/$file")" ]] \
      || die "$PUBLIC_URL/$file is not the file that was uploaded. $platform was not announced"
  done
  # Permanent links to the newest, for the README and the website.
  case "$platform" in
    mac) file="$DMG" newest=DictaFlow-arm64.dmg ;;
    windows) file="$SETUP" newest=DictaFlow-Setup.exe ;;
    linux) file="$APPIMAGE" newest=DictaFlow.AppImage ;;
  esac
  put "$FILES/$file" "$newest" --cache-control no-cache

  # Last: from here on, installed apps see the version. Each platform has its own feed, so one
  # that is behind keeps the version it has. Apps up to 1.0.2 read latest.json, and so does this
  # script, to know what is out.
  live
  python3 - "$FILES" "$LIVE" "$VERSION" "$NOTES" "$key" "$PUBLIC_URL" "$(files_of "$platform")" <<'PY'
import datetime, json, sys
folder, live, version, notes, key, public, files = sys.argv[1:]
name = files.split()[0]
feed = {
    "version": version,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": {key: {
        "signature": open(f"{folder}/{name}.sig").read().strip(),
        "url": f"{public}/{name}",
    }},
}
json.dump(feed, open(f"{folder}/latest-{key}.json", "w"), indent=2, ensure_ascii=False)
before = json.load(open(live))
if before["version"] == version:
    feed["platforms"] = {**before["platforms"], **feed["platforms"]}
json.dump(feed, open(f"{folder}/latest.json", "w"), indent=2, ensure_ascii=False)
PY
  for file in "latest-$key.json" latest.json; do
    put "$FILES/$file" "$file" --content-type application/json --cache-control no-cache
  done

  if [[ "$(git rev-parse "$TAG^{commit}")" != "$COMMIT" ]]; then
    { git tag -a "$TAG-$platform" "$COMMIT" -m "DictaFlow $VERSION for $platform" \
      && git push -q origin "refs/tags/$TAG-$platform"; } \
      || echo "$platform is out, but the tag $TAG-$platform was not pushed"
  fi
  github_page || echo "$platform is out, but the GitHub page of $TAG is not up to date"
}

# GitHub gets the notes and links to what is out; the files stay on our own server.
github_page() {
  local links="" text
  add() { if grep -q "\"$1\"" "$FILES/latest.json"; then links="$links${links:+ · }[$2]($PUBLIC_URL/$3)"; fi; }
  add darwin-aarch64 "Mac (Apple silicon)" "$DMG"
  add windows-x86_64 "Windows 10 and 11" "$SETUP"
  add linux-x86_64 "Linux (AppImage)" "$APPIMAGE"
  text="$NOTES

**Download:** $links"
  if gh release view "$TAG" >/dev/null 2>&1; then
    gh release edit "$TAG" --notes "$text"
  else
    gh release create "$TAG" --verify-tag --title "DictaFlow $VERSION" --notes "$text"
  fi
}

# --- Tests and the version ---

# Whatever stops the release from here on shows in the module.
# shellcheck disable=SC2086
progress begin "$VERSION" "$NOTES" tests $PLATFORMS
$TEST_BUILD || progress beat $$ &
trap 'progress fail "The release stopped. Its output says why."' EXIT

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

COMMIT="$(git rev-parse HEAD)"

# --- Build all at once, and publish each that passes ---

step "Build and test:$PLATFORMS"
LOGS="$OUT/logs"
mkdir -p "$FILES" "$LOGS"
for platform in $PLATFORMS; do
  if ready "$platform"; then
    : &
  else
    for file in $(files_of "$platform"); do rm -f "$FILES/$file" "$FILES/$file.sig"; done
    rm -f "$FILES/$platform.ready"
    progress start "$platform" "Building and testing"
    (set -e; build "$platform") >"$LOGS/$platform.log" 2>&1 &
  fi
  printf -v "BUILD_$platform" %s $!
done

DONE="" FAILED=""
for platform in $PLATFORMS; do
  build="BUILD_$platform"
  if ! wait "${!build}"; then
    FAILED="$FAILED $platform"
    echo "$platform FAILED. The end of $LOGS/$platform.log:" >&2
    tail -n 25 "$LOGS/$platform.log" >&2
    progress fail "$(tail -n 25 "$LOGS/$platform.log")" "$platform"
    continue
  fi
  echo "$platform: built and tested"
  if ! $TEST_BUILD; then
    progress start "$platform" "Publishing"
    # In the background because "set -e" does nothing inside an "if".
    (set -e; publish "$platform") &
    if ! wait $!; then
      FAILED="$FAILED $platform"
      echo "$platform: publishing did not finish" >&2
      progress fail "$platform was built, but publishing it did not finish. The release's output says why." "$platform"
      continue
    fi
    echo "$platform: $VERSION is out"
  fi
  progress end "$platform"
  DONE="$DONE $platform"
done

trap - EXIT
if $TEST_BUILD; then
  printf '\nNothing was published. Passed:%s. Failed:%s. Files: %s\n' "${DONE:- none}" "${FAILED:- none}" "$FILES"
elif [[ -z "$FAILED" ]]; then
  progress finish
  printf '\nReleased DictaFlow %s for%s: %s\n' "$VERSION" "$DONE" "$PUBLIC_URL"
else
  SUMMARY="Out:${DONE:- none}. Not out:$FAILED. Fix it, commit and run the same command: it does only what is missing."
  progress finish "$SUMMARY"
  printf '\nDictaFlow %s. %s\n' "$VERSION" "$SUMMARY" >&2
fi
[[ -z "$FAILED" ]]
