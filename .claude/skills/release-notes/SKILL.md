---
name: release-notes
description: Draft the next version's entry in docs/changelog.md from the PRs and commits since the last release tag, for the maintainer to review and edit before the release. Use when preparing a Ledgeline release, bumping the version, or when asked to write or update release notes or the changelog.
---

# Drafting release notes

`docs/changelog.md` is the single source of release notes. It's part of the manual, and the release workflow publishes a version's section as the GitHub Release body (`scripts/release.sh notes X.Y.Z` prints exactly what will be published). The full process is in `docs/development/releasing.md` under "Release notes".

You write a **draft**. The maintainer reviews and edits it in the version-bump PR. Never tag, push or publish anything as part of this skill.

## Steps

1. **Pick the version.** Use the version the user names, otherwise ask. Compare it with `scripts/release.sh current`: if they differ, the bump hasn't happened yet. That's fine, because the entry can land before or with the bump.
2. **Gather the input.**

   ```sh
   scripts/release-notes-input.sh > /tmp/release-notes-input.md          # newest v* tag..HEAD
   scripts/release-notes-input.sh v0.4.1 main > /tmp/release-notes-input.md
   ```

   It lists every PR merged on main's first-parent line, with its description and commit subjects, plus any commits pushed straight to main. It needs `gh` for PR descriptions.
3. **Check the current state of each change, not just its PR text.** PR descriptions go stale: an integration PR's "still to do" list may be done by merge time, and a later PR may undo an earlier one. Where a description is vague or contradicts the commits, read the commit bodies (`git log -1 --format=%B <sha>`) or the diff, and look at the docs page the change touched. Don't add a version's history to its entry: describe what a user upgrading from the previous release gets.
4. **Write the section** at the top of `docs/changelog.md`, under the intro and above the previous version, headed `## X.Y.Z (unreleased)`. If the section already exists, merge the new changes into it and keep the maintainer's edits.
5. **Show the result.** Report the draft, list each `<!-- check: … -->` note you left, and name anything you left out on purpose that the maintainer might want included. Point at `scripts/release.sh notes X.Y.Z` for a preview of the published body (it refuses while the heading says "unreleased"; that's expected).

## What goes in

Subsections, in this order, each only if it has entries:

- `### Upgrading`: anything a user must know or do when upgrading. That covers breaking changes, changed defaults, dropped platforms, numbers that change, files written differently, and settings that moved. Lead with this. It may open with one plain sentence before the bullets.
- `### New`: features and new pages of the app.
- `### Changed`: behaviour that differs and isn't a fix.
- `### Fixed`: bugs a user could have hit **in the previous release**. A bug introduced and fixed within this release's own work is not a fix; leave it out.

Leave out: CI, tests, e2e, fixtures, goldens, benchmarks, refactors, formatting, dependency bumps and audit ignores without a user-visible effect, plan and build-log commits, work-package names (`WP5`, `plan 55`, `D9`), docs-only changes (unless a whole new guide appears), and internal API or wire shapes. Developer-facing changes to the published crates or CLI flags do count.

## Style

- Plain and matter-of-fact. Say what changed and where to find it. No marketing ("powerful", "seamless", "we're excited"), no exclamation marks.
- One bullet per user-visible change. Start a big feature with a bold name and a full stop (`- **Lot tracking.** …`), then one to three sentences. Small items need no bold lead.
- Use the app's own names for things: tab names, menu paths with →, setting names in bold, keys as `<kbd>L</kbd>`, hledger syntax in backticks.
- Link to the manual page that explains a feature, with a relative link from `docs/` (`[Lots](holdings/lots.md)`). `release.sh notes` turns these into site URLs for GitHub. Check that every linked file and `#anchor` exists.
- End a main item with its PR link: `([#150](https://github.com/zmre/ledgeline/pull/150))`. Several PRs can be listed together. Omit the link for small follow-ups.
- Name both apps where it matters: "Ledgeline Invoicer" for invoicer changes, and say when something is iOS or Windows only.
- Keep it short. A release with fifty commits usually fits in ten to twenty bullets.
- Put `<!-- check: question -->` on a line after any bullet you are unsure of (behaviour you couldn't confirm, whether something counts as breaking). `release.sh check vX.Y.Z` refuses to ship while any remain.

## When the maintainer is done

They replace `(unreleased)` with nothing and add a `Released YYYY-MM-DD.` line under the heading, as the earlier entries have. `scripts/release.sh check vX.Y.Z` then passes, and the release workflow checks it again before it builds anything.

Also remind them to refresh the repo-activity journal before tagging: `just git-journal` appends the latest commits, issues, PRs and stars to `git.journal` at the repo root (plan 56), and the result is committed with the release.
