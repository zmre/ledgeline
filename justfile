# Ledgeline task runner. Run `just --list` for an overview.

# Start the SvelteKit dev server. The SPA talks to the in-process Ledgeline
# engine, so run the engine alongside it (e.g. `just serve-engine`) in another shell.
dev:
    cd web && bun run dev

# Run the front-end suite: BOTH vitest projects, `unit` (node) and `components`
# (jsdom, mounted .svelte files), in web/, the shared packages/ui and
# invoicer/web and reporter/web (all have the same two projects). See web/README.md for
# which to write.
# Run unit + component tests (vitest)
test:
    cd web && bun run test:unit
    cd packages/ui && bun run test:unit
    cd invoicer/web && bun run test:unit
    cd reporter/web && bun run test:unit

# Run only the pure-function tests (vitest --project=unit)
test-node:
    cd web && bun run test:node
    cd packages/ui && bun run test:node
    cd invoicer/web && bun run test:node
    cd reporter/web && bun run test:node

# Run only the mounted-component tests (vitest --project=components)
test-components:
    cd web && bun run test:components
    cd packages/ui && bun run test:components
    cd invoicer/web && bun run test:components
    cd reporter/web && bun run test:components

# Without LEDGELINE_API_URL the *.integration.test.ts suites report as SKIPPED, so
# plain `just test` never exercises the fixture→engine→JSON→decode→rendered-string
# path at all. Local twin of the CI `e2e` job's first half.
# Run the round-trip contract tests against a live engine (vitest)
test-integration port="5055":
    #!/usr/bin/env bash
    set -euo pipefail
    # PINNED, not the random per-process token: the probe below and the vitest
    # suite both have to know it. Every wire and /api route is token-gated, so an
    # unauthenticated probe gets a 401 and `curl -fsS` exits 22.
    export LEDGELINE_TOKEN=ledgeline-integration-token
    # The server must never read the developer's own ~/.hledger.conf.
    export LEDGELINE_IGNORE_USER_HLEDGER_CONF=1
    # The suite PATCHes /api/ui-prefs, which otherwise saves to the developer's
    # own ui-prefs.toml in the config dir; browser mode reads and writes no
    # settings file, so UI prefs stay with the client.
    export LEDGELINE_UI_PREFS_IN_BROWSER=1
    # No protected files: a test must never ask the Mac for its disk images.
    export LEDGELINE_LOCKED_BOOKS_FAKE="$PWD/target/no-protected-files"
    cargo build -p ledgeline --features test-fakes
    ./target/debug/ledgeline --server fixtures/sample.journal --port {{port}} &
    server=$!
    trap 'kill "$server" 2>/dev/null || true' EXIT
    auth=(-H "Authorization: Bearer $LEDGELINE_TOKEN")
    for _ in $(seq 1 60); do
        curl -fsS "${auth[@]}" http://127.0.0.1:{{port}}/version >/dev/null 2>&1 && break
        sleep 0.5
    done
    # Fails loudly if the engine never came up OR the token is wrong — better
    # here than as a confusing wall of 401s inside the test suite.
    curl -fsS "${auth[@]}" http://127.0.0.1:{{port}}/version
    cd web && LEDGELINE_API_URL=http://127.0.0.1:{{port}} bun run test:unit

# playwright.config.ts launches ../target/debug/ledgeline as the fixture API
# server, so build it first ($LEDGELINE_BIN overrides that path, as CI does to
# point at the Nix-built real-SPA binary).
#
# The SPA is built BEFORE the binary, deliberately: e2e/csp.same-origin.e2e.ts
# loads the app from the engine itself, and a debug binary serves whatever
# build.rs mirrored into crates/ledgeline-server/spa/ when it was compiled —
# the placeholder on a fresh checkout, which makes that spec skip. The config's
# own `bun run build` (for `bun run preview`) then runs again; it takes seconds.
# `--features test-fakes` so the engine honours `LEDGELINE_FEED_FAKE=<dir>`:
# bank-sync specs run against fixtures/feeds/fake-bridge/, never a
# real bank feed, and a release build can't be pointed at fake data.
# Run e2e tests (playwright)
e2e:
    cd web && bun run build
    cargo build -p ledgeline --features test-fakes
    cd web && bun run test:e2e

# The invoicer's suite (invoicer/web/e2e), set up as `e2e`'s is but on the
# invoicer's own ports so it can run beside Ledgeline's: servers on 5199
# (accrual), 5198 (empty), 5197 (cash), 5196 (Settings, over cash) and 5195
# (Settings with no ledgeline.toml), each over a scratch copy under target/,
# and 4273 (the SPA's `vite preview`). playwright.config.ts lists them. The SPA is built
# before the binary for the same reason: e2e/csp.same-origin.e2e.ts loads the
# SPA the server embeds. $LEDGELINE_INVOICER_BIN overrides the binary.
# Run the invoicer's e2e tests (playwright)
invoicer-e2e:
    cd invoicer/web && bun run build
    cargo build -p ledgeline-invoicer --features test-fakes
    cd invoicer/web && bun run test:e2e

# Reporter's suite (reporter/web/e2e): servers on 5181 (books),
# 5182 (live updates) and 5183 (the assistant, with a scripted model), each
# over a scratch copy under target/. The specs load the SPA the server
# embeds, so it is built before the binary, with the test fakes the
# assistant spec needs (LEDGELINE_AI_FAKE). Needs hledger ($LEDGELINE_HLEDGER,
# else PATH). $LEDGELINE_REPORTER_BIN overrides the binary.
# Run Reporter's e2e tests (playwright)
reporter-e2e:
    cd reporter/web && bun run build
    cargo build -p ledgeline-reporter --features test-fakes
    cd reporter/web && bun run test:e2e

# The SPA is built before the binary for the same reason as `e2e`: every docs
# shot loads the app the engine itself embeds (same-origin, as the packaged app
# does), so a binary compiled before the SPA would serve the placeholder page.
# Not part of `e2e`: these specs are `*.docs.ts` under web/docs-screenshots/.
# Regenerate the docs screenshots (docs/**/images/*.png)
docs-screenshots:
    cd web && bun run build
    cargo build -p ledgeline --features test-fakes
    cd web && bunx playwright test -c playwright.docs.config.ts

# The README / docs-home demo video (web/demo-video/, scripts/demo-video.sh):
# drives the app over staged fixture copies, records each shot's frames, and
# writes docs/images/demo.{webp,mp4,webm,gif} plus demo-poster.png. Same
# SPA-before-binary order as `docs-screenshots`. Review the files before
# committing them: they are binary and every regeneration changes them.
# Record the demo video and rebuild docs/images/demo.*
demo-video:
    cd web && bun run build
    cargo build -p ledgeline --features test-fakes
    cd web && bunx playwright test -c playwright.demo.config.ts
    scripts/demo-video.sh

# The Invoicer's and Reporter's demo videos, the same way: web/demo-video/invoicer.demo.ts
# and reporter.demo.ts, into docs/invoicer/images and docs/reporter/images.
# Record Ledgeline Invoicer's demo video
demo-video-invoicer:
    cd invoicer/web && bun run build
    cargo build -p ledgeline-invoicer --features test-fakes
    cd web && bunx playwright test -c playwright.demo-invoicer.config.ts
    scripts/demo-video.sh invoicer

# Record Ledgeline Reporter's demo video
demo-video-reporter:
    cd reporter/web && bun run build
    cargo build -p ledgeline-reporter --features test-fakes
    cd web && bunx playwright test -c playwright.demo-reporter.config.ts
    scripts/demo-video.sh reporter

# The Mobile page's pictures and video (docs/mobile/images), from the iOS
# simulator. macOS + Xcode only. Dated to the day it runs.
# Build the three iOS apps and retake docs/mobile/images
ios-docs-shots:
    ./apple/ios/build.sh --app ledgeline build
    ./apple/ios/build.sh --app invoicer build
    ./apple/ios/build.sh --app reporter build
    scripts/ios-docs-shots.sh

# Typecheck + svelte-check (web/, packages/ui, invoicer/web and reporter/web: svelte-check
# reports only on its own directory, so each is checked in its own right)
check:
    cd web && bun run check
    cd packages/ui && bun run check
    cd invoicer/web && bun run check
    cd reporter/web && bun run check

# CI's `spa` job runs the same four `bun run lint`s;
# it is in `pre-push` below too, so a push never finds out from CI.
# prettier --check + eslint over the SPAs and the shared UI package, and that no test run can reach real disk images
lint:
    bun scripts/check-stand-ins.ts
    cd web && bun run lint
    cd packages/ui && bun run lint
    cd invoicer/web && bun run lint
    cd reporter/web && bun run lint

# Advisory scans of Cargo.lock + bun.lock, with exactly CI's ignore lists.
# Needs the network. The lists, and why each entry is there, live in
# scripts/audit.sh.
# cargo audit + bun audit, as CI runs them
audit:
    ./scripts/audit.sh

# Instant: a diff against the merge base, no build. See the script for why a
# stale pin cannot be caught any other way before CI.
# Fail if bun.lock changed but the spaNodeModules hashes did not
spa-hash-check:
    ./scripts/check-spa-hash.sh

# aarch64-darwin locally; x86_64-linux on $LEDGELINE_LINUX_STORE (default
# ssh-ng://avalon).
# Re-pin spaNodeModulesHashes in flake.nix after a bun.lock change
repin-spa-hashes:
    ./scripts/repin-spa-hashes.sh

# Append this repo's new commits, issue/PR events, stars and traffic
# to git.journal at the repo root (crates/ledgeline-repo-journal). Run at release time
# (scripts/release.sh set reminds you) and commit the result with the release.
# Not part of pre-push: editing a tracked file during a push fails the hook.
# Needs `gh` logged in. The journal's own lines are left out of `loc:`.
# Record repo activity in git.journal (run before a release)
git-journal:
    cargo run -q -p ledgeline-repo-journal -- sync --fetch --file "{{justfile_directory()}}/git.journal"

# The local twin of what a PR is gated on. Every job in .github/workflows/ci.yml
# (and the audit jobs it calls from audit.yml) runs on `pull_request` with no
# `if:` and no `continue-on-error`, so all of them gate, and the recipes below
# are the ones a laptop can stand in for.
#
# Ordered cheapest-first so it fails fast. Measured at 1m54s on a warm cargo
# cache before `audit` joined (it adds the advisory-DB fetches), roughly half of
# that `engine-test`; cold, or after a Cargo.lock bump, it is a full workspace
# compile and several minutes.
#
# It IS the pre-push hook (`just-pre-push` in flake.nix's gitHooks). It used to
# be a command you had to remember, and the CI failures it would have caught
# kept happening anyway. `git push --no-verify` skips it when you mean to.
#
# `audit` is here even though new advisories arrive without any commit: the
# daily scheduled run in audit.yml catches those on main, and this catches the
# ones that landed since.
#
# `spa-hash-check` stands in for the one CI failure a Mac cannot rehearse:
# `nix build .#linuxDist` with a stale x86_64-linux spaNodeModules pin.
# spaNodeModules' outputHash is per-system and can only be generated ON the
# system it describes, so the check compares pins instead of building.
#
# `test` AND `test-integration`, because CI runs vitest twice: once with no
# engine (the `spa` job, which is what proves the suite is self-contained) and
# once against a live one (the `e2e` job, which un-skips the 25 `runIf` contract
# suites). Only the second would let an accidental hard dependency on a live
# engine through.
#
# No `build` step: the `e2e` recipe builds the SPA itself (before the binary,
# so the same-origin CSP spec sees the real shell).
#
# `timer-check` is the one step that goes beyond the PR gate: CI builds
# Ledgeline Timer only for a release, so on a Mac this is where it is built
# and its Rust half's tests run before a push. Elsewhere it does nothing.
#
# `e2e` is Ledgeline's browser suite only. Two more are left out to keep a push
# short, `invoicer-e2e` and `reporter-e2e`: CI runs both on every PR. Run them
# by hand after touching those apps.
# What CI gates a PR on, except the other two apps' browser tests; plus the Timer on a Mac
pre-push: version-check spa-hash-check audit engine-check lint check test test-integration engine-test timer-check e2e

# Regenerate the sample books both apps open ("Try with sample data", the
# Invoicer's sample): runs the invoicer's generator as of its reference date
# (ledgeline_core::sample_books::REFERENCE_DATE) and checks its output in as
# crates/ledgeline-core/src/sample_books/. Run it after changing
# fixtures/sample.journal or invoicer/crates/ledgeline-invoicer/src/sample.rs;
# a test fails until you do.
sample-books:
    cargo run -q -p ledgeline-invoicer --example sample_books -- crates/ledgeline-core/src

# Reporter's sample folders. Writes the
# generated journals under reporter/crates/reporter-core/samples/ as of
# reporter_core::samples::REFERENCE_DATE (the reports there are hand-written);
# a test fails until you run it after changing reporter-core/src/samples/.
# Regenerate Reporter's sample journals (reporter/crates/reporter-core/samples/)
reporter-samples:
    cargo run -q -p ledgeline-reporter-core --example samples -- reporter/crates/reporter-core/samples

# Regenerate golden report fixtures from fixtures/sample.journal via hledger CLI
golden:
    ./scripts/gen-golden.sh

# All three apps' icons and the Windows .icos, from graphics-sources/ and
# assets/*.icon. macOS + Xcode 26 only.
# Regenerate the derived logo/icon assets (Assets.car, ledgeline.png, favicons)
icons:
    ./scripts/gen-icons.sh

# Assert every fixtures/rules/ file is a rules file real hledger accepts. The
# Rust round-trip tests only prove we don't damage what we didn't touch; this is
# what keeps the corpus itself honest.
rules-check:
    ./scripts/check-rules-fixtures.sh

# Opt-in: it makes a few small images in a temp folder and attaches them, so
# Finder shows them for a moment. One test at a time, since each checks that all
# of its own are gone.
# Protected books against real encrypted disk images (macOS)
[macos]
locked-books-check:
    LEDGELINE_DISK_IMAGE_CHECK=1 cargo test -p ledgeline-shell --test locked_books_images --test locked_books_asif -- --test-threads 1

# For a person, never an agent or CI: it runs the real `diskutil`, on two small
# images of its own. About a minute, asks for nothing, and ends with PASS or
# FAIL. The recipe above rehearses the same steps with a stand-in.
# Protected books against real .asif images (macOS 26 or later; run it by hand)
[macos]
locked-books-check-asif:
    ./scripts/check-asif.sh /usr/sbin/diskutil

# Regenerate the rules-matching goldens in fixtures/import/match/golden/ from
# real `hledger print -O json` runs. Run this ONLY when a match fixture or the
# scoring signals changed on purpose — the committed goldens are what keep
# `cargo test` hermetic (no hledger required to run the scoring tests).
match-golden:
    ./scripts/gen-match-golden.sh

# The hledger-backed checks, all opt-in so `cargo test` stays hermetic. These
# are the only things that prove our output is syntax hledger actually accepts,
# rather than syntax we did not damage. See docs/development/imports-internals.md.
#
# Core tests run `hledger` off PATH and server tests read LEDGELINE_HLEDGER, so
# the chosen binary is shimmed in as `hledger` for both.
# The opt-in hledger-backed checks. `hledger` is 2.0 in the dev shell;
# `just hledger-checks hledger1` runs them against nixpkgs' 1.52.
# The import oracle's cases for an unreleased hledger branch run on
# $LEDGELINE_HLEDGER_BRANCH when it's set, and are skipped otherwise
# (docs/development/oracle.md).
hledger-checks bin="hledger":
    #!/usr/bin/env bash
    set -euo pipefail
    hl=$(command -v {{bin}})
    shim=$(mktemp -d)
    config=$(mktemp -d)
    trap 'rm -r "$shim" "$config"' EXIT
    ln -s "$hl" "$shim/hledger"
    export PATH="$shim:$PATH" LEDGELINE_HLEDGER="$hl"
    # Never the developer's own settings: a preference in their ui-prefs.toml
    # (autoSortJournal, say) or their ~/.hledger.conf changes what imports do.
    export LEDGELINE_CONFIG_DIR="$config" LEDGELINE_IGNORE_USER_HLEDGER_CONF=1
    hledger --version
    LEDGELINE_HLEDGER_RENDER_CHECK=1 cargo test -p ledgeline-core --test rules_hledger_render
    LEDGELINE_HLEDGER_CONVERT_CHECK=1 cargo test -p ledgeline-core --test convert_tabular
    LEDGELINE_HLEDGER_MATCH_CHECK=1 cargo test -p ledgeline-core --test matching
    LEDGELINE_HLEDGER_EXPORT_CHECK=1 cargo test -p ledgeline-core --test export_journal
    LEDGELINE_HLEDGER_GENERATE_CHECK=1 cargo test -p ledgeline-core --test rules_generate
    LEDGELINE_HLEDGER_SHARE_CHECK=1 cargo test -p ledgeline-core --test rules_share
    LEDGELINE_HLEDGER_REIMPORT_CHECK=1 cargo test -p ledgeline-core --test reimport
    LEDGELINE_HLEDGER_GROUPED_CSV_CHECK=1 cargo test -p ledgeline-core --test grouped_csv
    LEDGELINE_HLEDGER_SORT_CHECK=1 cargo test -p ledgeline-core --test sort
    LEDGELINE_HLEDGER_LAYOUT_CHECK=1 cargo test -p ledgeline-core --test journals
    LEDGELINE_HLEDGER_SCOPE_CHECK=1 cargo test -p ledgeline-core --test scope_statements --test scope_journal --test holdings_by_stock --test chart_bars --test suggest_hledger
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline-core --test reconcile
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline-core --test posting_status
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline-core --test reconcile_periods
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline-core --test reconcile_finish
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline --test reconcile_endpoints
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline --test import_endpoints
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline --test import_cli
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline --test qif_endpoints
    LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline --test review_rules_endpoints
    LEDGELINE_HLEDGER_SYNC_CHECK=1 cargo test -p ledgeline --test sync_endpoints
    LEDGELINE_HLEDGER_SYNC_CHECK=1 cargo test -p ledgeline --test protected_books_leaks
    LEDGELINE_HLEDGER_SYNC_CHECK=1 cargo test -p ledgeline --test sync_sources
    LEDGELINE_HLEDGER_SYNC_CHECK=1 cargo test -p ledgeline-reporter --lib app::sync::
    LEDGELINE_HLEDGER_QBJOURNAL_CHECK=1 cargo test -p ledgeline --test qb_journal_hledger_check
    LEDGELINE_HLEDGER_CONF_CHECK=1 cargo test -p ledgeline --test conf_endpoints
    LEDGELINE_HLEDGER_PROJECTION_CHECK=1 cargo test -p ledgeline-core --test projection_files
    LEDGELINE_HLEDGER_PROJECTION_CHECK=1 cargo test -p ledgeline-core --lib every_period_form_fires_on_hledger_s_dates
    LEDGELINE_HLEDGER_PROJECTION_CHECK=1 cargo test -p ledgeline --test scenario_declarations
    LEDGELINE_HLEDGER_AUTO_CHECK=1 cargo test -p ledgeline-core --test auto_journal
    LEDGELINE_HLEDGER_EXPORT_CHECK=1 cargo test -p ledgeline-core --test export_csv
    LEDGELINE_HLEDGER_NEW_LEDGER_CHECK=1 cargo test -p ledgeline-core --test new_ledger
    LEDGELINE_HLEDGER_WRITER_CHECK=1 cargo test -p ledgeline-core --test writer_roundtrip
    LEDGELINE_HLEDGER_WRITER_CHECK=1 cargo test -p ledgeline-core --test journal_text
    LEDGELINE_HLEDGER_LOTS_CHECK=1 cargo test -p ledgeline-core --test lots_corpus
    LEDGELINE_HLEDGER_CONVERSION_CHECK=1 cargo test -p ledgeline-core --test report_conversions
    LEDGELINE_HLEDGER_CONVERSION_CHECK=1 cargo test -p ledgeline-core --test budget_conversions
    LEDGELINE_HLEDGER_CONVERSION_CHECK=1 cargo test -p ledgeline-core --test insights_conversions
    LEDGELINE_HLEDGER_CONVERSION_CHECK=1 cargo test -p ledgeline-core --test projection_conversions
    LEDGELINE_HLEDGER_BARE_CHECK=1 cargo test -p ledgeline-core --test bare_number_parsing
    LEDGELINE_HLEDGER_ACCOUNT_TAGS_CHECK=1 cargo test -p ledgeline-core --test account_directive_tags
    LEDGELINE_HLEDGER_ORACLE_CHECK=1 cargo test -p ledgeline-core --test oracle_import
    LEDGELINE_HLEDGER_ORACLE_CHECK=1 cargo test -p ledgeline-core --test implied_costs
    LEDGELINE_HLEDGER_ORACLE_CHECK=1 cargo test -p ledgeline-core --test import_written_costs
    LEDGELINE_HLEDGER_ORACLE_CHECK=1 cargo test -p ledgeline-core --test import_written_style
    LEDGELINE_HLEDGER_ORACLE_CHECK=1 cargo test -p ledgeline-core --test native_check
    LEDGELINE_HLEDGER_ORACLE_CHECK=1 cargo test -p ledgeline-reporter-core --test oracle_reports
    LEDGELINE_HLEDGER_ORACLE_CHECK=1 cargo test -p ledgeline-reporter-core --test oracle_flags

# Regenerate the oracle goldens (fixtures/oracle/) from hledger: the import
# corpus, then the report and flags corpora, then the `hledger check` verdicts
# in fixtures/native-check/. Rerun after an hledger bump and review the
# diff. `just oracle-corpus hledger1` captures with 1.52 instead.
# See docs/development/oracle.md.
oracle-corpus bin="hledger":
    HLEDGER={{bin}} ./scripts/gen-import-corpus.sh
    HLEDGER={{bin}} ./scripts/gen-report-corpus.sh
    HLEDGER={{bin}} ./scripts/gen-report-corpus.sh fixtures/oracle/flags
    HLEDGER={{bin}} ./scripts/gen-native-check-golden.sh

# Snapshot raw hledger-web JSON API responses into fixtures/api/vVERSION/
snapshot-api:
    ./scripts/snapshot-api.sh

# The native /api/* wire has no schema codegen: 28 Rust `Wire*` structs are
# mirrored by hand in web/src/lib/api/nativeDecode.ts. Renaming a Rust field
# used to compile, typecheck and pass every test on both sides while the SPA
# quietly rendered $0.00. These committed bodies close that:
# native_wire_golden.rs replays each URI and compares BYTES, and
# nativeDecode.test.ts decodes these same files, so a rename fails on BOTH sides.
# Regenerate ONLY when the wire contract changed on purpose, and review the diff.
# Snapshot raw native /api/* JSON responses into fixtures/native/v1/
snapshot-native port="5078":
    #!/usr/bin/env bash
    set -euo pipefail
    # A pinned token, not a random one: the snapshot must be reproducible, and
    # this server only ever sees fixtures/sample.journal on loopback.
    export LEDGELINE_TOKEN=ledgeline-native-fixture-token
    # The server must never read the developer's own ~/.hledger.conf.
    export LEDGELINE_IGNORE_USER_HLEDGER_CONF=1
    # Nor their config dir: `/api/ui-prefs` reads ui-prefs.toml from it, and the
    # golden test runs against a scratch one (native_wire_golden.rs).
    config=$(mktemp -d)
    export LEDGELINE_CONFIG_DIR="$config"
    out=fixtures/native/v1
    # No protected files: a test must never ask the Mac for its disk images.
    export LEDGELINE_LOCKED_BOOKS_FAKE="$PWD/target/no-protected-files"
    cargo build -p ledgeline --features test-fakes
    ./target/debug/ledgeline --server fixtures/sample.journal --port {{port}} &
    server=$!
    trap 'kill "$server" 2>/dev/null || true; rm -rf "$config"' EXIT
    # /version is token-gated too, so the readiness probe has to authenticate.
    auth=(-H "Authorization: Bearer $LEDGELINE_TOKEN")
    for _ in $(seq 1 60); do
        curl -fsS "${auth[@]}" "http://127.0.0.1:{{port}}/version" >/dev/null 2>&1 && break
        sleep 0.5
    done
    curl -fsS "${auth[@]}" "http://127.0.0.1:{{port}}/version" >/dev/null # fail loudly if it never came up
    count=0
    while IFS=$'\t' read -r name uri; do
        case "$name" in ''|'#'*) continue ;; esac
        # No trailing newline and no reformatting: these are the RAW response
        # bytes, so the Rust golden test can compare them byte-for-byte
        # (matching the fixtures/api/v1.52 convention).
        curl -fsS "${auth[@]}" "http://127.0.0.1:{{port}}$uri" > "$out/$name.json"
        count=$((count + 1))
    done < "$out/requests.tsv"
    echo "snapshotted $count native endpoints into $out"

# The CSV import-rules wire has no schema codegen either: the `Wire*` structs in
# rules_api.rs are mirrored by hand on the SPA side, so a renamed Rust field
# compiles and passes on both sides while the imports screen quietly renders
# nothing (the DRY-3 shape). These committed bodies close that:
# rules_endpoints.rs replays each URI over fixtures/rules/tree/ and compares
# BYTES. Regenerate ONLY when the wire contract changed on purpose, and review
# the diff.
# Snapshot raw /api/rules JSON responses into fixtures/rules/golden/
snapshot-rules-wire port="5079":
    ./scripts/snapshot-rules-wire.sh {{port}}

# Production build (static SPA)
build:
    cd web && bun run build

# Production build of the invoicer's static SPA (invoicer/web/build)
build-invoicer:
    cd invoicer/web && bun run build

# The invoicer's headless server (port 5199) over a journal, for the SPA's
# `vite dev` on 4273. Run it on a copy of a fixture: the
# reconciler writes `paid:` mirrors.
invoicer-server JOURNAL:
    cargo run -p ledgeline-invoicer -- --server {{JOURNAL}}

# Production build of Reporter's SPA and its report-page widget (reporter/web/build)
build-reporter:
    cd reporter/web && bun run build

# For the SPA's `vite dev` on 4373, pass `--allow-origin http://127.0.0.1:4373`
# in ARGS so the dev SPA may frame report pages.
# Reporter's headless server (port 5180) over a folder or a journal
reporter-server PATH *ARGS:
    cargo run -p ledgeline-reporter -- --server {{PATH}} {{ARGS}}

# The SPA is built inside Nix, so no prior `just build` is needed. The bundle
# also carries its own `hledger` in Contents/MacOS/ (see docs/development/releasing.md).
# Build the macOS app bundle (Ledgeline.app) with the real SPA embedded, via Nix
package-mac:
    nix build .#macApp --accept-flake-config -o result-macapp
    mkdir -p dist
    cp -RL result-macapp/Applications/Ledgeline.app dist/Ledgeline.app
    chmod -R u+w dist/Ledgeline.app
    @echo "Built dist/Ledgeline.app — run it with: open dist/Ledgeline.app"

# Local twin of the release workflow's `dmg` job, MINUS signing and notarization
# (both need the Apple secrets, which only CI holds). Use it to look at the
# DMG's window after changing the picture or the layout; use the workflow's
# `dry_run` for a faithful rehearsal. The result is NOT distributable: an
# unsigned DMG is refused by Gatekeeper on any Mac that downloads it.
#
# Without APPS it builds all three apps with Nix first. To skip that, name a
# folder that already holds them, e.g. `just package-dmg result/Applications`.
# Build an UNSIGNED dmg of all three apps locally, for inspecting the packaging
package-dmg APPS="":
    #!/usr/bin/env bash
    set -euo pipefail
    apps="{{APPS}}"
    if [ -z "$apps" ]; then
        nix build .#default --accept-flake-config -o result-macapps
        apps=result-macapps/Applications
    fi
    staging=$(mktemp -d)
    trap 'rm -rf "$staging"' EXIT
    # A writable copy: the Nix store's is read-only, and may be links.
    for app in "Ledgeline" "Ledgeline Invoicer" "Ledgeline Reporter"; do
        cp -RL "$apps/$app.app" "$staging/"
    done
    chmod -R u+w "$staging"
    version=$(./scripts/release.sh current)
    DMG_REQUIRE_LAYOUT=1 ./scripts/make-dmg.sh "$version" arm64 "$staging"
    echo "UNSIGNED, for local inspection only. Look at it with:"
    echo "    open dist/Ledgeline-$version-arm64.dmg"

# From graphics-sources/dmg-background.svg. With PREVIEW, also writes a PNG
# mock-up of the window with the icons in place.
# Regenerate the picture in the macOS DMG's window (assets/dmg/background.tiff)
dmg-art PREVIEW="":
    nix develop --accept-flake-config .#dmg -c ./scripts/gen-dmg-art.sh {{PREVIEW}}

# --- Releases (see docs/development/releasing.md) ---

# Print the workspace version
version:
    @./scripts/release.sh current

# Most of the places the version lives fail SILENTLY when they drift,
# which is why this is a CI job rather than a thing to remember. See
# scripts/release.sh for what each one breaks.
# Assert every version reference agrees (Cargo.toml, Cargo.lock, package.json)
version-check:
    ./scripts/release.sh check

# Writes the files and stops, so you can review the diff; run the script itself
# with `--commit` to commit and tag.
# Bump every version reference at once, e.g. `just version-set 0.2.0`
version-set version:
    ./scripts/release.sh set {{version}}

# Builds the three SPAs, packages the ten published crates, and proves the
# real UIs — not build.rs's placeholders — are inside the .crates. Publishes
# NOTHING.
#
# `--exclude ledgeline-ffi`, `invoicer-ffi` and `reporter-ffi`: the iOS staticlibs are
# `publish = false`, but `cargo package --workspace` packages unpublished
# members anyway and then rejects their version-less path dependencies.
# Excluding them beats adding version literals for scripts/release.sh to keep
# in step. `ledgeline-repo-journal` is a nix-only CLI, not on crates.io.
# This rehearses exactly what release.yml publishes: ledgeline-core,
# ledgeline-shell, ledgeline-assistant, ledgeline-apple-email-import,
# ledgeline-sync, ledgeline-reporter-core, ledgeline, ledgeline-invoicer-core,
# ledgeline-invoicer, ledgeline-reporter.
# Rehearse the crates.io package locally
package-crates:
    cd web && bun run build
    cd invoicer/web && bun run build
    cd reporter/web && bun run build
    cargo package --workspace --exclude ledgeline-ffi --exclude invoicer-ffi --exclude reporter-ffi --exclude ledgeline-repo-journal --allow-dirty
    @echo "spa files in the packaged ledgeline crate: $(tar tzf target/package/ledgeline-[0-9]*.crate | grep -c '/spa/')"
    @echo "spa files in the packaged invoicer crate: $(tar tzf target/package/ledgeline-invoicer-[0-9]*.crate | grep -c '/spa/')"
    @echo "spa files in the packaged reporter crate: $(tar tzf target/package/ledgeline-reporter-[0-9]*.crate | grep -c '/spa/')"

# --- Rust engine (crates/) ---

# Build the Rust journal engine
engine-build:
    cargo build

# `ledgeline-ffi/mobile` so the iOS crate's in-process app is tested too, as
# the flake's `tests` check does; without it only that crate's storage half
# builds.
# Test the Rust journal engine
engine-test:
    cargo test --features ledgeline-ffi/mobile

# The assistant eval. Not in CI or pre-push: it needs a model, and takes minutes per
# task on a local one. Tasks are fixtures/ai-eval/tasks/*.toml, run on scratch
# copies of invented books through the real /api/ai routes; the result JSON
# lands in fixtures/ai-eval/results/ (checked in). URL may be `-` for a
# fixed-address kind. Flags: --runs N, --tasks id,id, --timeout SECS (per task,
# default 300), --key-env VAR (the API key's environment variable), --hosted
# (required to send the fixture books to a hosted model), --out DIR.
#   just ai-eval ollama http://127.0.0.1:11434 gemma4:31b --tasks read-net-worth
# Score a real assistant model on the eval tasks
ai-eval kind url model *flags:
    AI_EVAL_KIND={{quote(kind)}} AI_EVAL_URL={{quote(url)}} AI_EVAL_MODEL={{quote(model)}} AI_EVAL_ARGS={{quote(flags)}} \
        cargo test -p ledgeline --test ai_eval -- --ignored --exact real_model --nocapture

# `--all`, not bare `--check`: the workspace root has no bin or lib of its own,
# so plain `cargo fmt` exits non-zero with "Failed to find targets" and never
# formats anything. `nix build .#fmt` (what CI runs) uses crane's cargoFmt, which
# already passes --all — so this recipe was the only place that was broken.
# Format + lint the Rust engine (clippy warnings are errors)
engine-check:
    cargo fmt --all --check && cargo clippy --all-targets --features ledgeline-ffi/mobile -- -D warnings

# macOS + Xcode only, and not part of pre-push: CI has no iOS SDK. See
# scripts/ios-check.sh for why cargo needs shims to reach Xcode's SDK.
# `app`: ledgeline, invoicer, reporter or all (the default).
# cargo check the iOS staticlibs (ledgeline-ffi, invoicer-ffi, reporter-ffi; both iOS targets)
ios-check app="all":
    ./scripts/ios-check.sh check {{app}}

# iOS app (docs/development/ios.md). macOS + Xcode only.
# Build the iOS simulator app (SPA + release staticlib + bindings + xcframework)
ios-build:
    ./apple/ios/build.sh build

# Build, then install and launch in the "iPhone 17" simulator
ios-run:
    ./apple/ios/build.sh run

# Signed Release build for a device ($LEDGELINE_IOS_DEVICE registers it)
ios-device:
    ./apple/ios/build.sh device

# Install the last device build on $LEDGELINE_IOS_DEVICE and launch it
ios-install:
    ./apple/ios/build.sh install

# The iOS app's Swift unit tests, on the simulator
ios-test:
    ./apple/ios/build.sh test

# Ledgeline Timer (apple/timer/README.md), the Invoicer's macOS menu bar
# timer: the Rust staticlib with only invoicer-ffi's `timer` feature, its
# UniFFI bindings, then the Swift app, signed ad-hoc and run in the
# foreground (Ctrl-C quits). macOS only. The release build is
# `nix build .#invoicerMacApp`, which nests it.
# Build and run Ledgeline Timer for development
timer:
    ./apple/timer/dev.sh

# No PR job builds the Timer: CI's `macos` job builds `.#macDistNoTimer`, and
# only a release builds `.#invoicerMacApp` with the Timer nested. So pre-push
# checks it on a Mac: clippy and the tests of invoicer-ffi's `timer` feature
# (no workspace build turns that feature on), then the app, built and signed
# but not run. On Linux it does nothing, since the Swift half needs macOS.
# Check and build Ledgeline Timer (macOS only; part of pre-push)
timer-check:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "$(uname -s)" != Darwin ]]; then
        echo "timer-check: Ledgeline Timer builds on macOS only; skipped"
        exit 0
    fi
    cargo clippy -p invoicer-ffi --no-default-features --features timer --all-targets -- -D warnings
    cargo test -p invoicer-ffi --no-default-features --features timer
    ./apple/timer/dev.sh --no-run

# Run the local engine server: `just serve-engine ~/finance/2026.journal`
serve-engine file="fixtures/sample.journal":
    cargo run -p ledgeline -- {{file}}

# --- Performance (see docs/development/perf-baseline.md) ---

# Generate the deterministic synthetic corpus into target/perf/ and validate it
# with `hledger check -s`. Sizes default to 5000 50000; pass your own.
perf-corpus *sizes:
    ./scripts/gen-perf-journals.sh {{sizes}}

# Criterion benches over the 5k + 50k corpus. Optional filter, e.g.
# `just bench reports/net_worth`. Missing corpora are generated on first use.
bench filter="":
    cargo bench -p ledgeline-core -- {{filter}}

# Same, plus the 200k corpus (~30 min).
bench-big filter="":
    LEDGELINE_BENCH_SIZES=5000,50000,200000 cargo bench -p ledgeline-core -- {{filter}}

# Record a named criterion baseline (all three sizes) to diff a later run against.
bench-save name="baseline":
    LEDGELINE_BENCH_SIZES=5000,50000,200000 cargo bench -p ledgeline-core -- --save-baseline {{name}}

# Re-run all three sizes and report the change against a saved baseline.
# `--baseline-lenient`, not `--baseline`: criterion PANICS when a bench has no
# entry in the named baseline, so adding one new bench would abort the whole
# comparison partway. Lenient skips the missing one and compares the rest.
bench-compare name="baseline":
    LEDGELINE_BENCH_SIZES=5000,50000,200000 cargo bench -p ledgeline-core -- --baseline-lenient {{name}}

# How long Reporter takes over large books: open a folder, draw a 20-block page,
# save an entry. Release build; see docs/development/perf-baseline.md §10.
reporter-timing sizes="50000,200000":
    LEDGELINE_BENCH_SIZES={{sizes}} cargo test --release -p ledgeline-reporter --lib timing::large_books -- --ignored --nocapture

# The invoicer's benches (table engine, and the document engine on the
# invoicer/ARCHITECTURE.md §5.6 corpus of 5,000 invoices), then the gate: any
# bench more than 20% slower than invoicer/crates/invoicer-core/benches/baseline.json
# fails. Timings are per machine; see that file's `machine`.
invoicer-bench-gate:
    cargo bench -p ledgeline-invoicer-core
    cargo run -q -p ledgeline-invoicer-core --example bench_gate

# Re-record the invoicer bench baseline from a fresh run (a deliberate act:
# commit the new baseline.json with the change that moved it).
invoicer-bench-baseline:
    cargo bench -p ledgeline-invoicer-core
    cargo run -q -p ledgeline-invoicer-core --example bench_gate -- --write

# Peak RSS of holding one journal's Snapshot, stage by stage. macOS only
# (`/usr/bin/time -l`); on Linux swap in `/usr/bin/time -v`. `size` is a v1
# transaction count or a corpus shape name (`v2`, `v2fx`, `v2dfx`).
perf-rss size="200000":
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release -p ledgeline-core --example load_rss
    for stage in text parse clone value snapshot bytes; do
        peak=$(/usr/bin/time -l ./target/release/examples/load_rss {{size}} --stage "$stage" 2>&1 \
            | awk '/maximum resident set size/ {print $1}')
        awk -v s="$stage" -v p="$peak" 'BEGIN{printf "%-10s peak RSS %9.1f MB\n", s, p/1048576}'
    done

# Opens a window; keep it frontmost. Runs with HOME in a scratch dir, so your
# prefs and recents are untouched. See docs/development/perf-baseline.md §8.
# Desktop launch + scroll probe (macOS): first rows, scroll frames, memory
perf-probe size="200000":
    #!/usr/bin/env bash
    set -euo pipefail
    journal=target/perf/synthetic-v1-{{size}}.journal
    [[ -f $journal ]] || cargo run --release -p ledgeline-core --example gen_journal -- {{size}}
    (cd web && bun run build)
    cargo build --release -p ledgeline
    ./scripts/perf/run-probe.sh "$journal"

# The user manual in docs/ is an mbr site (see docs/development/docs-site.md and
# .github/workflows/docs.yml). The same mbr release as CI (docs.yml's
# MBR_VERSION; keep the two in step), run through nix so nothing is installed.
# `--accept-flake-config` lets nix use mbr's binary cache instead of compiling
# ffmpeg and pdfium.
mbr := "nix run --accept-flake-config github:zmre/mbr-markdown-browser/v0.8.0#mbr --"

# Preview the docs site locally (mbr prints the URL)
docs:
    {{mbr}} -s docs

# Build the docs site exactly as CI does, failing on any broken internal link
docs-build out="/tmp/ledgeline-docs-build":
    {{mbr}} -b --fail-on-broken-links --output {{out}} docs
