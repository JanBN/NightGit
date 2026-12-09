#!/usr/bin/env bash
# Publishes a macOS release: version, changelog, tests, universal DMG, master, tag, GitHub release.
# Usage: scripts/macos/release.sh [minor | patch | major | nobump]   (default: minor)
#
# All the work happens in a temporary git worktree. Your checkout, branches and tags
# stay as they were until you confirm the push and the push succeeds.
set -euo pipefail

# shellcheck source=scripts/macos/common.sh
. "$(cd "$(dirname "$0")" && pwd)/common.sh"

TMP=""
WORKTREE=""
TAG=""
TAG_CREATED=0
PUSHED=0

cleanup() {
    local status=$?
    trap - EXIT
    if [ "$TAG_CREATED" = 1 ] && [ "$PUSHED" = 0 ]; then
        git -C "$ROOT" tag -d "$TAG" >/dev/null 2>&1 || true
    fi
    if [ -n "$WORKTREE" ] && [ -d "$WORKTREE" ]; then
        git -C "$ROOT" worktree remove --force "$WORKTREE" >/dev/null 2>&1 || true
        # The release build shared target/, make the next normal build recompile the app.
        touch "$ROOT/src/main.rs" 2>/dev/null || true
    fi
    if [ -n "$TMP" ]; then
        rm -rf "$TMP"
        git -C "$ROOT" worktree prune >/dev/null 2>&1 || true
    fi
    if [ "$status" != 0 ] && [ "$PUSHED" = 0 ]; then
        echo
        echo "Nothing was released. Your repository is as it was before."
    fi
    exit "$status"
}

main() {
    local part branch src_sha current version slug use_gh perm base_sha rel_sha notes dmg dmg_name today

    part="${1:-minor}"
    [ "$#" -le 1 ] || die "Usage: release.sh [minor | patch | major | nobump]"
    case "$part" in
        patch | minor | major | nobump) ;;
        *) die "Unknown argument '$part'. Use minor, patch, major or nobump." ;;
    esac

    require_macos
    setup_env
    check_prerequisites
    cd "$ROOT"

    # --- checks, nothing is changed here -------------------------------------
    say "Checking the repository"
    branch="$(git symbolic-ref --quiet --short HEAD)" || die "No branch is checked out."
    case "$branch" in
        macos | master) ;;
        *) die "Release from branch 'macos' (or 'master'), you are on '$branch'." ;;
    esac
    if [ -n "$(git status --porcelain)" ]; then
        git status --short
        die "There are uncommitted changes. Commit them first:
  git add -A && git commit -m \"...\"
or put them aside with: git stash -u"
    fi
    [ -n "$(git config user.name || true)" ] && [ -n "$(git config user.email || true)" ] ||
        die "git does not know who you are:
  git config --global user.name \"Your Name\"
  git config --global user.email \"you@example.com\""

    git fetch --tags origin || die "git fetch failed. Check the network and your GitHub sign-in."
    git rev-parse --verify --quiet refs/remotes/origin/master >/dev/null || die "origin/master not found."
    if git rev-parse --verify --quiet "refs/remotes/origin/$branch" >/dev/null; then
        [ "$(git rev-list --count "HEAD..origin/$branch")" = 0 ] ||
            die "origin/$branch has commits you do not have. Run: git pull"
    fi
    if git rev-parse --verify --quiet refs/heads/master >/dev/null; then
        git merge-base --is-ancestor refs/heads/master refs/remotes/origin/master ||
            [ "$branch" = master ] ||
            die "Your local master has commits that are not on GitHub. Push or remove them first."
    fi
    src_sha="$(git rev-parse HEAD)"
    base_sha="$(git rev-parse refs/remotes/origin/master)"

    current="$(cargo_version Cargo.toml)"
    version="$(next_version "$current" "$part")" || die "Cannot understand version '$current' in Cargo.toml."
    TAG="v$version"
    if git rev-parse --verify --quiet "refs/tags/$TAG" >/dev/null; then
        die "Tag $TAG already exists. Pick another bump (patch, minor, major)."
    fi
    if [ -n "$(git ls-remote --tags origin "refs/tags/$TAG")" ]; then
        die "Tag $TAG already exists on GitHub. Pick another bump (patch, minor, major)."
    fi
    changelog_has_section CHANGELOG.md Unreleased || die "CHANGELOG.md has no '## Unreleased' heading."
    if changelog_has_section CHANGELOG.md "$version"; then
        die "CHANGELOG.md already has a section for $version."
    fi

    say "Checking that you may push"
    git push --dry-run origin "$src_sha:refs/heads/$branch" >/dev/null 2>&1 ||
        die "A test push to origin failed. The easiest way to sign in:
  brew install gh && gh auth login     (answer Yes to authenticating Git)"

    slug="$(git remote get-url origin |
        sed -e 's#^git@github\.com:##' -e 's#^ssh://git@github\.com/##' \
            -e 's#^https://[^/]*github\.com/##' -e 's#/$##' -e 's#\.git$##')"

    use_gh=1
    if ! command -v gh >/dev/null 2>&1; then
        use_gh=0
        echo "The GitHub CLI (gh) is not installed. To publish the release automatically:"
    elif ! gh auth status --hostname github.com >/dev/null 2>&1; then
        use_gh=0
        echo "The GitHub CLI (gh) is not signed in. To publish the release automatically:"
    else
        perm="$(gh repo view "$slug" --json viewerPermission --jq .viewerPermission 2>/dev/null || true)"
        case "$perm" in
            ADMIN | MAINTAIN | WRITE) ;;
            *) die "The account signed in to gh cannot write to $slug. Check: gh auth status" ;;
        esac
    fi
    if [ "$use_gh" = 0 ]; then
        echo "  brew install gh && gh auth login"
        echo "  (without Homebrew: download it from https://cli.github.com)"
        ask "Continue without gh and upload the DMG on the GitHub website yourself?" ||
            die "Set up gh and run this script again."
    fi

    echo
    echo "Release plan"
    echo "  version:  $current -> $version   (tag $TAG)"
    echo "  from:     $branch $(git rev-parse --short "$src_sha")"
    echo "  into:     master of $slug"
    echo "  steps:    merge, update version and CHANGELOG.md, test, build universal DMG"
    echo "            then ask again before pushing anything"
    echo
    echo "Changelog for this release:"
    notes="$(changelog_section CHANGELOG.md Unreleased)"
    if [ -n "$notes" ]; then
        printf '%s\n' "$notes" | sed 's/^/  | /'
    else
        warn "The Unreleased section of CHANGELOG.md is empty."
    fi
    echo
    ask "Start?" || die "Cancelled."

    # --- work in a temporary worktree ----------------------------------------
    TMP="$(mktemp -d "${TMPDIR:-/tmp}/nightgit-release.XXXXXX")"
    trap cleanup EXIT
    trap 'exit 130' INT TERM
    WORKTREE="$TMP/work"
    git worktree add --detach "$WORKTREE" "$base_sha"
    cd "$WORKTREE"

    say "Merging $branch into master"
    if ! git merge --ff --no-edit -m "Merge branch '$branch' for $TAG" "$src_sha"; then
        git merge --abort >/dev/null 2>&1 || true
        die "master and $branch conflict. Merge master into $branch, solve the conflicts, then retry:
  git merge origin/master"
    fi

    say "Setting version $version"
    today="$(date +%Y-%m-%d)"
    set_cargo_toml_version Cargo.toml "$version" || die "Could not update Cargo.toml."
    set_cargo_lock_version Cargo.lock "$version" || die "Could not update Cargo.lock."
    changelog_release CHANGELOG.md "$version" "$today" || die "Could not update CHANGELOG.md."

    export NIGHTGIT_TARGET_DIR="$ROOT/target"
    export CARGO_TARGET_DIR="$ROOT/target"
    say "Running tests"
    cargo test || die "Tests failed."

    say "Building the universal DMG"
    bash "$WORKTREE/scripts/macos/build.sh" --universal || die "The build failed."
    dmg_name="$APP_NAME-$version-macos-universal.dmg"
    mkdir -p "$ROOT/dist"
    cp "$WORKTREE/dist/$dmg_name" "$ROOT/dist/$dmg_name"
    dmg="$ROOT/dist/$dmg_name"

    git add Cargo.toml Cargo.lock CHANGELOG.md
    if ! git diff --cached --quiet; then
        git commit -m "Release $TAG"
    fi
    rel_sha="$(git rev-parse HEAD)"

    {
        changelog_section CHANGELOG.md "$version"
        echo
        echo "### Installing on macOS"
        echo
        echo "Open the DMG and drag NightGit to Applications. The app is not notarized by Apple, so macOS blocks it at first:"
        echo "go to System Settings > Privacy & Security and click **Open Anyway**, or run"
        echo
        echo '```sh'
        echo "xattr -dr com.apple.quarantine /Applications/NightGit.app"
        echo '```'
        echo
        echo "Requires macOS $MIN_MACOS or newer and git (\`xcode-select --install\`)."
    } >"$TMP/notes.md"

    # --- publish ---------------------------------------------------------------
    echo
    echo "Everything is built. The DMG you are about to publish:"
    echo "  $dmg"
    echo "You can open and try it now, before answering."
    echo
    echo "Publishing will:"
    echo "  - push $(git rev-parse --short "$rel_sha") to master$([ "$branch" = master ] || echo " and $branch")"
    echo "  - push the tag $TAG"
    if [ "$use_gh" = 1 ]; then
        echo "  - create the public GitHub release $TAG on $slug with the DMG"
    fi
    echo
    ask "Publish?" || die "Cancelled before publishing. The DMG stays in dist/."

    git tag -a "$TAG" -m "$APP_NAME $version" "$rel_sha"
    TAG_CREATED=1
    if [ "$branch" = master ]; then
        git push --atomic origin "$rel_sha:refs/heads/master" "refs/tags/$TAG" ||
            die "The push was rejected."
    else
        git push --atomic origin "$rel_sha:refs/heads/master" "$rel_sha:refs/heads/$branch" "refs/tags/$TAG" ||
            die "The push was rejected."
    fi
    PUSHED=1

    # Bring the local branches up to date. A failure here does not affect the release.
    git -C "$ROOT" merge --ff-only "$rel_sha" >/dev/null ||
        warn "Could not update your local $branch. Run: git pull"
    if [ "$branch" != master ] && git -C "$ROOT" rev-parse --verify --quiet refs/heads/master >/dev/null; then
        git -C "$ROOT" branch -f master "$rel_sha" >/dev/null 2>&1 ||
            warn "Could not update your local master."
    fi

    if [ "$use_gh" = 1 ]; then
        if gh release create "$TAG" "$dmg" --repo "$slug" --verify-tag \
            --title "$APP_NAME $version" --notes-file "$TMP/notes.md"; then
            say "Released: https://github.com/$slug/releases/tag/$TAG"
            return 0
        fi
        warn "The code and the tag are pushed, but creating the GitHub release failed."
    fi

    cp "$TMP/notes.md" "$ROOT/dist/release-notes-$version.md"
    echo
    echo "Finish the release in the browser:"
    echo "  1. open https://github.com/$slug/releases/new?tag=$TAG"
    echo "  2. title: $APP_NAME $version"
    echo "  3. notes: copy from $ROOT/dist/release-notes-$version.md"
    echo "  4. attach: $dmg"
    echo "  5. click 'Publish release'"
    echo "If a draft or an empty release $TAG already exists there, edit it and attach the DMG."
    open -R "$dmg" 2>/dev/null || true
    open "https://github.com/$slug/releases/new?tag=$TAG" 2>/dev/null || true
}

# One line on purpose: bash has read the whole script before git updates this file.
main "$@"; exit
