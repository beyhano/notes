#!/usr/bin/env bash
# Create a version bump commit, annotated release tag, and push them so the
# GitHub Actions "Release" workflow builds and publishes the Linux AppImage and
# Windows setup installer.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/release.sh [VERSION | patch | minor | major] [options]

VERSION may be X.Y.Z (a leading "v" is accepted). Without an argument the
current version from crates/notes-app/Cargo.toml is released as-is.

Options:
  --dry-run     Show what would happen without changing files, commit or tags
  --no-push     Create the release commit and tag locally, do not push them
  --no-checks   Skip fmt/clippy/test/build validation before releasing
  --wait        After pushing, wait for the GitHub Actions "Release" run (needs gh)
  -h, --help    Show this help

Examples:
  scripts/release.sh patch
  scripts/release.sh 0.2.0
  scripts/release.sh v1.0.0 --wait

Pushing a v* tag starts .github/workflows/release.yml, which builds
dist/linux/Notes-<version>-x86_64.AppImage and
dist/windows/Notes-Setup-<version>.exe and attaches them to a GitHub Release.
EOF
}

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP_MANIFEST="crates/notes-app/Cargo.toml"
LOCKFILE="Cargo.lock"

DRY_RUN=0
NO_PUSH=0
RUN_CHECKS=1
WAIT_FOR_RUN=0
VERSION_ARG=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) DRY_RUN=1 ;;
    --no-push) NO_PUSH=1 ;;
    --no-checks) RUN_CHECKS=0 ;;
    --wait) WAIT_FOR_RUN=1 ;;
    -h | --help)
      usage
      exit 0
      ;;
    -*)
      echo "error: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
    *)
      if [[ -n "$VERSION_ARG" ]]; then
        echo "error: more than one version argument given: '$VERSION_ARG' and '$1'" >&2
        exit 2
      fi
      VERSION_ARG="$1"
      ;;
  esac
  shift
done

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "error: not inside a git repository" >&2
  exit 1
fi

if [[ ! -f "$APP_MANIFEST" ]]; then
  echo "error: missing $APP_MANIFEST (run from the notes repository)" >&2
  exit 1
fi

current_version() {
  sed -n 's/^version = "\([^"]*\)"/\1/p' "$APP_MANIFEST" | head -n 1
}

bump_version() {
  local current="$1" part="$2"
  if [[ ! "$current" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
    echo "error: cannot bump non-simple version '$current' with '$part'" >&2
    exit 1
  fi
  local major="${BASH_REMATCH[1]}"
  local minor="${BASH_REMATCH[2]}"
  local patch="${BASH_REMATCH[3]}"
  case "$part" in
    major) echo "$((major + 1)).0.0" ;;
    minor) echo "${major}.$((minor + 1)).0" ;;
    patch) echo "${major}.${minor}.$((patch + 1))" ;;
  esac
}

CURRENT="$(current_version)"
if [[ -z "$CURRENT" ]]; then
  echo "error: could not read current version from $APP_MANIFEST" >&2
  exit 1
fi

if [[ -z "$VERSION_ARG" ]]; then
  VERSION="$CURRENT"
elif [[ "$VERSION_ARG" == "patch" || "$VERSION_ARG" == "minor" || "$VERSION_ARG" == "major" ]]; then
  VERSION="$(bump_version "$CURRENT" "$VERSION_ARG")"
else
  VERSION="${VERSION_ARG#v}"
fi

if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.-]+)?$ ]]; then
  echo "error: invalid version '$VERSION' (expected X.Y.Z, optionally with -prerelease)" >&2
  exit 1
fi

TAG="v$VERSION"

if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
  echo "error: tag $TAG already exists" >&2
  exit 1
fi

if [[ -n "$(git status --porcelain)" ]]; then
  echo "error: working tree is not clean; commit or stash changes first" >&2
  git status --short >&2
  exit 1
fi

BRANCH="$(git symbolic-ref --quiet --short HEAD || true)"
if [[ -z "$BRANCH" ]]; then
  echo "error: HEAD is detached; check out a branch before releasing" >&2
  exit 1
fi

if [[ "$VERSION" == "$CURRENT" ]]; then
  echo "Releasing current version $VERSION (no version bump needed)."
else
  echo "Bumping $CURRENT -> $VERSION"
fi
echo "Branch: $BRANCH"
echo "Tag:    $TAG"

if [[ "$DRY_RUN" == 1 ]]; then
  echo "Dry run: nothing changed."
  if [[ "$VERSION" != "$CURRENT" ]]; then
    echo "Would update: $APP_MANIFEST, $LOCKFILE"
    echo "Would commit: chore(release): $TAG"
  fi
  echo "Would create annotated tag: $TAG"
  if [[ "$NO_PUSH" == 1 ]]; then
    echo "Would keep commit/tag local (--no-push)."
  else
    echo "Would push: git push --atomic origin $BRANCH refs/tags/$TAG"
  fi
  exit 0
fi

if [[ "$RUN_CHECKS" == 1 ]]; then
  echo "==> Running validation (fmt, clippy, tests, build)"
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets --locked -- -D warnings
  # Serial test execution avoids parallel rust-lld link stalls with this
  # workspace's large debug test binaries.
  cargo test --workspace --locked -j 1
  cargo build -p notes --locked
fi

VERSION_CHANGED=0
if [[ "$VERSION" != "$CURRENT" ]]; then
  if ! command -v python3 >/dev/null 2>&1; then
    echo "error: python3 is required to update version files" >&2
    exit 1
  fi
  if ! python3 - "$APP_MANIFEST" "$LOCKFILE" "$VERSION" <<'PY'
import re
import sys
from pathlib import Path

manifest_path = Path(sys.argv[1])
lock_path = Path(sys.argv[2])
version = sys.argv[3]

manifest = manifest_path.read_text(encoding="utf-8")
updated_manifest, count = re.subn(
    r'(\[package\][^\[]*?^version = ")[^"]*(")',
    lambda m: m.group(1) + version + m.group(2),
    manifest,
    count=1,
    flags=re.MULTILINE | re.DOTALL,
)
if count != 1:
    raise SystemExit(f"could not find package version in {manifest_path}")
manifest_path.write_text(updated_manifest, encoding="utf-8")

lock = lock_path.read_text(encoding="utf-8")
pattern = re.compile(
    r'(\[\[package\]\]\nname = "notes"\nversion = ")[^"]*(")',
    re.MULTILINE,
)
updated_lock, count = pattern.subn(
    lambda m: m.group(1) + version + m.group(2),
    lock,
    count=1,
)
if count != 1:
    raise SystemExit(f'could not find the notes package entry in {lock_path}')
lock_path.write_text(updated_lock, encoding="utf-8")
PY
  then
    echo "error: failed to update version files" >&2
    git checkout -- "$APP_MANIFEST" "$LOCKFILE" 2>/dev/null || true
    exit 1
  fi
  VERSION_CHANGED=1
  if ! cargo metadata --format-version 1 --locked --no-deps >/dev/null; then
    echo "error: version update left Cargo.lock inconsistent" >&2
    git checkout -- "$APP_MANIFEST" "$LOCKFILE" 2>/dev/null || true
    exit 1
  fi
fi

if [[ "$VERSION_CHANGED" == 1 ]]; then
  git add "$APP_MANIFEST" "$LOCKFILE"
  git commit -q -m "chore(release): $TAG"
  echo "Committed version bump: $(git log --oneline -1)"
fi

git tag -a "$TAG" -m "Release $TAG"
echo "Created tag $TAG"

if [[ "$NO_PUSH" == 1 ]]; then
  echo "Done (local only; tag $TAG not pushed)."
  exit 0
fi

if ! git remote get-url origin >/dev/null 2>&1; then
  echo "error: no 'origin' remote configured; tag $TAG was created locally" >&2
  exit 1
fi

HEAD_SHA="$(git rev-parse HEAD)"
git push --atomic origin "$BRANCH" "refs/tags/$TAG"
echo "Pushed $BRANCH and $TAG; the Release workflow will build the AppImage and Windows setup."

if [[ "$WAIT_FOR_RUN" == 1 ]]; then
  if ! command -v gh >/dev/null 2>&1; then
    echo "warning: gh CLI not found; open the repository's Actions tab to monitor the run." >&2
    exit 0
  fi
  RUN_ID=""
  for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do
    RUN_ID="$(gh run list --workflow release.yml --limit 20 \
      --json databaseId,headSha --jq ".[] | select(.headSha == \"$HEAD_SHA\") | .databaseId" \
      2>/dev/null | head -n 1)"
    if [[ -n "$RUN_ID" ]]; then
      break
    fi
    sleep 5
  done
  if [[ -z "$RUN_ID" ]]; then
    echo "warning: could not find the Release workflow run yet; check the Actions tab." >&2
    exit 0
  fi
  echo "Waiting for workflow run $RUN_ID"
  gh run watch "$RUN_ID" --exit-status
fi
