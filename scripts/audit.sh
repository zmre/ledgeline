#!/usr/bin/env bash
# Advisory scans of both lockfiles: Cargo.lock (cargo-audit, RUSTSEC) and
# bun.lock, the root of the bun workspace (bun audit, GitHub advisory DB).
#
# This is the ONE place the ignore lists live. CI and the daily scheduled run
# (.github/workflows/audit.yml) and `just audit` / `just pre-push` all call it,
# so a laptop and CI cannot disagree about what is ignored.
#
# Usage: scripts/audit.sh [rust|spa|all]    (default: all)
#
# Each half runs in its own minimal dev shell (`.#audit`, `.#spaAudit`; see
# flake.nix for why they are separate from `.#default`). Both need the network:
# the advisory DBs are fetched at run time, which is also why neither can be a
# `checks.` derivation.
set -euo pipefail

cd "$(dirname "$0")/.."

rust_audit() {
  # RUSTSEC-2024-0429 (glib < 0.20, `VariantStrIter` unsoundness), the one
  # Dependabot used to raise, is gone: wry 0.58 / tao 0.38 / muda 0.22 moved
  # the Linux stack to gtk 0.19, so the lockfile has glib 0.22 only
  # (2026-11-30). It had been assessed NOT AFFECTED (no caller of
  # `Variant::array_iter_str`, and the GTK subtree is Linux-only).
  #
  # Nothing is --ignored here. zip 8.6.0's RUSTSEC-2026-0367/0368/0369 were,
  # until calamine 0.37 moved to zip 9 (2026-10-30, zip 9.1.3).
  nix develop -L .#audit -c cargo-audit audit
}

spa_audit() {
  # Neither ignored advisory reaches a user. Ledgeline ships ONE
  # artifact out of web/: the static bundle in web/build, embedded into the Rust binary by
  # rust-embed and served by our own axum server. There is no Node runtime
  # and no SvelteKit server — adapter-static emits only _app/, index.html,
  # robots.txt and an icon.
  #
  # Every claim below was CHECKED against the built bundle rather than
  # assumed, with `grep -r <marker> web/build/_app`.
  #
  # Ledgeline Reporter ships the same way (reporter/web/build: the SPA and
  # its report-page widget) and also bundles exceljs. Every marker named
  # below was absent from `reporter/web/build` too, checked 2026-12-08 for
  # its first release (plan 57 phase 9). Re-check all shipped bundles,
  # web/, invoicer/web/ and reporter/web/, when this list is touched.
  #
  #   deepmerge  GHSA-gcqx-w48m-w2h4 (low)
  #     `@sveltejs/vite-plugin-svelte > deepmerge`, a devDependency the Vite
  #     plugin uses at build time to merge its own config objects. Nothing
  #     user-supplied is merged, and deepmerge is not in the bundle
  #     (`isMergeableObject` / `mergeObject` / `deepmerge` absent from
  #     web/build/_app, checked 2026-10-29). No fixed release exists: 4.3.1
  #     is the latest and the advisory covers >=4.2.0 <=4.3.1, which is also
  #     why `bun audit fix` has nothing to offer and main's daily audit went
  #     red on 2026-10-28.
  #
  #   minimatch  GHSA-g3hv-75wg-m249 (moderate, published 2026-10-30)
  #     DoS via globparts amplification in minimatch < 11.0.1. Three copies:
  #     10.x under eslint and typescript-eslint (devDependencies, matching
  #     our own config globs at lint time) and 3.x under
  #     `exceljs > archiver > archiver-utils > glob@7`, which globs only
  #     when archiver adds a directory from disk; Ledgeline never does, and
  #     none of it is in the bundle (`minimatch` / `GLOBSTAR` / `globparts` /
  #     `archiver-utils` / `readdir-glob` absent from web/build/_app,
  #     checked 2026-10-30). There is no 3.x/5.x/10.x backport, and an
  #     `overrides` pin to 11 was tried and BREAKS glob 7 (`glob.sync`
  #     throws reading `rawGlob.charAt`: v11 changed the parsed set glob 7
  #     walks), and bun cannot scope an override to one consumer.
  #
  #   glob  GHSA-c6wh-w8c3-cv3g (moderate, published 2026-12)
  #     An absolute `ignore` pattern is bypassed when `root`/`cwd` contains
  #     braces, glob <= 14.0.5. Our only copy is glob@7.2.3 under
  #     `exceljs > archiver > archiver-utils > glob`, the same chain as the
  #     minimatch 3.x entry above: archiver globs only when adding a directory
  #     from disk, which Ledgeline never does, and it passes no `ignore`. Not
  #     in the bundle (`archiver-utils` / `readdir-glob` / `fs.realpath` /
  #     `GLOBSTAR` absent from web/build/_app, checked 2026-12-04). The fix is
  #     14.0.6; there is no 7.x backport (7.2.3 is the last 7.x) and glob 14
  #     is not API-compatible with archiver-utils.
  #
  #   unzipper  GHSA-2756-j7rr-9464 (high, published 2026-12-07)
  #     Zip Slip arbitrary file write in unzipper <= 0.12.3. Our only copy is
  #     unzipper@0.10.14 under `exceljs > unzipper`, used solely by exceljs's
  #     Node streaming reader (lib/stream/xlsx/workbook-reader.js), which
  #     extracts nothing to disk and which we never call: Ledgeline only
  #     WRITES workbooks, in the browser, from exceljs's browser build. Not in
  #     the bundle (`unzipper` / `fstream` / `bluebird` / `big-integer` /
  #     `buffer-indexof` absent from web/build/_app, checked 2026-12-07). The
  #     fix is 0.12.4; exceljs 4.4.0 (still the latest) wants ^0.10.11 and
  #     there is no 0.10.x backport.
  #
  #   (minimatch GHSA-3924-r96c-gp9w, low, 11.0.6–11.0.9 under invoicer's
  #   eslint, was FIXED, not ignored: bun.lock hand-edited to 11.0.10 on
  #   2026-12-04.)
  #
  #   WHAT WOULD MAKE THESE ACTIONABLE: a deepmerge release past 4.3.1
  #   (hand-edit the bun.lock entry as below and drop that --ignore), or
  #   vite-plugin-svelte dropping deepmerge; eslint/typescript-eslint moving
  #   to minimatch 11 AND exceljs/archiver moving off glob 7 (then drop the
  #   minimatch and glob --ignores, overriding to ^11 if only one side moved);
  #   exceljs moving to unzipper >= 0.12.4 (drop the unzipper --ignore).
  #   Re-check whenever this list is touched, and drop any --ignore whose
  #   package has since been bumped past the advisory (the postcss and nanoid
  #   ignores went that way on 2026-10-14, cookie GHSA-pxg6-pf52-xh8x with
  #   the SvelteKit 3 upgrade, which moved kit onto cookie 2, and uuid
  #   GHSA-w5hq-g745-h8pq on 2026-10-30 via web/package.json's `overrides`:
  #   exceljs 4.4.0, still the latest, wants uuid 8 but only calls the CJS
  #   `v4`, which uuid 11 still exports — drop that override when exceljs
  #   moves off uuid 8).
  #
  #   NEW ADVISORY WITH A PATCH RELEASE: fix the lockfile, don't add an
  #   --ignore. `bun update` re-resolves the whole tree (and rewrites
  #   package.json ranges), so for a transitive bump hand-edit the one
  #   bun.lock entry instead — version + `dist.integrity` from
  #   registry.npmjs.org/<pkg>/<ver> — then `bun install --frozen-lockfile`
  #   to prove bun accepts it, then `just audit`.
  nix develop -L .#spaAudit -c bash -c 'bun audit \
    --ignore=GHSA-gcqx-w48m-w2h4 \
    --ignore=GHSA-g3hv-75wg-m249 \
    --ignore=GHSA-c6wh-w8c3-cv3g \
    --ignore=GHSA-2756-j7rr-9464'
}

case "${1:-all}" in
  rust) rust_audit ;;
  spa) spa_audit ;;
  all)
    # Both, even if the first fails, so one run reports everything.
    status=0
    rust_audit || status=1
    spa_audit || status=1
    exit "$status"
    ;;
  *)
    echo "usage: $0 [rust|spa|all]" >&2
    exit 2
    ;;
esac
