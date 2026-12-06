#!/usr/bin/env bash
# Gather the raw material for one version's changelog entry: every PR merged
# into main since a tag, with its body and its commit subjects, plus any commit
# pushed to main directly. Prints Markdown on stdout. No judgement happens here;
# the /release-notes skill (.claude/skills/release-notes) turns this into a
# draft for docs/changelog.md.
#
#   scripts/release-notes-input.sh                 since the newest v* tag, to HEAD
#   scripts/release-notes-input.sh v0.4.0          since v0.4.0, to HEAD
#   scripts/release-notes-input.sh v0.4.0 v0.4.1   between two refs
#
# PRs are found from the merge commits on main's first-parent line, not from a
# date search, so the list is exactly what the range contains. Their bodies come
# from `gh`; without it (or offline) the PR title and commits still print.
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

since="${1:-$(git describe --tags --abbrev=0 --match 'v[0-9]*' HEAD)}"
until="${2:-HEAD}"
git rev-parse --verify --quiet "$since^{commit}" >/dev/null || { echo "error: unknown ref '$since'" >&2; exit 1; }
git rev-parse --verify --quiet "$until^{commit}" >/dev/null || { echo "error: unknown ref '$until'" >&2; exit 1; }

have_gh=0
command -v gh >/dev/null && gh auth status >/dev/null 2>&1 && have_gh=1

echo "# Changes $since..$until"
echo
echo "Generated $(date +%Y-%m-%d) by scripts/release-notes-input.sh."
[ "$have_gh" = 1 ] || echo "gh unavailable: PR bodies omitted."
echo

direct=()
while IFS=' ' read -r sha subject; do
    pr=$(sed -n -E 's/^Merge pull request #([0-9]+) .*/\1/p' <<<"$subject")
    if [ -z "$pr" ]; then
        direct+=("$sha $subject")
        continue
    fi
    title=""
    body=""
    if [ "$have_gh" = 1 ]; then
        json=$(gh pr view "$pr" --json title,body 2>/dev/null || true)
        if [ -n "$json" ]; then
            title=$(jq -r '.title' <<<"$json")
            body=$(jq -r '.body // ""' <<<"$json")
        fi
    fi
    # Without gh, the merge commit's second line is the PR title.
    [ -n "$title" ] || title=$(git log -1 --format=%b "$sha" | head -1)
    echo "## PR #$pr: $title"
    echo
    if [ -n "$body" ]; then
        echo "### Description"
        echo
        printf '%s\n' "$body" | tr -d '\r'
        echo
    fi
    echo "### Commits"
    echo
    git log --no-merges --reverse --format='- %s' "$sha^1..$sha^2"
    echo
done < <(git log --first-parent --reverse --format='%h %s' "$since..$until")

if [ "${#direct[@]}" -gt 0 ]; then
    echo "## Commits pushed to main directly"
    echo
    for line in "${direct[@]}"; do
        echo "- ${line#* }"
    done
    echo
fi
