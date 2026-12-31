---
title: Releasing
description: "Cutting a release: the signed and notarized macOS DMG, crates.io publishing, and the bundled hledger."
order: 20
tags: [development]
---

# Releasing Ledgeline

Tagging `vX.Y.Z` builds, signs, notarizes and publishes the macOS DMG, and
builds the Windows MSIs and portable zips.
`.github/workflows/release.yml` is the whole pipeline. This document covers what
cannot live in a comment there: the one-time Apple setup, and what to do when
notarization fails.

## What ships

One DMG, six MSIs and two portable zips, attached to one GitHub Release with
one `SHA256SUMS.txt` covering all nine, plus ten crates on crates.io (see
[Publishing to crates.io](#publishing-to-cratesio)):

| Installer                                    | App                                  | Built by                                                     |
|----------------------------------------------|--------------------------------------|--------------------------------------------------------------|
| `Ledgeline-X.Y.Z-arm64.dmg`                  | all three `.app`s                    | `dmg` job, from the three `package` legs                     |
| `Ledgeline-X.Y.Z-windows-x64.msi`            | `ledgeline.exe` + `hledger`          | `windows` leg (x64), `assets/windows/ledgeline.wxs`          |
| `Ledgeline-X.Y.Z-windows-arm64.msi`          | `ledgeline.exe` + `hledger`          | `windows` leg (arm64), the same                              |
| `LedgelineInvoicer-X.Y.Z-windows-x64.msi`    | `ledgeline-invoicer.exe`             | `windows` leg (x64), `assets/windows/ledgeline-invoicer.wxs` |
| `LedgelineInvoicer-X.Y.Z-windows-arm64.msi`  | `ledgeline-invoicer.exe`             | `windows` leg (arm64), the same                              |
| `LedgelineReporter-X.Y.Z-windows-x64.msi`    | `ledgeline-reporter.exe` + `hledger` | `windows` leg (x64), `assets/windows/ledgeline-reporter.wxs` |
| `LedgelineReporter-X.Y.Z-windows-arm64.msi`  | `ledgeline-reporter.exe` + `hledger` | `windows` leg (arm64), the same                              |
| `Ledgeline-X.Y.Z-windows-x64-portable.zip`   | all three `.exe`s + `hledger`        | `windows` leg (x64), `assets/windows/portable/`              |
| `Ledgeline-X.Y.Z-windows-arm64-portable.zip` | all three `.exe`s + `hledger`        | `windows` leg (arm64), the same                              |

The release job fails unless all nine, and their checksums, are there. See
[Windows](#windows) for the MSIs and [Portable zip](#portable-zip).

The DMG is Apple Silicon only. Intel Macs were dropped in 0.4.0 (see
[No Intel build](#no-intel-build)). The same `mkMacApp` assembles all three
apps, and they are signed with the same Developer ID certificate and notary
key. Nothing about signing is per-app.

Up to 0.5.1 each app had its own DMG. The one DMG kept Ledgeline's file name.
The update check names no file, only the release's page, so installed copies of
any of the three apps still find it.

Each app is:

- **Self-contained.** Every load command in every Mach-O file resolves against
  the base OS (`/usr/lib/*` and system frameworks). `flake.nix` asserts this at
  build time, so a bundle that would only launch on the build machine fails the
  build instead of failing on a user's Mac.
- **Complete for imports and reports.** In Ledgeline and Reporter, `hledger`
  2.0 is bundled in `Contents/MacOS/hledger`, beside the app binary, with its
  four non-system dylibs in `Contents/Frameworks/`. Users install nothing
  else. The invoicer runs no hledger and bundles none.
- **Signed and notarized.** The ticket is stapled into *both* the app and the
  DMG, so a downloaded copy opens normally, including offline.

### The matrix

The `package` matrix is the only place the apps are named to the build:

```yaml
runs-on: macos-15            # EVERY leg; pinned, as in ci.yml
matrix:
  include:
    - {app: ledgeline, appName: Ledgeline, exe: ledgeline, flakeAttr: macApp,
       arch: arm64, nixSystem: aarch64-darwin}
    - {app: invoicer, appName: Ledgeline Invoicer, exe: ledgeline-invoicer,
       flakeAttr: invoicerMacApp, arch: arm64, nixSystem: aarch64-darwin}
    - {app: reporter, appName: Ledgeline Reporter, exe: ledgeline-reporter,
       flakeAttr: reporterMacApp, arch: arm64, nixSystem: aarch64-darwin}
```

Everything downstream reads the matrix entry. The job builds
`.#packages.<nixSystem>.<flakeAttr>` and asserts `lipo -archs` on every
Mach-O in the bundle, so the DMG is always the architecture its name claims.

Each leg signs, notarizes and staples its app and uploads it. The `dmg` job then
downloads the three, puts them in one DMG, signs, notarizes and staples that, and
asks Gatekeeper about every app inside it. It has an `arch` matrix of its own, so
a second architecture is one entry there and three in `package`.

### The DMG window

`scripts/make-dmg.sh` builds the DMG with `hdiutil`. The window shows which app
to drag to Applications, what each app is for, and that two of them are optional.

- **The picture** is `assets/dmg/background.tiff`, holding a 1x and a 2x version.
  `just dmg-art` draws it from `graphics-sources/dmg-background.svg`. Run it after
  changing the SVG and commit both. `just dmg-art /tmp/window.png` also writes a
  mock-up with the icons in place.
- **The layout** (window size, icon positions, which picture) is a `.DS_Store`
  that `scripts/dmg-layout.py` writes, with no Finder involved. The icon positions
  are constants there, and the SVG is drawn around them, so move both together.
- **If the layout can't be made,** a release still gets its DMG: the same apps and
  Applications shortcut in a plain window, and a warning on the run. Dry runs and
  `just package-dmg` fail instead.

After any change to it, open the window and look. Nothing automatic can tell
whether Finder draws it properly. Check that:

1. The picture shows and is sharp, and the names under the icons are easy to read, in
   light and in dark mode.
2. There are no scroll bars, and nothing is cut off at the bottom.
3. Dragging each app to Applications works, and it opens from there. (An unsigned
   DMG only opens freely on the Mac that built it.)

Look on the oldest macOS supported and on the newest. If you had opened a DMG of
the same version before, eject it first.

### No Intel build

0.3.x shipped an x86_64 Ledgeline DMG, built on an Apple Silicon runner under
Rosetta (no Intel runner can install Nix) from a second nixpkgs input pinned
to 26.05, because nixpkgs 26.11 refuses to evaluate on `x86_64-darwin`. 26.05
stops receiving fixes at the end of 2026, so 0.4.0 dropped the leg, the
`nixpkgs-x86-darwin` input and every `x86_64-darwin` pin. An Intel Mac can
still `cargo install` any of the apps.

### Windows

The `windows` job builds all three apps per architecture on a native runner
(`windows-2025` for x64, `windows-11-arm` for arm64), then packages each into
an MSI with WiX. Those runners have no Nix, so the leg differs from the Mac legs in three ways:

- **The SPAs come from Linux.** The `spas` job builds `.#spaBuild`,
  `.#invoicerSpaBuild` and `.#reporterSpaBuild` with Nix and hands them over
  as an artifact, so the MSIs embed the same bytes as the DMG. The leg checks
  that no binary embeds build.rs's placeholder.
- **It uses rustup, not the flake's toolchain.** Both read the exact version in
  `rust-toolchain.toml`, so every platform is built with the same Rust.
- **It builds hledger itself.** The bundled hledger is a commit on hledger's
  `main`, which has no Windows release to download.
  `.github/workflows/hledger-windows.yml` builds `hledger.exe` from
  `HLEDGER_REV` with stack and the runner's GHC, and caches it by commit, so
  only the first run after a bump spends the build (roughly 30-60 minutes).
  `ci.yml` and `release.yml` both call it. `scripts/release.sh check` fails
  when `HLEDGER_REV` differs from the commit in `flake.nix`'s `hledger-src`
  input. hledger is built for x64 only; the arm64 MSIs carry the x64 hledger,
  which Windows on Arm runs emulated. Ledgeline's and Reporter's MSIs each
  carry their own copy, since each installs into its own folder.

The installers (`assets/windows/*.wxs`) are per-user, into
`%LOCALAPPDATA%\Programs\<App>`, so they need no administrator prompt. They
add a Start menu shortcut, and Ledgeline adds "Open with" entries for
`.journal`, `.hledger`, `.ledger` and `.j`. The `UpgradeCode` GUIDs in them
must never change, because they make a new MSI replace the old install.

**WiX is pinned at 5.0.2.** WiX 6 and later ship their binaries under the Open
Source Maintenance Fee EULA, while 5 is plain MS-RL. Moving up is a licensing
decision, not a version bump.

**The MSIs are unsigned.** Until they are signed, SmartScreen warns on first run
("Windows protected your PC", then More info → Run anyway). Signing would go
between `wix build` and the checksums, using Azure Trusted Signing or an OV/EV
certificate, with `signtool` on both the exes and the MSIs.

A dry run builds the MSIs and portable zips too. You can download them from
the run's page and install them to test.

#### Portable zip

The same leg zips the same three binaries, the same `hledger.exe`, and the two
READMEs in `assets/windows/portable/` into one `Ledgeline` folder with an
empty-but-for-a-README `data` subfolder. That folder is the whole switch:
`AppDirs::from_env` (`crates/ledgeline-shell/src/app_dirs.rs`) sees a `data`
directory beside the executable and keeps config in `data\config` and caches
(the WebView2 profile, the sample books) in `data\cache`. The leg unzips the
result and fails unless every file, `data\README.txt` included, is where
portable mode looks for it.

What portable mode deliberately does not move:

- **Credentials.** Bank-sync and AI keys stay in Windows Credential Manager.
  There is no plaintext fallback, so a portable copy on a new PC needs them
  entered again. The README and the user docs say so.
- **`hledger.conf`.** Still read from the user's profile, as hledger does.
- **The temp folder.** What the apps put there (staged statements, a draft
  invoice's PDF) goes when they quit, or at the next start after a crash.
  `ledgeline-invoicer pdf` is the exception: it prints the path of a draft's
  PDF and leaves the file.

Recent files on the portable folder's drive are stored without the drive
letter (`recents.rs`), so a USB stick that changes letters keeps its list. A
`data` folder that can't be written (unzipped under Program Files, or
read-only media) stops the app with a dialog saying why
(`AppDirs::portable_problem`), rather than running without saving anything.

**Signing the zip.** The zip itself can't be signed; its exes can. When there
is a certificate, sign `ledgeline.exe`, `ledgeline-invoicer.exe` and
`ledgeline-reporter.exe` once, after
`cargo build` and before both `wix build` and the zip step, so the MSIs and
the zip carry the same signed binaries (then sign the MSIs too).
`hledger.exe` is upstream's, unsigned, and Ledgeline starts it with
`CreateProcess`, which SmartScreen doesn't check. Until then a downloaded
zip is marked as from the internet, and every exe unzipped from it inherits
the mark, so SmartScreen asks about each app on its first run. Users can
avoid that with Properties → Unblock on the zip before unzipping, which the
install docs and README.txt explain. Signing doesn't remove the prompt
outright either: an OV certificate still builds SmartScreen reputation per
certificate, and Azure Trusted Signing does too. Windows 11's Smart App Control, where it
is on, blocks unsigned apps outright, MSI or zip, so signing is the only fix
there.

### Re-pinning `spaNodeModulesHashes` after a JS dependency bump

`spaNodeModules` is a fixed-output derivation whose hash covers the resolved
`node_modules`, including the native `esbuild` / `rollup` /
`@tailwindcss/oxide` binaries. The hash is therefore per-platform, and **you can
only generate a hash on the platform it describes**:

```nix
spaNodeModulesHashes = {
  aarch64-darwin = "sha256-…";   # your Mac, or the arm64 runner
  x86_64-linux   = "sha256-…";   # the CI `build` job
};
```

Any change to a workspace `package.json` or `bun.lock` invalidates **both at
once**. `just repin-spa-hashes` re-pins every one this machine can build. On a
Mac that is aarch64-darwin natively, plus x86_64-linux on a remote Linux store.
`just spa-hash-check` (part of pre-push) fails when `bun.lock` moved and the
pins did not.

Only a build catches a stale entry, so the CI `build` job builds `linuxDist`
and the release matrix builds the Mac. Some job builds every system that has an
entry above.

## Cutting a release

1. Draft the release notes (see [Release notes](#release-notes)), on a branch.
2. Set the version there with `scripts/release.sh set X.Y.Z`, and finish the changelog entry: remove `(unreleased)` and add the `Released` date.
3. Open the PR, edit the notes in it until they read right, and run a [dry run](#dry-runs) if the packaging changed.
4. Merge, then tag the merge commit and push the tag.

`scripts/release.sh` sets the version. Use it rather than editing files by hand.
The version lives in several places, and most of them fail silently when they drift.

```sh
scripts/release.sh set 0.5.0            # rewrite every reference, verify, stop
git diff                                # review, then commit with the changelog entry
# ...PR, review, merge...
git checkout --detach <merge commit>
scripts/release.sh check v0.5.0         # the same strict check the workflow runs
git tag -a v0.5.0 -m "Ledgeline 0.5.0"
git push origin v0.5.0                  # pushing the tag starts the release
```

Once the GitHub Release is published, the workflow's `stable-tag` job moves the `stable` tag to the release commit, which is what `github:zmre/ledgeline/stable` resolves to for Nix users. It leaves `stable` alone for a prerelease (`X.Y.Z-pre`) or when a higher version is already tagged, so a patch release on an older line never moves it backwards. To move it by hand: `git push --force origin vX.Y.Z^{commit}:refs/tags/stable`. A clone that already fetched `stable` needs `git fetch --force --tags` to see it move.

`set X.Y.Z --commit` commits and tags in one go, but the tag then sits on the branch commit rather than the merge, so the flow above tags after merging.

The run takes roughly 15–25 minutes when the Cachix layer is warm. Most of that
is waiting on Apple for two notarization round trips (the apps, then the DMG).

Publishing the GitHub Release notifies users. Ledgeline's and the Invoicer's [update
check](../settings/updates.md) reads `releases/latest` on the next launch of
every opted-in install, so the release must be complete when it appears.
Drafts and pre-releases are invisible to the check. If in doubt, publish as a
draft and promote it once the assets are verified.

### Release notes

The notes are [`docs/changelog.md`](../changelog.md), one `## X.Y.Z` section per version, so they're in the manual as well as on GitHub. The GitHub Release body is that section plus a short downloads footer that links to [Install](../index.md#install). The install instructions live in the manual, not in the workflow.

```sh
scripts/release-notes-input.sh          # PRs and commits since the last tag, as Markdown
scripts/release.sh notes 0.5.0          # the exact body the release will publish
```

`release-notes-input.sh` only gathers. Its output is too noisy to publish as is, because most commits are tests and build logs. In Claude Code, **`/release-notes`** (`.claude/skills/release-notes/SKILL.md`) reads it and writes a draft under `## X.Y.Z (unreleased)`, with Upgrading, New, Changed and Fixed subsections. It marks anything it couldn't confirm with `<!-- check: … -->`. The skill also holds the style rules, if you write an entry by hand.

`release.sh` enforces the entry in two steps:

- `check` (CI, on every PR) fails if the current version has no section, or an empty one. The bump PR therefore has to bring its entry.
- `check vX.Y.Z` (the release workflow, before anything builds) and `notes` also fail while the heading still says `unreleased` or any `<!-- check` note remains.

### Where the version lives

| Location                                                                                                              | Kept in step by            | What a stale value does                                                                                                                                                             |
|-----------------------------------------------------------------------------------------------------------------------|----------------------------|-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `Cargo.toml` `[workspace.package] version`                                                                            | **source of truth**        | —                                                                                                                                                                                   |
| `Cargo.toml` `[workspace.dependencies]` `version`s of `ledgeline-core`, `-shell`, `-assistant`, `-apple-email-import`, `-sync`, `-invoicer-core`, `-reporter-core` | `release.sh set` | Nothing locally, because `path` wins inside the workspace. Breaks `cargo publish`, at the end of a release                                                                          |
| `Cargo.lock`                                                                                                          | `cargo update --workspace` | Fails `--locked` builds in CI                                                                                                                                                       |
| `web/package.json`, `invoicer/web/package.json`, `reporter/web/package.json` and their `bun.lock` entries              | `release.sh set`           | Nothing at all. It had already drifted to `0.0.1` against a `0.1.0` workspace before this script existed                                                                            |
| `docs/changelog.md` `## X.Y.Z` section                                                                                | you (`/release-notes`)     | `check` fails; the release has no notes                                                                                                                                             |
| The git tag                                                                                                           | you                        | Publishes `Ledgeline-0.2.0.dmg` containing an app that reports `0.1.0` in About and in every crash report forever, because `Info.plist` comes from `Cargo.toml`, not from the tag |

`scripts/release.sh check` asserts that all of them agree, and takes an optional
tag to check against. It runs in three places, so drift cannot reach a release:

- the `versions` CI job, on every PR
- the release workflow's `package` job, against the tag
- the release workflow's `publish` job, again

```sh
scripts/release.sh current          # print the version
scripts/release.sh check            # assert every reference agrees
scripts/release.sh check v0.2.0     # ...and that the tag matches
```

### Dry runs

Run the workflow manually from the Actions tab with **dry_run** checked. It
builds and packages exactly as a real release does, then stops before signing,
notarization and publishing, and uploads the unsigned DMG as a workflow artifact,
`ledgeline-macos-arm64`.

Use it whenever the packaging changes. To see it:

1. Download `ledgeline-macos-arm64` from the run's page and unzip it.
2. Open the DMG. If macOS refuses because it is unsigned, clear the download mark
   with `xattr -d com.apple.quarantine Ledgeline-X.Y.Z-arm64.dmg`.
3. Go through the list in [The DMG window](#the-dmg-window).

For the window alone, `just package-dmg` is quicker: it builds the same DMG on
your Mac. `just package-dmg result/Applications` reuses apps you already built.

## One-time Apple setup

The release needs five repository secrets, all set under **Settings → Secrets and variables →
Actions**. You need an Apple Developer Program membership ($99/yr).

### The signing certificate

`MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`

You need a **Developer ID Application** certificate, *not* "Mac App
Distribution". That one only works for the App Store and fails notarization for
a directly distributed app.

1. In Xcode: **Settings → Accounts → your team → Manage Certificates → + →
   Developer ID Application**. (Or create the CSR by hand at
   <https://developer.apple.com/account/resources/certificates>.)
2. In **Keychain Access**, find the certificate, expand it so both the cert and
   its private key are selected, right-click → **Export 2 items…**, save as
   `.p12`, and set a strong password. You need both halves. A `.p12` exported
   without the private key imports fine and then fails at `codesign` with "no
   identity found".
3. Base64-encode it, and put the result in `MACOS_CERTIFICATE_P12`:

   ```sh
   base64 -i DeveloperID.p12 | pbcopy
   ```

4. Put the export password in `MACOS_CERTIFICATE_PASSWORD`.

The workflow derives the signing identity string from the certificate itself, so
there is no sixth secret to keep in sync.

### The notarization key

`APPLE_API_KEY_P8`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID`

Notarization uses an App Store Connect API key rather than an Apple ID and
app-specific password. The key does not break when 2FA prompts, it is scoped,
and you can revoke it on its own.

1. At <https://appstoreconnect.apple.com/access/integrations/api>, create a key
   with the **Developer** role (that is sufficient for notarization).
2. Download `AuthKey_XXXXXXXXXX.p8`. **Apple lets you download it exactly once.**
3. `APPLE_API_KEY_P8`: the output of `base64 -i AuthKey_XXXXXXXXXX.p8 | pbcopy`.
4. `APPLE_API_KEY_ID`: the ten-character Key ID (the `XXXXXXXXXX` above).
5. `APPLE_API_ISSUER_ID`: the UUID shown above the key list on that page. It is
   per-team, not per-key.

## Verifying by hand

The workflow asserts all of this before publishing. When something looks
wrong on a downloaded DMG, check it by hand:

```sh
# The ticket is stapled and valid offline.
xcrun stapler validate Ledgeline-0.2.0-arm64.dmg

# The string that matters is `source=Notarized Developer ID`. Anything else
# means a user gets a Gatekeeper prompt.
spctl --assess --type exec -vvv /Applications/Ledgeline.app

# Every load command resolves on a stock Mac — no /nix/store, no /opt/homebrew.
otool -L /Applications/Ledgeline.app/Contents/MacOS/ledgeline
otool -L /Applications/Ledgeline.app/Contents/MacOS/hledger
```

## When notarization fails

`notarytool submit --wait` exits non-zero and the workflow then fetches and
prints the full log, which names the file at fault. The usual causes:

| Symptom in the log | Cause | Fix |
| --- | --- | --- |
| `The signature does not include a secure timestamp` | `--timestamp` missing, or Apple's timestamp server was unreachable | Re-run; it is usually transient |
| `The executable does not have the hardened runtime enabled` | A Mach-O got signed without `--options runtime` | Add it to the `sign()` helper's arguments |
| `The binary is not signed` naming `Contents/MacOS/<something>` | A new nested binary was added to the bundle but not to the sign step | Add it. The sign step lists files explicitly, on purpose |
| `Team is not yet configured for notarization` | New membership, agreements not accepted | Accept the current agreements in App Store Connect |

**Entitlements.** The workflow passes none. The app is not sandboxed, and `wry` drives
`WKWebView`, whose JIT runs in the out-of-process `com.apple.WebKit.WebContent`
system service rather than in our address space. So `com.apple.security.cs.allow-jit`
and its relatives are not needed. If a future dependency does need one, that is
where to look first, and the entitlements plist goes in `assets/`.

## Publishing to crates.io

The `publish` job runs after the GitHub Release on every tag and pushes ten
crates, so non-Mac users (and Intel Macs) can install any of the apps:

```sh
# Ledgeline, headless — serves the UI over HTTP. Open the
# http://127.0.0.1:PORT/#token=… URL it prints in your own browser; the page
# itself never carries the token.
cargo install ledgeline --no-default-features --features watcher,external-tools

# Ledgeline with the desktop window. On Linux needs webkitgtk-4.1, gtk3,
# libsoup-3 and libxdo (Debian/Ubuntu: libwebkit2gtk-4.1-dev libgtk-3-dev
# libsoup-3.0-dev libxdo-dev).
cargo install ledgeline

# Ledgeline Invoicer, headless (no PDF export): `ledgeline-invoicer --server`.
cargo install ledgeline-invoicer --no-default-features --features server

# Ledgeline Invoicer with the desktop window (the same Linux libraries).
cargo install ledgeline-invoicer

# Ledgeline Reporter with the desktop window (the same Linux libraries).
# Needs hledger 2 on PATH (or $LEDGELINE_HLEDGER); only the DMG, the MSIs
# and the Nix install bring their own.
cargo install ledgeline-reporter

# The REST API to CSV fetcher hledger rules files run as a source command
# (installs the `ledgeline-fetcher` command).
cargo install ledgeline-sync
```

| Crate                     | Directory                          | What it is                                   |
|---------------------------|------------------------------------|----------------------------------------------|
| `ledgeline-core`          | `crates/ledgeline-core/`           | The engine all three apps use                |
| `ledgeline-shell`         | `crates/ledgeline-shell/`          | The desktop/server shell all three apps use  |
| `ledgeline-assistant`     | `crates/ledgeline-assistant/`      | The assistant Ledgeline and Reporter host    |
| `ledgeline`               | `crates/ledgeline-server/`         | Ledgeline (the binary)                       |
| `ledgeline-invoicer-core` | `invoicer/crates/invoicer-core/`   | The invoicer's documents and booking engine  |
| `ledgeline-invoicer`      | `invoicer/crates/ledgeline-invoicer/` | Ledgeline Invoicer (the binary)           |
| `ledgeline-reporter-core` | `reporter/crates/reporter-core/`   | Reporter's report model, grammar, engines and charts, which `ledgeline` uses too |
| `ledgeline-reporter`      | `reporter/crates/ledgeline-reporter/` | Ledgeline Reporter (the binary)           |
| `ledgeline-apple-email-import` | `crates/ledgeline-apple-email-import/` | Apple receipt emails to CSV, and the CLI of that name |
| `ledgeline-sync`          | `crates/ledgeline-sync/`           | Bank sync and imports engine, and the `ledgeline-fetcher` CLI |

Package and directory names differ on purpose: cargo does not tie them
together, and the package name is what a user types. `invoicer-core` is
`ledgeline-invoicer-core` on the registry (still `invoicer_core` in code) so
every name starts with `ledgeline`, which is what the CI token is scoped to.
The libraries have to be published even though nobody installs them directly,
because `cargo publish` rejects a package whose dependency is not on the registry.
`ledgeline-reporter-core` therefore goes up before `ledgeline` as well as before
`ledgeline-reporter`. It depends on `ledgeline-core` alone, so there is no cycle.

`scripts/publish-crates.sh` stages the three real SPAs (`.#spaBuild`,
`.#invoicerSpaBuild`, `.#reporterSpaBuild`) into their crates, refuses
build.rs's placeholder, and publishes all ten in ONE `cargo publish`, which (cargo 1.90+) packages and
verify-builds every crate before uploading any. CI runs it with `--dry-run` in
the release workflow's `crates-dry-run` job on every run, dry or tagged, and
for real in `publish`. `release` needs `crates-dry-run`, so a crate that will
not package fails before the GitHub Release exists. `just package-crates`
rehearses the packaging locally.

### The one secret

`CARGO_REGISTRY_TOKEN`, from <https://crates.io/settings/tokens>.

**Until that secret exists the publish step skips with a notice and the job still
passes.** It runs *after* the DMG on purpose. A crates.io release cannot be
withdrawn, only yanked, so publishing before the DMG is known good would
permanently use up a version number on a release that never shipped.

The token is scoped to the crate pattern `ledgeline*`, with **`publish-new`**
and **`publish-update`**. `publish-new` lets a release introduce a
new crate. Without it, 0.3.0's publish uploaded `ledgeline-core`, got a 403
on the new `ledgeline-shell`, and stopped half-published. The pattern keeps it from
claiming names outside the project. A new crate whose name does not start with
`ledgeline` would hit the same 403, so name it to fit.

### Recovering a half-finished publish

Rerun the failed `publish` job. `scripts/publish-crates.sh` asks crates.io which
crates already have this version, leaves those out and publishes the rest, so it
can be run as often as it takes. If crates.io doesn't answer, it stops without
uploading anything.

To finish by hand instead, run the same script from a clean checkout of the tag,
with a token in `CARGO_REGISTRY_TOKEN`. It stages the SPAs and the assistant's
docs first, which a bare `cargo publish` would miss:

```sh
git worktree add ../ledgeline-vX.Y.Z vX.Y.Z && cd ../ledgeline-vX.Y.Z
./scripts/publish-crates.sh
```

### What makes the crate publishable

These details are easy to undo by accident:

- **`lib.rs` embeds `$CARGO_MANIFEST_DIR/spa`, not `../../web/build`.**
  `cargo package` refuses to include files outside the package root, so the old
  path made the crate unpublishable. It would have shipped with no UI.
- **`build.rs` has three cases** (workspace / published crate / neither). The
  published-crate case must never overwrite the shipped `spa/`, or every
  `cargo install` serves the placeholder.
- **`spa/` is git-ignored** (it is a build artifact) but named in
  `ledgeline`'s `include` list, which overrides `.gitignore` at packaging
  time.
- **The workflow asserts the staged SPA is not the placeholder** before
  publishing. A placeholder packages exactly like the real thing, with the same
  filename, the same manifest, and no warning. The result would be a published
  version, which yanking cannot remove, whose entire UI is an error page.
- **Every library crate carries a `version` in the workspace dependency
  table.** `cargo publish` rejects a path dependency without one.

Rehearse the whole thing locally without publishing anything:

```sh
just package-crates   # builds the three SPAs, packages the ten crates, counts each crate's spa/ files
```

## Bumping the bundled hledger

The DMG's hledger is **built from source** in `flake.nix` (`hledger2`, de-nixed
by `bundledHledger`), not hledger's own macOS release binary. hledger's 2.0
mac-arm64 binary needs macOS 26, and ours targets macOS 14 like the rest of the
app. The `hledger-src` flake input is hledger's own flake
(`github:hledgerorg/hledger`), pinned to a commit on its `main` and built with
our nixpkgs. It is `main` and not a release because no release up to 2.0.3 has
the `merge by`, `merge while` and `each row` rules or `bse`'s retained
earnings line; `just hledger-checks` fails on 2.0.3 for both. To move to a
newer commit:

1. Set the commit in `hledger-src`'s URL in `flake.nix`, run
   `nix flake update hledger-src`, and set `bundledHledgerVersion` to what
   `nix build .#hledger2 && result/bin/hledger --version` reports. If the new
   commit needs newer Haskell deps than our nixpkgs has, run
   `nix flake update nixpkgs` too.
2. `nix build .#macApp`. `bundledHledger` vendors whatever non-system dylibs the
   build links and fails if any load path would not resolve on a stock Mac.
   Check `otool -l result/Applications/Ledgeline.app/Contents/MacOS/hledger | grep minos`
   still says 14.0.
3. Set `HLEDGER_REV` in `.github/workflows/hledger-windows.yml` to the same
   commit. `scripts/release.sh check` fails until they agree.
4. Run `just hledger-checks`, and regenerate any goldens a behaviour change
   moved (`scripts/gen-lots-corpus.sh` and friends), reviewing the diff.
   `scripts/extract-upstream-lots-tests.sh` first adds the journals of
   hledger's new or changed lot tests to the lot corpus, and
   `scripts/extract-upstream-report-tests.sh` refreshes the report cases.

To move to a release once one has those rules, point `hledger-src` at its tag's
commit the same way.

Keep it at or above `MIN_HLEDGER` in `crates/ledgeline-core/src/hledger/process.rs`
(currently 1.40, the release that renamed `--rules-file` to `--rules`).

## How the app finds hledger

The resolution order is in `crates/ledgeline-server/src/hledger.rs`. For a
downloaded release only step 4 matters, for the reason given below the list:

1. `prefs.hledger_path`, set in the settings form.
2. `$LEDGELINE_HLEDGER`.
3. The baked `LEDGELINE_HLEDGER_PATH`, a `/nix/store/…` path. It is correct on the
   build machine, and **absent** on a user's Mac, where the stat check drops it.
4. **A sibling `hledger` (`hledger.exe` on Windows) next to our own
   executable.** This is the one the DMG and the MSI rely on.
5. `hledger` on `$PATH`.

Step 5 rarely helps a downloaded app. A process launched from Finder or the
Dock inherits *launchd's* environment, not the one your shell exports from
`.zshrc`. A user whose Homebrew hledger works in their terminal still gets
"hledger was not found" from a double-clicked app. That is why the bundle ships
its own copy, and why step 4 exists.
