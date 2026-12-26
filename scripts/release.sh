#!/usr/bin/env bash
# Release a new version of DictaFlow for macOS:
#
#   ./scripts/release.sh 1.0.1 --notes "- What changed"
#   ./scripts/release.sh 1.0.1 --from-tag      # finish one that is tagged but not fully uploaded
#   ./scripts/release.sh --test-build          # build and test only; publishes nothing
#
# 1. Checks everything that could go wrong, and runs the tests.
# 2. Commits and pushes the version.
# 3. Builds, signs and notarizes the app, then starts it once to see that it works.
# 4. Tags the commit and pushes the tag.
# 5. Uploads the files, and last of all latest.json, so no app hears about a version before
#    its files are there. Installed apps offer it within four hours, or when they next start.
#
# Outside the repository, in ~/.config/dictaflow:
#   updater.key     signs updates. Without it, installed apps refuse every new version.
#   release-s3.env  the upload key: AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY,
#                   DICTAFLOW_RELEASE_ENDPOINT, DICTAFLOW_RELEASE_BUCKET
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONFIG_DIR="$HOME/.config/dictaflow"
UPDATER_KEY="$CONFIG_DIR/updater.key"
S3_ENV="$CONFIG_DIR/release-s3.env"
PUBLIC_URL="https://storage.bml.gg/dictaflow-releases"
CONF="$ROOT/src-tauri/tauri.conf.json"
BUNDLE="$ROOT/src-tauri/target/release/bundle"
APP="$BUNDLE/macos/DictaFlow.app"
OUT="$ROOT/src-tauri/target/release-files"

# shellcheck source=signing-common.sh
source "$ROOT/scripts/signing-common.sh"

die() { echo "Error: $*" >&2; exit 1; }
step() { printf '\n== %s ==\n' "$*"; }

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
published() { curl -fsS -o /dev/null -I "$PUBLIC_URL/$1" 2>/dev/null; }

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
    git diff --quiet HEAD || die "there are uncommitted changes"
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

if [[ -z "$NOTES" ]]; then
  if $FROM_TAG; then
    NOTES="$(git tag -l --format='%(contents:body)' "$TAG")"
  else
    LAST="$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true)"
    NOTES="$(git log --no-merges --format='- %s' ${LAST:+"$LAST..HEAD"} | grep -Ev '^- DictaFlow [0-9.]+$' || true)"
  fi
fi

if ! $FROM_TAG; then
  step "Tests"
  (
    cd src-tauri
    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
  )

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

  step "Build, sign and notarize"
  # Only this build makes the update package; it needs the key that ordinary builds don't have.
  rm -rf "$BUNDLE" "$FILES"
  mkdir -p "$FILES"
  (
    cd src-tauri
    TAURI_SIGNING_PRIVATE_KEY="$(<"$UPDATER_KEY")"
    export TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD=""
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

  step "Start it once"
  "$ROOT/scripts/smoke-macos.sh" "$APP"
  rm -rf "$APP" # or Spotlight shows two

  python3 - "$FILES" "$VERSION" "$PUBLIC_URL/$APP_ARCHIVE" "$APP_ARCHIVE.sig" "$NOTES" <<'PY'
import datetime, json, sys
folder, version, url, signature, notes = sys.argv[1:]
feed = {
    "version": version,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": {
        "darwin-aarch64": {"signature": open(f"{folder}/{signature}").read().strip(), "url": url}
    },
}
json.dump(feed, open(f"{folder}/latest.json", "w"), indent=2, ensure_ascii=False)
PY
fi

if $TEST_BUILD; then
  printf '\nBuilt and tested. Nothing was published. Files: %s\n' "$FILES"
  exit 0
fi

if ! $FROM_TAG; then
  git tag -a "$TAG" -m "DictaFlow $VERSION" -m "$NOTES"
  git push -q origin "$TAG"
fi

# --- Publish ---

step "Upload"
put() { s3 s3 cp --no-progress "$1" "s3://$(bucket)/$2" "${@:3}"; }
put "$FILES/$APP_ARCHIVE" "$APP_ARCHIVE"
put "$FILES/$DMG" "$DMG"
put "$FILES/$DMG" "DictaFlow-arm64.dmg" --cache-control no-cache
for file in "$APP_ARCHIVE" "$DMG"; do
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

**[Download for Mac (Apple silicon)]($PUBLIC_URL/$DMG)**" \
    || echo "The version is out, but its GitHub page is not. Run: gh release create $TAG"
fi

printf '\nReleased DictaFlow %s: %s/DictaFlow-arm64.dmg\n' "$VERSION" "$PUBLIC_URL"
