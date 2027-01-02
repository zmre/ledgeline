{
  description = "Ledgeline — a modern web GUI for hledger";

  # Binary caches. `cache.nixos.org` and `nix-community` are public and give an
  # immediate pull benefit. `zmre.cachix.org` is the shared cache we reuse from
  # zmre/mbr-markdown-browser (its real public key is below). CI pushes to it
  # when the `CACHIX_AUTH_TOKEN` repo secret is present (see docs/development/building.md →
  # "Cachix binary cache"); pulls work for everyone with no setup.
  nixConfig = {
    extra-substituters = [
      "https://cache.nixos.org"
      "https://nix-community.cachix.org"
      "https://zmre.cachix.org"
    ];
    extra-trusted-public-keys = [
      "cache.nixos.org-1:6NCHdD59X431o0gWypbMrAURkbJ16ZPMQFGspcDShjY="
      "nix-community.cachix.org-1:mB9FSh9qf2dCimDSUo8Zy7bkq5CX+/rkCWyvRCYg3Fs="
      "zmre.cachix.org-1:WIE1U2a16UyaUVr+Wind0JM6pEXBe43PQezdPKoDWLE="
    ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    # `follows` only to drop the unused third nixpkgs from flake.lock: the
    # overlay is applied with `import rust-overlay` onto our own pkgs and never
    # reads its own nixpkgs input.
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
    # Formatting gate for `git push` — see `gitHooks` below. `follows` so it
    # shares our nixpkgs instead of pinning a second full copy.
    git-hooks = {
      url = "github:cachix/git-hooks.nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # hledger, for `hledger2` below: upstream's own flake, at a commit on its
    # `main`, pinned by rev in the URL so `nix flake update` cannot move it.
    # `main` rather than a release tag because no release up to 2.0.3 has the
    # `merge by`, `merge while` and `each row` rules or `bse`'s retained
    # earnings, which we rely on; move to a tag once one does. `follows`: built
    # with our nixpkgs, whose darwin stdenv sets the DMG's macOS 14 floor.
    hledger-src = {
      url = "github:hledgerorg/hledger/c90e424615583fa3e9c52def982e4fbb7f17988a";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.flake-utils.follows = "flake-utils";
    };
  };

  outputs = {
    self,
    nixpkgs,
    flake-utils,
    rust-overlay,
    crane,
    git-hooks,
    hledger-src,
    ...
  }:
    # aarch64-darwin, aarch64-linux, x86_64-linux. No Intel Macs since 0.4.0:
    # nixpkgs 26.11 dropped x86_64-darwin.
    flake-utils.lib.eachDefaultSystem (system: let
      overlays = [(import rust-overlay)];
      pkgs = import nixpkgs {inherit system overlays;};
      inherit (pkgs) lib;

      # Rust toolchain for the journal engine (crates/); pinned in rust-toolchain.toml.
      rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      # The dev shell's toolchain: the same one plus the iOS std targets, for
      # the hand-run `cargo check`/`build -p ledgeline-ffi --features mobile
      # --target aarch64-apple-ios[-sim]` (see crates/ledgeline-ffi/README.md).
      # Kept OUT of `rustToolchain` on purpose, as mbr's flake does: that one is
      # a runtime reference of every crane derivation (and so of the binary
      # cache), and each std is ~100 MB per system that no cached build uses.
      # Darwin only — elsewhere they would be fetched for nothing.
      rustToolchainDev = rustToolchain.override {
        targets = lib.optionals pkgs.stdenv.hostPlatform.isDarwin [
          "aarch64-apple-ios"
          "aarch64-apple-ios-sim"
        ];
      };
      # Crane, driven by our pinned toolchain. This is what gives us the cached
      # dependency layer (`cargoArtifacts`) reused across every check + the build.
      craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;

      # Single source of truth for the version (virtual workspace → workspace.package).
      version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;

      # Cleaned source for the workspace crates. Besides the Cargo/Rust files,
      # the integration tests read the repo `fixtures/` tree at RUNTIME (via
      # `CARGO_MANIFEST_DIR/../../fixtures` + `canonicalize()`), so `fixtures/`
      # must survive the source filter or `cargoTest` fails to find them.
      # `web/build` is deliberately excluded — see `spaPlaceholder` below.
      # `crates/ledgeline-core/src/sample.journal` is `include_str!`ed for the
      # File → New wizard and the invoicer's sample books (a copy of the
      # fixture, so the published crates hold it); it is not a Cargo source,
      # so it needs its own clause. So do `sample-projection.journal` beside it
      # and `sample_books/`, the shared sample books both apps write
      # (`just sample-books`; markdown, HTML, timedot and TOML).
      # `assets/Info.plist.in` is READ by a macOS unit test (the server's gui.rs)
      # that keeps the file types the app claims in step with the ones its
      # "Make Default" menu command sets; `assets/` itself stays out.
      # `crates/ledgeline-core/src/feeds/mcc.tsv` is the merchant-category table
      # `include_str!`ed by `feeds/mcc.rs`.
      # `crates/ledgeline-shell/testdata/` is the stand-in SPA build the shell's
      # `spa.rs` unit tests `RustEmbed`; rust-embed fails to compile against a
      # missing folder, so it has to survive the filter.
      # `invoicer/crates/ledgeline-invoicer/tests/snapshots/` holds the CLI
      # integration tests' committed JSON and text snapshots, read at runtime.
      # `invoicer/crates/ledgeline-invoicer/templates/` holds the starter
      # invoice templates: `include_str!`ed into the binary, and read at
      # runtime by the CLI tests that check a copy is byte for byte.
      # `invoicer/crates/ledgeline-invoicer/tests/data/` holds the Tera 1
      # copies of the starters that the upgrade tests `include_str!`.
      # `window-icon{,-small}.png` beside each app's gui.rs are the Windows
      # and Linux window icons, `include_bytes!`ed (scripts/gen-icons.sh).
      # `crates/ledgeline-sync/recipes/` holds the shipped `.largs` recipes
      # and rules, which the fetcher's engine tests read at runtime.
      src = lib.cleanSourceWith {
        src = ./.;
        name = "ledgeline-source";
        filter = path: type:
          (craneLib.filterCargoSources path type)
          || (builtins.match ".*/fixtures(/.*)?" path != null)
          || (builtins.match ".*/crates/ledgeline-sync/recipes(/.*)?" path != null)
          # The widget files Reporter's Rust and Swift tests both read.
          || (builtins.match ".*/apple/ios/LedgelineTests/Fixtures/widgets(/.*)?" path != null)
          || (lib.hasSuffix "/crates/ledgeline-core/src/sample.journal" path)
          || (lib.hasSuffix "/crates/ledgeline-core/src/sample-projection.journal" path)
          || (builtins.match ".*/crates/ledgeline-core/src/sample_books(/.*)?" path != null)
          # Reporter's sample folders (reports and
          # journals `include_str!`ed by reporter-core, read by its tests) and
          # the frozen money-sample journal beside its generator.
          || (builtins.match ".*/reporter/crates/reporter-core/samples(/.*)?" path != null)
          || (lib.hasSuffix "/reporter/crates/reporter-core/src/samples/money-base.journal" path)
          || (lib.hasSuffix "/crates/ledgeline-core/src/feeds/mcc.tsv" path)
          || (builtins.match ".*/crates/ledgeline-shell/testdata(/.*)?" path != null)
          || (builtins.match ".*/crates/ledgeline-invoicer/tests/snapshots(/.*)?" path != null)
          || (builtins.match ".*/crates/ledgeline-invoicer/templates(/.*)?" path != null)
          || (builtins.match ".*/crates/ledgeline-invoicer/tests/data(/.*)?" path != null)
          # The Apple receipt importer's goldens and its shipped rules file,
          # both read by its tests (`tests/fixtures/` is kept above).
          || (builtins.match ".*/crates/ledgeline-apple-email-import/tests/golden(/.*)?" path != null)
          || (builtins.match ".*/crates/ledgeline-apple-email-import/examples(/.*)?" path != null)
          # Reporter's non-Rust compile-time inputs.
          # The report page template (`include_str!`ed by
          # `page_templates.rs`); the sample folders are kept above.
          # Without these
          # `.#tests`, `.#clippy` and every Reporter build fail to compile
          # in the sandbox, which drops everything that is not Cargo source.
          || (builtins.match ".*/crates/ledgeline-reporter/src/app/page_templates(/.*)?" path != null)
          || (builtins.match ".*/src/(app/)?window-icon(-small)?\\.png" path != null)
          || (lib.hasSuffix "/assets" path && type == "directory")
          || (lib.hasSuffix "/assets/Info.plist.in" path)
          # The user docs' Markdown: `crates/ledgeline-server/build.rs` mirrors
          # it into `docs-embed/` for the assistant's offline docs search
          # Markdown only, so a new screenshot doesn't rebuild Rust.
          || (lib.hasPrefix (toString ./docs) path && (type == "directory" || lib.hasSuffix ".md" path));
      };

      # `crates/ledgeline-server/src/lib.rs` embeds `crates/ledgeline-server/spa/`
      # via `#[derive(RustEmbed)]`, and `build.rs` fills that folder by mirroring
      # `web/build` (or writes its own placeholder when there is none). Both are
      # git-ignored build artifacts, so neither is in `src`. Before every cargo
      # phase we drop a placeholder `index.html` into `web/build` for build.rs to
      # mirror, so `.#ledgeline` and `.#clippy` embed a SCRIPT-LESS placeholder
      # SPA — fine for proving the Rust compiles, links and passes, and useless
      # for anything about the real UI. The outputs that need the real
      # SvelteKit shell (`ledgelineWithSpa`, and `tests` wherever `hasRealSpa`,
      # for its CSP tests) override `preBuild` to copy `spaBuild` there instead.
      # Locally, `cd web && bun run build` before `cargo build` does the same.
      spaPlaceholder = ''
        mkdir -p web/build
        [ -e web/build/index.html ] || printf '%s\n' \
          '<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Ledgeline</title></head><body><h1>Ledgeline SPA not built (Nix/CI placeholder)</h1></body></html>' \
          > web/build/index.html
      '';

      nativeBuildInputs =
        [pkgs.pkg-config]
        ++ lib.optionals pkgs.stdenv.hostPlatform.isDarwin [pkgs.apple-sdk];

      # Desktop GUI (wry/tao/muda/rfd, default-on `gui` feature) native deps.
      # macOS links the system WKWebView via the Apple SDK (nothing extra here).
      # Linux needs the full webkitgtk/gtk/soup stack that wry/tao link against.
      buildInputs = lib.optionals pkgs.stdenv.hostPlatform.isLinux (with pkgs; [
        webkitgtk_4_1
        gtk3
        libsoup_3
        glib
        cairo
        pango
        gdk-pixbuf
        atk
        xdotool # provides libxdo, needed by tao
      ]);

      # Args shared by the dependency layer, the binary, and every check.
      commonArgs = {
        inherit src version nativeBuildInputs buildInputs;
        pname = "ledgeline";
        strictDeps = true;
        preBuild = spaPlaceholder;
      };

      # --- Linux EGL: keep WebKit's web process from aborting -----------------
      # WebKitGTK 2.52 calls `eglGetDisplay` while constructing a page and
      # `CRASH()`es outright when it gets EGL_NO_DISPLAY, so a blank window and
      # a `WebKitWebProcess` SIGABRT is what a non-NixOS host gets today.
      # libglvnd looks for an EGL vendor ICD in the three directories below, in
      # order. On NixOS the first exists; on Arch (or any other distro) only
      # the third does, and the vendor it names cannot be dlopen'd from a Nix
      # process — `/usr/lib/libEGL_mesa.so.0` needs the host's `libgallium`,
      # which is built against a different glibc and so is not (and must not
      # be) on a Nix binary's search path. glvnd therefore finds no vendor at
      # all and the web process dies before the first paint.
      #
      # No environment variable avoids this. Both WEBKIT_DISABLE_DMABUF_RENDERER
      # and WEBKIT_DISABLE_COMPOSITING_MODE were tried upstream; the abort is in
      # `initializePlatformDisplayIfNeeded`, ahead of either switch.
      #
      # The fix is to ship nixpkgs' own Mesa as a LAST-RESORT vendor: appended
      # to the search path, never substituted for it, so a working host driver
      # still wins wherever there is one. That is what nixGL does, minus the
      # extra tool. `--set-default` then `--suffix` is the whole trick (see
      # `linuxDist`): unset → the platform defaults go in first and the store
      # path lands after them; already set → the user's value is kept and the
      # store path still lands last. Both variables are colon-separated lists.
      #
      # GBM_BACKENDS_PATH matters more than it looks: without it Mesa logs
      #   MESA-LOADER: failed to open dri: /run/opengl-driver/lib/gbm/dri_gbm.so
      # which is not fatal but drops WebKit off the DMA-BUF path onto a slower
      # one. The ordering rule is load-bearing here too — on a NixOS box with a
      # proprietary driver the host's gbm backend is the only correct one.
      #
      # THE COST IS REAL: `pkgs.mesa`'s closure is ~1.0 GiB (most of it LLVM,
      # which every Gallium driver links) on a host whose store has no Mesa
      # already; on NixOS it is close to free. It is therefore paid ONLY by the
      # wrapped `linuxDist` below — `ledgeline` itself stays bare, so `checks`,
      # CI and any release artefact are untouched by this.
      glvndVendorDefaults = "/run/opengl-driver/share/glvnd/egl_vendor.d:/etc/glvnd/egl_vendor.d:/usr/share/glvnd/egl_vendor.d";
      mesaEglVendorDir = "${pkgs.mesa}/share/glvnd/egl_vendor.d";
      mesaDriDir = "${pkgs.mesa}/lib/dri";
      mesaGbmDir = "${pkgs.mesa}/lib/gbm";
      gbmBackendsDefault = "/run/opengl-driver/lib/gbm";

      # Imports shell out to `hledger`, which must therefore be findable at
      # RUN time. `hledger::resolve` tries, in order: the user's preference,
      # $LEDGELINE_HLEDGER, this baked path, then $PATH.
      #
      # Baking it is what makes a Nix install zero-config, and the case it
      # really exists for is macOS: an app bundle launched from Finder does
      # NOT inherit the shell's PATH, so a user with hledger installed and
      # working in their terminal would still get "hledger was not found" from
      # Ledgeline.app. The preference exists for everyone else.
      #
      # The cost is honest and worth knowing: this puts hledger's ~158 MiB
      # closure into the binary's runtime closure. To opt out, set this to
      # `null` — resolution then falls through to $PATH and the preference,
      # and the UI's "set hledger path" banner covers the rest.
      hledgerPath = "${hledger2}/bin/hledger";

      # Applied ONLY to the two outputs that produce a runnable binary. It is
      # deliberately kept out of `commonArgs`: `cargoArtifacts` is the cached
      # third-party dependency layer, and threading a store path through it
      # would invalidate that cache on every hledger bump for no benefit —
      # nothing in the dependency layer reads this.
      hledgerEnv = lib.optionalAttrs (hledgerPath != null) {
        LEDGELINE_HLEDGER_PATH = hledgerPath;
      };

      # crane's default `cargoExtraArgs` plus `-p ledgeline`: build the
      # binary's package, not the whole workspace (see `ledgeline` below).
      ledgelineOnly = "--locked -p ledgeline";

      # THE CACHING WIN: build only the workspace's third-party dependencies
      # (incl. the whole wry/tao GUI stack) from a dummy source. Source-only
      # changes reuse this layer verbatim, so rebuilds/retests skip recompiling
      # every dependency.
      #
      # There are TWO layers, one per cargo profile, because a layer is only
      # reused by builds with the same profile:
      #   * `cargoArtifacts` — `release` (fat LTO), for what ships:
      #     `ledgeline`, `ledgelineWithSpa` and everything built on them
      #     (macApp/macDist, linuxDist). Both are `cargo build -p ledgeline`,
      #     so that is exactly what this layer runs.
      #   * `cargoArtifactsCi` — the `ci` profile (release without LTO, see
      #     Cargo.toml), for the CI checks: `clippy` and `tests`.
      #     Testing under `release` LTO-linked each of ~150 test binaries,
      #     which cost most of an hour on Linux and over two on macOS.
      #
      # A layer must also compile dependencies with the SAME resolved features
      # as the outputs that reuse it, or cargo's fingerprints miss and those
      # crates are rebuilt per commit. Features are unified over the packages
      # a command SELECTS, so both the feature flags and the `-p` selection
      # must match:
      #   * `clippy` and `tests` pass `--features ledgeline-ffi/mobile` over
      #     the whole workspace (the feature turns on ledgeline-ffi's server
      #     deps; a featureless layer made them recompile the mbr crates on
      #     every run). The ci layer runs `check` (what clippy reuses) and
      #     `test --no-run` (`tests`) with exactly that.
      #     Nothing else may test a `-p` subset on this layer: `test -p
      #     ledgeline` resolves features for ledgeline alone, which the
      #     workspace pass does not cover (CI run 45513409069 recompiled 122
      #     crates for the old `spaShellCsp` check, which did exactly that).
      #     That is why the real-SPA CSP tests run inside `tests` now.
      #   * `ledgeline`/`ledgelineWithSpa` run `build -p ledgeline`; the
      #     release layer used to build the whole workspace and they rebuilt
      #     ~160-220 dependency crates (with fat LTO) every time. The
      #     invoicer's release builds have their own chained layer
      #     (`cargoArtifactsInvoicer`, below).
      mobileFeature = "--features ledgeline-ffi/mobile";
      # A dependency layer compiles crane's dummy source: every crate an empty
      # `main`, its manifest stripped of package metadata. So cargo's manifest
      # lints call every dependency of the selected package unused, and
      # `workspace.package`'s authors, license and repository too. Nothing in
      # a dummy build can warn about real code, so the layers print no
      # warnings; the real builds still lint. Display only: the fingerprints
      # are the same, so the real builds reuse the layers as before.
      quietDummyBuild = {CARGO_BUILD_WARNINGS = "allow";};
      cargoArtifacts = craneLib.buildDepsOnly (commonArgs
        // quietDummyBuild
        // {
          src = craneLib.cleanCargoSource ./.;
          doCheck = false;
          buildPhaseCargoCommand = "cargoWithProfile build ${ledgelineOnly}";
        });
      ciProfile = {CARGO_PROFILE = "ci";};
      cargoArtifactsCi = craneLib.buildDepsOnly (commonArgs
        // ciProfile
        // quietDummyBuild
        // {
          src = craneLib.cleanCargoSource ./.;
          # `ledgeline-ci-deps-<version>`, told apart from the release layer.
          pname = "ledgeline-ci";
          buildPhaseCargoCommand = "cargoWithProfile check --locked --all-targets ${mobileFeature}";
          checkPhaseCargoCommand = "cargoWithProfile test --locked --no-run ${mobileFeature}";
        });

      # The workspace binary (`ledgeline` = axum server + wry/tao GUI). Tests run
      # in the `tests` check, so skip them here.
      ledgeline = craneLib.buildPackage (commonArgs
        // hledgerEnv
        // {
          inherit cargoArtifacts;
          # The binary's package only. The workspace also holds
          # `ledgeline-ffi`, a `staticlib` for the iOS app, and crane installs
          # every staticlib a build produces into `$out/lib` — which would ship
          # it inside the desktop package for nothing.
          cargoExtraArgs = ledgelineOnly;
          doCheck = false;
          meta = {
            description = "Ledgeline — local hledger GUI (axum server + wry/tao webview) with embedded SPA";
            homepage = "https://github.com/zmre/ledgeline";
            license = lib.licenses.agpl3Plus;
            mainProgram = "ledgeline";
            platforms = lib.platforms.unix;
          };
        });

      # `ledgeline-repo-journal`: a CLI that writes an hledger
      # journal of a git + GitHub repository's activity. No SPA and no
      # hledger: it reads the journal with ledgeline-core. It shells out to
      # `git`, `gh` and (for crates.io) `curl`, so the wrapper SUFFIXES all
      # three onto PATH: a user's own git, gh and curl (and gh's login, which
      # lives in their config dir, not here) win, and a machine with none of
      # them still works once `gh auth login` has run. The default installs
      # (`macDist`, `linuxDist`) carry it, so it is on PATH beside
      # `ledgeline`; `.#ledgeline-repo-journal` installs it alone.
      repoJournal = craneLib.buildPackage (commonArgs
        // {
          inherit cargoArtifacts;
          pname = "ledgeline-repo-journal";
          cargoExtraArgs = "--locked -p ledgeline-repo-journal";
          doCheck = false;
          nativeBuildInputs = (commonArgs.nativeBuildInputs or []) ++ [pkgs.makeBinaryWrapper];
          postInstall = ''
            wrapProgram "$out/bin/ledgeline-repo-journal" \
              --suffix PATH : ${lib.makeBinPath [pkgs.git pkgs.gh pkgs.curl]}
          '';
          meta = {
            description = "Writes an hledger journal of a git + GitHub repository's activity, appending only what's new";
            homepage = "https://github.com/zmre/ledgeline";
            license = lib.licenses.agpl3Plus;
            mainProgram = "ledgeline-repo-journal";
            platforms = lib.platforms.unix;
          };
        });

      # `ledgeline-apple-email-import`: a CLI that turns Apple's "Your receipt
      # from Apple." emails (IMAP, or .eml/mbox files) into a CSV of line
      # items for hledger's CSV rules. No SPA and no hledger at run time; it
      # carries its own rustls roots, so no wrapper. Carried by the default
      # installs like `ledgeline-repo-journal`; `.#ledgeline-apple-email-import`
      # installs it alone.
      appleEmailImport = craneLib.buildPackage (commonArgs
        // {
          inherit cargoArtifacts;
          pname = "ledgeline-apple-email-import";
          cargoExtraArgs = "--locked -p ledgeline-apple-email-import";
          doCheck = false;
          meta = {
            description = "Turns Apple receipt emails into a CSV of line items for hledger";
            homepage = "https://github.com/zmre/ledgeline";
            license = lib.licenses.agpl3Plus;
            mainProgram = "ledgeline-apple-email-import";
            platforms = lib.platforms.unix;
          };
        });

      # `ledgeline-fetcher`: REST API calls to CSV for hledger rules files
      # (`source | ledgeline-fetcher @recipe.largs`). Self-contained (reqwest
      # with rustls), so no wrapper. The default installs carry it beside
      # `ledgeline-repo-journal`; `.#ledgeline-fetcher` installs it alone.
      # The binary is in the `ledgeline-sync` crate (its `cli` feature, on by
      # default), which also holds the sync engine the apps embed.
      fetcher = craneLib.buildPackage (commonArgs
        // {
          inherit cargoArtifacts;
          pname = "ledgeline-fetcher";
          cargoExtraArgs = "--locked -p ledgeline-sync --bin ledgeline-fetcher";
          doCheck = false;
          meta = {
            description = "Fetches records from REST APIs into a CSV for hledger rules files";
            homepage = "https://github.com/zmre/ledgeline";
            license = lib.licenses.agpl3Plus;
            mainProgram = "ledgeline-fetcher";
            platforms = lib.platforms.unix;
          };
        });

      # `ledgeline-ffi/mobile` so the iOS crate's in-process app (the server
      # router behind `LedgelineApp::handle`) is linted and tested on every
      # host too; without it only the crate's storage half compiles. It adds
      # no third-party crate the server does not already pull in.
      # The invoicer's iOS crate (`invoicer-ffi`) needs no flag: its
      # in-process server (`ledgeline-invoicer/mobile`, ledgeline-ffi's
      # `transport`) is always on, and both are subsets of what the workspace
      # pass already builds.
      clippy = craneLib.cargoClippy (commonArgs
        // ciProfile
        // {
          cargoArtifacts = cargoArtifactsCi;
          cargoClippyExtraArgs = "--all-targets ${mobileFeature} -- -D warnings";
        });

      # The whole workspace suite. On every system with a pinned SPA hash
      # (`hasRealSpa`) it embeds BOTH real SPAs (`spaBuild`, `invoicerSpaBuild`)
      # instead of the placeholder and sets `LEDGELINE_REQUIRE_REAL_SPA=1`, so
      # the two real-shell CSP tests in the suite —
      # crates/ledgeline-server/tests/spa_shell_csp.rs and the invoicer's
      # `app::spa_shell_csp_tests` — FAIL on a placeholder instead of skipping.
      # `security::shell_csp` hashes the inline scripts of whatever is
      # embedded, so without the real shell a SvelteKit upgrade could ship one
      # the policy refuses (a blank window) with every check green. The
      # browser-level twins are the two csp.same-origin e2e specs.
      #
      # These used to be two separate checks (`spaShellCsp`,
      # `invoicerSpaShellCsp`), each its own `cargoTest` with a different
      # `preBuild`, and so each recompiling every workspace crate to run one
      # test (and each needing its own feature-resolution pass in the ci deps
      # layer). Folded in, a Rust change compiles the workspace once. The cost
      # is that an SPA-only change now re-runs the whole suite rather than two
      # single tests — about the same compile, since both checks recompiled
      # the workspace anyway. Every other test is placeholder-agnostic: locally
      # `cargo test` runs against the real shell whenever web/build exists.
      #
      # Elsewhere (aarch64-linux, no hash) the placeholder stays, so the suite
      # still evaluates and runs; the two CSP tests then only print a note.
      # The assistant's tests run hledger, and the build sandbox has no
      # hledger on PATH. `LEDGELINE_HLEDGER` hands them one at run time; it
      # is not `hledgerEnv`, whose compile-time path would break the tests of
      # hledger's lookup order (prefs.rs), which expect nothing to be found.
      tests = craneLib.cargoTest (commonArgs
        // ciProfile
        // {
          LEDGELINE_HLEDGER = "${hledger2}/bin/hledger";
          cargoArtifacts = cargoArtifactsCi;
          # `--no-fail-fast`: one red test binary shouldn't hide the next.
          cargoTestExtraArgs = "--no-fail-fast ${mobileFeature}";
        }
        // lib.optionalAttrs hasRealSpa {
          preBuild = embedRealSpa + embedInvoicerSpa;
          LEDGELINE_REQUIRE_REAL_SPA = "1";
        });

      fmt = craneLib.cargoFmt {
        inherit src version;
        pname = "ledgeline";
      };

      # --- macOS app bundle (`.#macApp` → Ledgeline.app) ---------------------
      # `.#ledgeline` embeds the CI PLACEHOLDER SPA (web/build is absent in the
      # sandbox). A real distributable must embed the ACTUAL SvelteKit UI, so we
      # build the SPA in Nix (bun) and feed it into a dedicated crane build.
      # This whole block is only ever forced on systems with a pinned
      # `spaNodeModulesHashes` entry (see `hasRealSpa`).

      # 1. node_modules for the SPA. `bun install` needs the network, so this is
      #    a fixed-output derivation: the recursive `outputHash` pins the exact
      #    dependency tree from the workspace's root `bun.lock`. `--ignore-scripts` keeps it
      #    deterministic — the SvelteKit `prepare` (`svelte-kit sync`) runs in
      #    the build below, not here; the native binaries (esbuild, rollup,
      #    @tailwindcss/oxide) are ordinary per-platform packages that land with
      #    no install script. The hash is platform-specific (it captures the
      #    aarch64-darwin native deps); re-pin it if `bun.lock` changes.
      #
      #    A STALE PIN HERE IS INVISIBLE UNTIL THE CACHE DROPS THE PATH. A
      #    fixed-output derivation's store path comes from its hash, not its
      #    inputs, so while the old path is substitutable from Cachix nothing
      #    ever runs the builder and nothing compares. Adding a dev dependency
      #    and forgetting this line therefore passes CI indefinitely and then
      #    fails, on an unrelated commit, whenever the eviction happens — which
      #    is exactly how it went: the `@testing-library/svelte` + `jsdom` bump
      #    landed weeks before the build that reported it.
      # See `outputHash` below for why this is keyed by system.
      # Re-pinned (aarch64-darwin, x86_64-linux) for the bun.lock security
      # bumps — brace-expansion, undici, source-map-js, postcss-selector-parser:
      # the FOD hash covers the resolved `node_modules`, so any dependency
      # change, even a transitive patch release, invalidates it.
      #
      # An FOD hash can only be produced ON the platform it describes, so an
      # entry here can only be refreshed by a runner of that architecture: the
      # build fails with a mismatch naming the correct value, and that value
      # gets pasted in. That is a red CI job rather than a broken
      # `nix profile install` only because the `build` job builds `linuxDist`
      # and the release matrix builds the Mac — every system that has an entry
      # below is built by something.
      #
      # This is not a corner: `spaNodeModules` is reached from `packages.default`
      # on EVERY system (macDist on darwin, linuxDist on Linux), so a stale hash
      # here breaks `nix build github:zmre/ledgeline` with no attribute at all.
      spaNodeModulesHashes = {
        aarch64-darwin = "sha256-/w9Y+xoFQxg3RR2IGVH7oikKbxeaPcTVWKhBR+wn7yw=";
        x86_64-linux = "sha256-VvT37Aw8P8gO/flaVFYyCj0NdMYmRFMDOIXsFAbIWE8=";
      };

      # Whether this system can build anything with a real SPA in it. Every
      # output that forces `spaNodeModules` (the real-SPA binaries, macDist,
      # linuxDist, the real-SPA `tests`, and `packages`/`apps.default` on top
      # of them) is gated on this, so a system with no pin (aarch64-linux
      # today) still EVALUATES — `nix flake check --all-systems` included —
      # and falls back to the placeholder-SPA `ledgeline`, rather than
      # throwing the moment anything touches `default`.
      hasRealSpa = spaNodeModulesHashes ? ${system};

      # The bun WORKSPACE (root package.json: web/, invoicer/web,
      # reporter/web and packages/*). `bun install` only needs the manifests and the
      # one root bun.lock, so the FOD's source is just those: editing any source
      # file leaves this derivation alone. A new workspace member must add its
      # package.json here, or the frozen install fails on a lockfile that names
      # a workspace it cannot see.
      spaWorkspaceManifests = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./package.json
          ./bun.lock
          ./bunfig.toml
          ./web/package.json
          ./invoicer/web/package.json
          ./reporter/web/package.json
          ./packages/ui/package.json
        ];
      };

      spaNodeModules = pkgs.stdenv.mkDerivation {
        pname = "ledgeline-spa-node-modules";
        inherit version;
        src = spaWorkspaceManifests;
        nativeBuildInputs = [pkgs.bun];
        dontConfigure = true;
        buildPhase = ''
          export HOME="$TMPDIR"
          export BUN_INSTALL_CACHE_DIR="$TMPDIR/bun-cache"
          bun install --frozen-lockfile --no-progress --ignore-scripts
        '';
        # The hoisted root node_modules (bunfig.toml), which also holds the
        # workspace links (`node_modules/web -> ../web`,
        # `node_modules/@ledgeline/ui -> ../../packages/ui`). They are RELATIVE
        # links and dangle here; they resolve once `spaBuild` lays this tree
        # over the source. Plus any member's own node_modules, should bun ever
        # need one for a version conflict hoisting cannot resolve.
        installPhase = ''
          mkdir -p "$out"
          cp -R node_modules "$out/"
          for member in web invoicer/web reporter/web packages/*; do
            if [ -d "$member/node_modules" ]; then
              mkdir -p "$out/$member"
              cp -R "$member/node_modules" "$out/$member/"
            fi
          done
        '';
        dontFixup = true;
        outputHashMode = "recursive";
        outputHashAlgo = "sha256";
        # PER-SYSTEM by necessity: the tree contains platform-specific native
        # binaries (esbuild, rollup, @tailwindcss/oxide), so the recursive
        # hash differs on every system and can only be produced by building
        # there. A system with no entry gets a build-time error naming itself,
        # rather than a confusing hash mismatch against someone else's platform.
        outputHash =
          spaNodeModulesHashes.${
            system
          } or (throw
            "ledgeline: no spaNodeModules outputHash pinned for ${system}. Build it there and add the hash to `spaNodeModulesHashes` in flake.nix.");
      };

      # 2. The static SPA (`web/build`). Pure/offline: reuses the pinned
      #    node_modules, runs `svelte-kit sync`, then `vite build`
      #    (adapter-static → a client-only bundle with an index.html fallback).
      #    A function of the workspace member, because the invoicer's SPA
      #    (`invoicer/web`, `invoicerSpaBuild`) is built the same way from the
      #    same `spaNodeModules`: one FOD hash covers both apps.
      mkSpaBuild = {
        pname,
        # The member's directory, relative to the workspace root.
        member,
        # The member's source tree, as a path (`./web`).
        memberSrc,
      }:
        pkgs.stdenv.mkDerivation {
          inherit pname version;
          # The workspace root, not just the member: each imports packages/ui
          # as source (`#ui/*` -> `@ledgeline/ui`), and the node_modules tree's
          # workspace links point at both.
          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./package.json
              ./bun.lock
              ./bunfig.toml
              memberSrc
              ./packages
            ];
          };
          # nodejs is here for `patchShebangs` below, not to run the build (bun
          # does that) — it is what the rewritten shebangs point AT.
          nativeBuildInputs = [pkgs.bun pkgs.nodejs_24];
          dontConfigure = true;
          buildPhase = ''
            export HOME="$TMPDIR"
            cp -R ${spaNodeModules}/. ./
            chmod -R u+w node_modules
            for member in web invoicer/web reporter/web packages/*; do
              [ ! -d "$member/node_modules" ] || chmod -R u+w "$member/node_modules"
            done
            # The `.bin` shims npm/bun generate carry `#!/usr/bin/env node`, and
            # the LINUX build sandbox has no /usr/bin/env — so `svelte-kit` and
            # `vite` died with "bad interpreter". The darwin sandbox does have
            # it, which is the only reason this ever worked there. Repoint them
            # at the nodejs in this build. Done on the COPY, never on the
            # fixed-output `spaNodeModules` itself, whose contents must stay
            # exactly what the pinned hash covers.
            #
            # The WHOLE tree, not just `.bin`: the entries there are SYMLINKS
            # into the packages and `patchShebangs` only rewrites regular files,
            # so pointing it at `.bin` alone reported success and changed
            # nothing.
            patchShebangs node_modules
            cd ${member}
            bun run prepare
            bun run build
          '';
          # Still in the member: stdenv runs every phase in one shell.
          installPhase = ''
            mkdir -p "$out"
            cp -R build/. "$out/"
          '';
        };

      spaBuild = mkSpaBuild {
        pname = "ledgeline-spa";
        member = "web";
        memberSrc = ./web;
      };

      # The invoicer's SPA (`invoicer/web/build`, served under `/app`), the
      # same way from the same `spaNodeModules`.
      invoicerSpaBuild = mkSpaBuild {
        pname = "ledgeline-invoicer-spa";
        member = "invoicer/web";
        memberSrc = ./invoicer/web;
      };

      # Ledgeline Reporter's SPA and report-page
      # widget (`reporter/web/build`; the SPA under `/app`, the widget under
      # `/.ledgeline-reporter/`), the same way from the same `spaNodeModules`.
      # Its `bun run build` runs both vite builds.
      reporterSpaBuild = mkSpaBuild {
        pname = "ledgeline-reporter-spa";
        member = "reporter/web";
        memberSrc = ./reporter/web;
      };

      # 3. The `ledgeline` binary with the REAL SPA baked in (rust-embed reads
      #    web/build at compile time). Reuses the cached dependency layer, so
      #    only the workspace crates recompile — now against the real UI.
      embedRealSpa = ''
        mkdir -p web/build
        cp -R ${spaBuild}/. web/build/
      '';
      ledgelineWithSpa = craneLib.buildPackage (commonArgs
        // hledgerEnv
        // {
          inherit cargoArtifacts;
          cargoExtraArgs = ledgelineOnly;
          doCheck = false;
          preBuild = embedRealSpa;
          meta = ledgeline.meta;
        });

      # 3c. Ledgeline Invoicer (`ledgeline-invoicer`, invoicer/): the same
      #     three steps for the second app. Its build.rs mirrors
      #     `invoicer/web/build` into the crate's `spa/`, as the server's does
      #     with `web/build`. The `--server`/`gui` binary does not depend on
      #     `ledgeline` (the server crate), so `web/build` is not needed here.
      embedInvoicerSpa = ''
        mkdir -p invoicer/web/build
        cp -R ${invoicerSpaBuild}/. invoicer/web/build/
      '';
      invoicerOnly = "--locked -p ledgeline-invoicer";

      # The invoicer's release-profile dependency layer, CHAINED on
      # `cargoArtifacts` rather than folded into it: `cargo build -p
      # ledgeline-invoicer` resolves ~130 crates `-p ledgeline` does not (MBR
      # and its tree) and different features for some shared ones, and only
      # some builds want only Ledgeline (`.#ledgeline`, the Ledgeline-only CI
      # and release steps). Folding it in would make those compile all of that
      # for nothing. Chained, this layer starts
      # from Ledgeline's and adds only the difference, and Ledgeline's own
      # builds never see it.
      #
      # `cargoBuild` over `mkDummySrc` because `buildDepsOnly` always starts
      # from nothing (it forces `cargoArtifacts = null`); this is the same
      # dummy source it builds, so the fingerprints line up the same way.
      # `cargoVendorDir` is given, as `buildDepsOnly` does internally, because
      # vendoring from the dummy source would read its Cargo.lock out of a
      # derivation at evaluation time (import-from-derivation).
      cargoArtifactsInvoicer = let
        cargoSrc = craneLib.cleanCargoSource ./.;
      in
        craneLib.cargoBuild (commonArgs
          // quietDummyBuild
          // {
            inherit cargoArtifacts;
            pname = "ledgeline-invoicer-deps";
            src = craneLib.mkDummySrc {src = cargoSrc;};
            cargoVendorDir = craneLib.vendorCargoDeps {src = cargoSrc;};
            cargoExtraArgs = invoicerOnly;
            doCheck = false;
          });

      # The `ledgeline-invoicer` binary with the REAL invoicer SPA embedded
      # (the counterpart of `ledgelineWithSpa`; there is no placeholder-SPA
      # `invoicer` output, since `.#tests`/`.#clippy` already build the crate).
      # No `hledgerEnv`: the invoicer runs no hledger, so baking the path in
      # would only put hledger's closure into this one's.
      invoicerWithSpa = craneLib.buildPackage (commonArgs
        // {
          pname = "ledgeline-invoicer";
          cargoArtifacts = cargoArtifactsInvoicer;
          cargoExtraArgs = invoicerOnly;
          doCheck = false;
          preBuild = embedInvoicerSpa;
          meta =
            ledgeline.meta
            // {
              description = "Ledgeline Invoicer — plain-text invoices linked into hledger books (desktop app and CLI)";
              mainProgram = "ledgeline-invoicer";
            };
        });

      # 3d. Ledgeline Reporter (`ledgeline-reporter`,
      #     reporter/): the same three steps again. Its
      #     build.rs mirrors `reporter/web/build` into the crate's `spa/`.
      embedReporterSpa = ''
        mkdir -p reporter/web/build
        cp -R ${reporterSpaBuild}/. reporter/web/build/
      '';
      reporterOnly = "--locked -p ledgeline-reporter";

      # Reporter's release-profile dependency layer, chained on the
      # INVOICER's, not on Ledgeline's: Reporter renders its pages with the
      # same MBR crates (mbr-core, mbr-server, mbr-markdown-browser, the
      # ~130 crates `-p ledgeline` never resolves), so starting from the
      # invoicer's layer leaves only Reporter's own difference to compile
      # (the assistant and keychain crates, and MBR's few feature
      # differences). Same shape as `cargoArtifactsInvoicer`, for the same
      # reasons; Ledgeline's and the invoicer's builds never see it.
      cargoArtifactsReporter = let
        cargoSrc = craneLib.cleanCargoSource ./.;
      in
        craneLib.cargoBuild (commonArgs
          // quietDummyBuild
          // {
            cargoArtifacts = cargoArtifactsInvoicer;
            pname = "ledgeline-reporter-deps";
            src = craneLib.mkDummySrc {src = cargoSrc;};
            cargoVendorDir = craneLib.vendorCargoDeps {src = cargoSrc;};
            cargoExtraArgs = reporterOnly;
            doCheck = false;
          });

      # The `ledgeline-reporter` binary with the REAL reporter SPA and widget
      # embedded (the counterpart of `invoicerWithSpa`).
      #
      # Reporter RUNS hledger (every hledger block), but no `hledgerEnv`:
      # Reporter reads no compile-time path (its lookup is
      # $LEDGELINE_HLEDGER, the hledger beside the binary, then $PATH;
      # `app/blocks.rs`), so baking one in would change nothing. The bundle
      # ships hledger beside it (`reporterMacApp`), and `linuxDist` sets a
      # default $LEDGELINE_HLEDGER in its wrapper.
      reporterArgs =
        commonArgs
        // {
          pname = "ledgeline-reporter";
          cargoArtifacts = cargoArtifactsReporter;
          cargoExtraArgs = reporterOnly;
          doCheck = false;
          preBuild = embedReporterSpa;
          meta =
            ledgeline.meta
            // {
              description = "Ledgeline Reporter — reports and trackers over hledger journals (desktop app and CLI)";
              mainProgram = "ledgeline-reporter";
            };
        };
      reporterWithSpa = craneLib.buildPackage reporterArgs;

      # `reporterWithSpa` with the test fakes on (LEDGELINE_AI_FAKE, the
      # scripted model reporter/web/e2e/assistant.e2e.ts needs), for CI's `e2e`
      # job. Never shipped. `test-fakes` turns on features of workspace crates
      # only, so Reporter's dependency layer is reused as it is.
      reporterForE2e = craneLib.buildPackage (reporterArgs
        // {
          pname = "ledgeline-reporter-e2e";
          cargoExtraArgs = "${reporterOnly} --features test-fakes";
        });

      # 4. Icon: assets/ledgeline.png (1024²) → a multi-resolution
      #    ledgeline.icns. imagemagick downsizes to each icns slot; png2icns
      #    (libicns) assembles them — no macOS `iconutil` required, so it builds
      #    in the pure Nix sandbox. This is the pre-macOS-26 fallback
      #    (CFBundleIconFile); macOS 26+ uses the layered icon in
      #    assets/Assets.car (CFBundleIconName). Both are generated from the
      #    sources by scripts/gen-icons.sh, which needs Xcode and so runs
      #    outside the sandbox; its outputs are committed.
      #
      #    The ≤48px slots come from assets/ledgeline-small.png, a zoomed-in
      #    crop of the same art: at list-view sizes the full design is a blur.
      #    `iconSourceFor` is shared with the Linux hicolor icons below.
      #
      #    The invoicer's icon is the same pair under assets/invoicer/ (its
      #    "-small" is a copy of the full one; see scripts/gen-icons.sh), and
      #    its layered icon is assets/invoicer/Assets.car.
      ledgelineIcon = {
        big = ./assets/ledgeline.png;
        small = ./assets/ledgeline-small.png;
      };
      invoicerIcon = {
        big = ./assets/invoicer/ledgeline-invoicer.png;
        small = ./assets/invoicer/ledgeline-invoicer-small.png;
      };
      # Reporter's, the same pair under assets/reporter/ (scripts/gen-icons.sh
      # from assets/LedgelineReporter.icon), and its layered icon
      # assets/reporter/Assets.car.
      reporterIcon = {
        big = ./assets/reporter/ledgeline-reporter.png;
        small = ./assets/reporter/ledgeline-reporter-small.png;
      };
      iconSourceFor = icon: s:
        if s <= 48
        then icon.small
        else icon.big;
      resizeIcon = icon: s: out: ''magick ${iconSourceFor icon s} -resize ${toString s}x${toString s} "${out}"'';
      mkIcns = name: icon:
        pkgs.runCommand name {
          nativeBuildInputs = [pkgs.imagemagick pkgs.libicns];
        } ''
          ${lib.concatMapStringsSep "\n" (s: resizeIcon icon s "icon_${toString s}.png") [16 32 48 128 256 512 1024]}
          png2icns "$out" icon_16.png icon_32.png icon_48.png icon_128.png \
            icon_256.png icon_512.png icon_1024.png
        '';
      ledgelineIcns = mkIcns "ledgeline.icns" ledgelineIcon;
      invoicerIcns = mkIcns "ledgeline-invoicer.icns" invoicerIcon;
      reporterIcns = mkIcns "ledgeline-reporter.icns" reporterIcon;

      # 5. The `hledger` the DMG SHIPS, so a downloaded Ledgeline can import
      #    without the user installing anything.
      #
      #    WHY BUNDLE AT ALL: imports shell out to hledger, and neither of the
      #    other ways to find one survives distribution. The baked
      #    `LEDGELINE_HLEDGER_PATH` is a `/nix/store/…` path that does not
      #    exist on a user's Mac, and `$PATH` inside a Finder-launched `.app`
      #    is launchd's, not the one their shell exports — so a user with
      #    Homebrew hledger working in their terminal still gets "hledger was
      #    not found". `hledger::sibling_hledger` (resolution step 4) is what
      #    finds this copy.
      #
      #    WHY OUR OWN BUILD rather than hledger's release binary:
      #    hledger's 2.0 mac-arm64 release binary is `minos 26.0`, and
      #    Ledgeline runs on macOS 14. Built here from source with nixpkgs'
      #    darwin stdenv, it is `minos 14.0`; built from the 2.0 sdist, its
      #    output was byte-identical to the release binary's on every fixture
      #    (1,253 outputs compared). The price is the de-nixing in
      #    `bundledHledger` below: four vendored dylibs and a retargeted
      #    libiconv.
      #
      #    `bundledHledgerVersion` is the version that commit reports, for
      #    the bundle's store name. The Windows legs build the same commit
      #    (.github/workflows/hledger-windows.yml); `scripts/release.sh
      #    check` holds its `HLEDGER_REV` to the `hledger-src` input above.
      #    Apple Silicon only: there has been no Intel Mac build since 0.4.0.
      bundledHledgerVersion = "2.0.99";

      # hledger 2, BUILT FROM SOURCE by hledger's own flake (the `hledger-src`
      # input) with our nixpkgs' Haskell set. The point is the macOS floor:
      # hledger's own 2.0 mac-arm64 binary is `minos 26.0`, while nixpkgs'
      # darwin stdenv targets 14.0, so a nix build of the same source keeps
      # Ledgeline on macOS 14. The commit is on `main`, so it reports itself
      # as the development version 2.0.99.
      #
      # Upstream's package is only `bin/hledger`, with the Haskell libraries
      # linked in (`justStaticExecutables`). The C libraries (gmp, ffi,
      # ncurses, zlib, iconv) stay dynamic, store-linked; `bundledHledger`
      # below depends on that.
      #
      # This is THE hledger of this flake: the baked `hledgerPath`, the nix
      # tests, the dev shell's `hledger`, and (de-nixed) the DMG's. nixpkgs'
      # 1.52 stays in the dev shell as `hledger1` for the dual-version checks.
      hledger2 = hledger-src.packages.${system}.hledger;

      # Dev-shell names for the two hledgers: `hledger1` is nixpkgs' 1.52,
      # `hledger2` is `hledger2` again. Plain `hledger` comes from `hledger2`.
      hledgerWebOnly = pkgs.runCommand "hledger-web-only-${pkgs.hledger-web.version}" {} ''
        mkdir -p "$out/bin"
        ln -s ${pkgs.hledger-web}/bin/hledger-web "$out/bin/hledger-web"
      '';
      hledgerDevAliases = pkgs.runCommand "hledger-dev-aliases" {} ''
        mkdir -p "$out/bin"
        ln -s ${pkgs.hledger}/bin/hledger "$out/bin/hledger1"
        ln -s ${hledger2}/bin/hledger "$out/bin/hledger2"
      '';

      # libffi for the bundle. nixpkgs' darwin libffi is Apple's, with one
      # patch: the trampolines dylib it dlopens on the first closure
      # allocation moves from /usr/lib to its own store path. Vendored as-is,
      # that path is missing on a Mac without Nix, and libffi ABORTS
      # (`Assertion failed: (trampoline_handle)`), as measured. The
      # system /usr/lib/libffi.dylib is no way out either: it declares
      # compatibility version 1.0.0 against the 9.0.0 our binary records.
      # So this one dlopens `@loader_path/…`, i.e. next to itself in
      # Frameworks/, where the bundle puts the trampolines. Same source, same
      # ABI; only that string differs. hledger made no closure allocations in
      # any command measured, so this guards a path rather than a known crash.
      libffiBundled = pkgs.libffi.overrideAttrs (_old: {
        postPatch = ''
          substituteInPlace src/closures.c --replace-fail \
            /usr/lib/libffi-trampolines.dylib @loader_path/libffi-trampolines.dylib
        '';
      });

      # `hledger2` de-nixed for an app bundle; `macApp` ships it. The output mirrors `Contents/`:
      #
      #   $out/MacOS/hledger        the binary
      #   $out/Frameworks/*.dylib   the non-system dylibs it needs
      #
      # so `cp -R $out/* Ledgeline.app/Contents/` drops it in place. Each
      # `/nix/store` load path is handled one of three ways:
      #
      #   * libiconv → /usr/lib/libiconv.2.dylib. nixpkgs' is Apple's
      #     libiconv, exporting the same unprefixed `_iconv*` as the system
      #     one, with the same compatibility version (7.0.0). The system copy
      #     also finds its own i18n data, which a vendored copy would look for
      #     in the store. `macApp` already does this for `ledgeline`, on
      #     macOS 14. The `nm` check below keeps the premise honest.
      #   * libffi → `libffiBundled` plus its trampolines (see above).
      #   * anything else (today gmp, ncursesw, zlib) → copied as-is.
      #
      # Vendored paths become `@executable_path/../Frameworks/<name>`, in the
      # binary and in each vendored dylib (its own id and its links to the
      # others). The walk is breadth-first over the dylibs it copies, so a
      # dependency of a dependency is vendored too. `@executable_path`, not
      # `@rpath`: only this binary loads them, and it needs no LC_RPATH.
      bundledHledger =
        pkgs.runCommand "hledger-bundled-${bundledHledgerVersion}" {
          nativeBuildInputs = [pkgs.darwin.cctools pkgs.darwin.sigtool];
        } ''
          mkdir -p "$out/MacOS" "$out/Frameworks"
          bin="$out/MacOS/hledger"
          fw="$out/Frameworks"
          cp ${hledger2}/bin/hledger "$bin"
          chmod u+w "$bin"

          # Store links of one Mach-O. `NR > 1` drops the header line (the
          # file's own path); for a dylib the next line is its own id, which
          # is rewritten as soon as the dylib is copied, so it never shows.
          storeLinks() {
            otool -L "$1" | awk 'NR > 1 && index($1, "/nix/store") == 1 { print $1 }'
          }

          vendor() { # <source file> <name in Frameworks/>
            cp -L "$1" "$fw/$2"
            chmod u+w "$fw/$2"
            install_name_tool -id "@executable_path/../Frameworks/$2" "$fw/$2"
          }

          queue=("$bin")
          while [ ''${#queue[@]} -gt 0 ]; do
            macho="''${queue[0]}"
            queue=("''${queue[@]:1}")
            for lib in $(storeLinks "$macho"); do
              name=$(basename "$lib")
              case "$name" in
                libiconv.2.dylib)
                  install_name_tool -change "$lib" /usr/lib/libiconv.2.dylib "$macho"
                  continue
                  ;;
              esac
              if [ ! -e "$fw/$name" ]; then
                case "$name" in
                  libffi.7.dylib)
                    vendor ${libffiBundled}/lib/libffi.7.dylib "$name"
                    vendor ${libffiBundled}/lib/libffi-trampolines.dylib libffi-trampolines.dylib
                    ;;
                  # `-L` in `vendor`: store dylibs are often symlinks; the
                  # load path keeps the link's name.
                  *) vendor "$lib" "$name" ;;
                esac
                queue+=("$fw/$name")
              fi
              install_name_tool -change "$lib" "@executable_path/../Frameworks/$name" "$macho"
            done
          done

          # The libiconv retarget is sound only while the imports are Apple's
          # unprefixed names. GNU libiconv exports `_libiconv_open` & co.,
          # which /usr/lib/libiconv.2.dylib lacks: dyld would fail at launch.
          # To a file, not a pipe, so a failing `nm` aborts (set -e).
          nm -u "$bin" > "$TMPDIR/undefined-symbols.txt"
          if grep -qE '_libiconv(_open|_close)?$' "$TMPDIR/undefined-symbols.txt"; then
            echo "ERROR: hledger imports GNU-prefixed libiconv symbols; it may" >&2
            echo "  not be retargeted at /usr/lib/libiconv.2.dylib. Vendor it." >&2
            exit 1
          fi

          # The vendored libffi must not name the store (its trampolines path).
          if grep -q /nix/store "$fw/libffi.7.dylib"; then
            echo "ERROR: vendored libffi still names /nix/store:" >&2
            strings -a "$fw/libffi.7.dylib" | grep /nix/store >&2
            exit 1
          fi

          # install_name_tool broke every signature it touched, and arm64
          # macOS will not load an unsigned (or wrongly signed) Mach-O.
          # (sigtool's `codesign` signs only; it has no `--verify`. Check the
          # result with /usr/bin/codesign outside the sandbox.)
          for macho in "$bin" "$fw"/*; do
            codesign -f -s - "$macho"
          done

          # The guarantee: every load path resolves on a stock Mac with only
          # this directory beside it. System paths, or a vendored file that
          # exists. `for`, not a piped `while read`, so `exit 1` fails the build.
          for macho in "$bin" "$fw"/*; do
            for lib in $(otool -L "$macho" | awk 'NR > 1 { print $1 }'); do
              case "$lib" in
                /usr/lib/*|/System/Library/*) ;;
                @executable_path/../Frameworks/*)
                  if [ ! -e "$fw/''${lib#@executable_path/../Frameworks/}" ]; then
                    echo "ERROR: $macho links $lib, which was not vendored" >&2
                    exit 1
                  fi
                  ;;
                *)
                  echo "ERROR: $macho links a path a stock Mac lacks: $lib" >&2
                  exit 1
                  ;;
              esac
            done
          done
        '';

      # 6. Assemble Ledgeline.app in the STANDARD nix-darwin app layout:
      #    `$out/Applications/Ledgeline.app` (mirrors zmre/mbr-markdown-browser,
      #    which installs `$out/Applications/MBR.app`). `nix build .#macApp`
      #    therefore yields `result/Applications/Ledgeline.app` — the location
      #    home-manager / nix-darwin's `copyApplications` expects, and a plain
      #    drag-to-/Applications install. Info.plist gets the workspace version
      #    substituted in and is lint-clean (`plutil -lint`).
      #
      #    DE-NIXING (the `for lib` loop) — the bundle has to launch on a Mac
      #    with no /nix/store, and dyld refuses to start a binary whose load
      #    commands name paths that do not exist there. The lone non-system
      #    dylib in the link is libiconv, and it is PHANTOM: nixpkgs' darwin
      #    stdenv appends `-liconv` to every link, but this binary imports zero
      #    iconv symbols — asserted from `nm -u` in the loop below, not assumed,
      #    since that premise is what makes the rewrite legal. Retargeting it to
      #    /usr/lib/libiconv.2.dylib is therefore a correction, not a hack —
      #    and that path needs no file on macOS 11+, it resolves out of the
      #    dyld shared cache. The store path is read back OUT of the binary
      #    instead of interpolated from `${pkgs.libiconv}` so it survives every
      #    nixpkgs bump (the hash changes), and — the real point — so the `*)`
      #    branch can FAIL the build on any other store dylib. A future one may
      #    be a genuine dependency that no system path can stand in for;
      #    shipping it silently would yield a bundle that dies on a user's Mac,
      #    so it must be vendored into Contents/Frameworks with an @rpath
      #    install name, never blanket-rewritten. `install_name_tool`
      #    invalidates the linker's ad-hoc signature and arm64 macOS will not
      #    exec a Mach-O whose signature is broken, so re-signing is
      #    load-bearing rather than cosmetic. Ad-hoc signing is still NOT
      #    Developer ID signing + notarization: a publicly distributed build
      #    needs that separate work, and until it lands Gatekeeper will still
      #    complain about a downloaded copy.
      #
      #    A function of the app, because Ledgeline Invoicer.app
      #    (`invoicerMacApp`) is assembled, de-nixed and checked exactly the
      #    same way; only the names, the binary and the assets differ.
      mkMacApp = {
        # The derivation's name.
        drvName,
        # The bundle's name: `<appName>.app`.
        appName,
        # The executable's name (Info.plist's CFBundleExecutable) and the
        # package that provides it as `bin/<exe>`.
        exe,
        package,
        # `@version@` is substituted.
        infoPlist,
        icns,
        # Info.plist's CFBundleIconFile, plus `.icns`.
        icnsFile,
        assetsCar,
        # Ship hledger beside the binary in Contents/MacOS/ (step 5).
        # Ledgeline (imports) and Reporter (its blocks) run hledger; the
        # invoicer runs none.
        bundleHledger,
        # Helper apps nested at Contents/Library/LoginItems/, each a
        # derivation holding one signed `<name>.app` at its root (the
        # invoicer's `invoicerTimerApp`). Apple's place for login-item
        # helpers: Spotlight doesn't list them, and the parent launches them
        # by path. An app with none is assembled exactly as before.
        loginItems ? [],
      }: let
        hasLoginItems = loginItems != [];
      in
        pkgs.runCommand drvName {
          # A bare darwin `runCommand` has NONE of these: cctools supplies
          # install_name_tool + otool + nm, sigtool supplies codesign.
          # rcodesign seals a bundle that has nested apps (see the end).
          nativeBuildInputs =
            [pkgs.darwin.cctools pkgs.darwin.sigtool]
            ++ lib.optional hasLoginItems pkgs.rcodesign;
        } ''
          app="$out/Applications/${appName}.app"
          bin="$app/Contents/MacOS/${exe}"
          mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
          cp ${package}/bin/${exe} "$bin"
          chmod u+w "$bin"
          substitute ${infoPlist} "$app/Contents/Info.plist" \
            --subst-var-by version "${version}"
          cp ${icns} "$app/Contents/Resources/${icnsFile}"
          cp ${assetsCar} "$app/Contents/Resources/Assets.car"

          # The bundled hledger, as a SIBLING of our binary in Contents/MacOS/ —
          # which is precisely where `hledger::sibling_hledger` looks. Not
          # Contents/Resources: `codesign --deep` and notarization both expect
          # executable code under MacOS/, and Resources/ is for data.
          # Its non-system dylibs go to Contents/Frameworks/, where its
          # `@executable_path/../Frameworks/` load paths point.
          ${lib.optionalString bundleHledger ''
            mkdir -p "$app/Contents/Frameworks"
            cp ${bundledHledger}/MacOS/hledger "$app/Contents/MacOS/hledger"
            cp ${bundledHledger}/Frameworks/* "$app/Contents/Frameworks/"
            chmod u+w "$app/Contents/MacOS/hledger" "$app/Contents/Frameworks/"*
          ''}

          # `for`, NOT `otool | while read`: a piped while-loop body runs in a
          # SUBSHELL, so the `exit 1` below would kill only the subshell and the
          # build would go green with the offending dylib still linked.
          # `NR > 1` drops otool's header line — it is the binary's own path,
          # which is itself under /nix/store while the build runs.
          for lib in $(otool -L "$bin" | awk 'NR > 1 && index($1, "/nix/store") == 1 { print $1 }'); do
            case "$lib" in
              */libiconv*.dylib)
                # The retarget is sound ONLY because the link is phantom, and the
                # case pattern above matches a PATH, not that premise — so the
                # premise is asserted here instead of trusted. A future crate that
                # genuinely calls iconv lands in this same branch and would be
                # rewritten just as silently, and whether that breaks depends on
                # which libiconv nixpkgs happens to ship. Today's pin is APPLE's
                # libiconv-113, which exports the same unprefixed
                # `_iconv_open`/`_iconv_close`/`_iconv` as /usr/lib/libiconv.2.dylib,
                # so real imports would survive the swap by luck. GNU libiconv —
                # what `pkgs.libiconv` resolves to elsewhere, and what a nixpkgs
                # bump could put here — exports those entry points as
                # `_libiconv_open`/`_libiconv_close`/`_libiconv` instead. Send real
                # GNU-prefixed imports at Apple's dylib and nothing complains at
                # build time; dyld rejects the bundle for missing symbols at LAUNCH,
                # on a user's Mac. Nothing in this file would notice the flip, hence
                # the check. `nm` output goes to a FILE rather than a pipe into grep
                # so a missing or failing `nm` aborts (set -e) instead of making the
                # assertion vacuously pass — a pipe would also mask nm's status
                # under `set -o pipefail` + grep's early exit. The pattern is
                # CASE-SENSITIVE and anchored on the leading underscore: `grep -i
                # iconv` matches AppKit's `_NSImageNameIconViewTemplate` and would
                # fail every build. `(lib)?` is load-bearing — `_iconv` does not
                # occur as a substring of `_libiconv_open`. Deliberately NOT
                # anchored with `^`: cctools `nm -u` prints bare symbols, other
                # toolchains prefix them with whitespace and `U`.
                nm -u "$bin" > "$TMPDIR/undefined-symbols.txt"
                iconvSyms=$(grep -E '_(lib)?iconv' "$TMPDIR/undefined-symbols.txt" || true)
                if [ -n "$iconvSyms" ]; then
                  echo "ERROR: ${appName}.app imports real iconv symbols:" >&2
                  echo "$iconvSyms" | sed 's/^/         /' >&2
                  echo "  $lib may NOT be retargeted at /usr/lib/libiconv.2.dylib." >&2
                  echo "  That rewrite is only valid while NOTHING imports iconv." >&2
                  echo "  It is not an ABI-compatible substitution: if pkgs.libiconv" >&2
                  echo "  is (or bumps to) GNU libiconv, it exports _libiconv_open/" >&2
                  echo "  _libiconv_close/_libiconv while Apple's system dylib" >&2
                  echo "  exports the unprefixed _iconv_open/_iconv_close/_iconv." >&2
                  echo "  The build would still go green and the app would die in" >&2
                  echo "  dyld with missing symbols the first time a user opens it." >&2
                  echo "  Vendor the dylib into Contents/Frameworks with an @rpath" >&2
                  echo "  install name instead of retargeting it." >&2
                  exit 1
                fi
                install_name_tool -change "$lib" /usr/lib/libiconv.2.dylib "$bin"
                ;;
              *)
                echo "ERROR: ${appName}.app would ship a Nix-store dependency:" >&2
                echo "         $lib" >&2
                echo "  Only the phantom libiconv link may be retargeted at a" >&2
                echo "  system path. This one may be REAL, and a bundle carrying" >&2
                echo "  it cannot launch on a Mac without Nix. Vendor it into" >&2
                echo "  Contents/Frameworks with an @rpath install name, or drop" >&2
                echo "  the dependency." >&2
                exit 1
                ;;
            esac
          done

          # install_name_tool just broke the ad-hoc signature the linker gave it.
          codesign -f -s - "$bin"

          # The nested helpers, copied as their derivations sealed them. Never
          # modified here: a byte changed inside one breaks its signature.
          ${lib.optionalString hasLoginItems ''
            mkdir -p "$app/Contents/Library/LoginItems"
            ${lib.concatMapStrings (item: ''
                cp -R ${item}/*.app "$app/Contents/Library/LoginItems/"
              '')
              loginItems}
            # The store is read-only; the seal below writes beside them.
            chmod -R u+w "$app/Contents/Library"
          ''}

          # The guarantee, asserted rather than assumed. Covers every Mach-O in
          # Contents/MacOS/ and Contents/Frameworks/ (the bundled hledger and
          # its dylibs, where there are any): `bundledHledger` already made the
          # same assertion, but this is the check that speaks for the ARTIFACT
          # rather than for one of its inputs, so it keeps holding if the bundle
          # later grows another Mach-O.
          # The nested helpers' executables are covered too: each build checks
          # its own, and this is the artifact speaking for all of them.
          shopt -s nullglob
          for macho in "$app"/Contents/MacOS/* "$app"/Contents/Frameworks/* \
                       "$app"/Contents/Library/LoginItems/*.app/Contents/MacOS/*; do
            if otool -L "$macho" | tail -n +2 | grep -q /nix/store; then
              echo "ERROR: Nix store paths survived de-nixing in $macho:" >&2
              otool -L "$macho" >&2
              exit 1
            fi
          done

          # A bundle with nested apps is SEALED, ad-hoc, inside-out: each helper
          # arrived signed by its own derivation, and the parent is signed last
          # with `--exclude '**'` (codesign without `--deep`), so the helper
          # keeps its own signature and the parent's seal records it. sigtool's
          # `codesign` (above) signs a Mach-O only: it binds no Info.plist and
          # seals no resources, so `codesign --verify --strict` refuses such a
          # bundle ("code has no resources but signature indicates they must
          # be present"), and the nested app is no part of the parent's
          # signature. rcodesign does what Apple's codesign does, purely.
          # Apps without nested code keep the Mach-O signature they always had.
          ${lib.optionalString hasLoginItems ''
            rcodesign sign --exclude '**' "$app"
          ''}
        '';

      macApp = mkMacApp {
        drvName = "ledgeline-app";
        appName = "Ledgeline";
        exe = "ledgeline";
        package = ledgelineWithSpa;
        infoPlist = ./assets/Info.plist.in;
        icns = ledgelineIcns;
        icnsFile = "ledgeline.icns";
        assetsCar = ./assets/Assets.car;
        bundleHledger = true;
      };

      # --- Ledgeline Timer: the invoicer's menu bar timer (macOS) ------------
      # A separate app, Swift and AppKit with no web view, nested in Ledgeline
      # Invoicer.app at Contents/Library/LoginItems/Ledgeline Timer.app with
      # its own bundle id (`com.zmre.ledgeline.invoicer.timer`, LSUIElement).
      # The logic is Rust: the `TimerCore` object of `invoicer-ffi`'s `timer`
      # feature, linked as a staticlib. apple/timer/build.sh compiles the Swift
      # (it is also what `just timer` runs); these two derivations feed it.

      # 1. The Rust half: libinvoicer_ffi.a with ONLY the `timer` feature (no
      #    web server, MBR or invoices: `--no-default-features` drops the iOS
      #    app's surface), and the UniFFI Swift bindings generated from that
      #    very library, in `$out/swift`.
      #
      #    Generated here rather than committed as apple/ios/Generated is.
      #    The iOS bindings are committed because an Xcode project compiles
      #    them, outside any script, so they must be in the tree; the Timer has
      #    no Xcode project, and both of its builds (this one and `just timer`)
      #    build the library immediately before compiling the Swift. A stale
      #    committed copy would still compile and then stop the app at its
      #    first call (UniFFI's checksum check); generated bindings cannot
      #    drift. And the `timer` build writes an `invoicer_ffi.swift` of
      #    its own, unlike the iOS one of the same name: a second committed
      #    file would invite copying the wrong one.
      #
      #    The generator is invoicer-ffi's own `uniffi-bindgen` (its `bindgen`
      #    feature). Building that bin rebuilds the crate's lib with the extra
      #    feature, which is why the generator reads the copy already installed
      #    in `$out/lib`. `--metadata-no-deps`: `cargo metadata` without
      #    resolving dependencies (no network here); `--no-format`: the same
      #    bytes whether or not swiftformat happens to be on PATH.
      #
      #    Chained on the invoicer's release layer, which already holds most of
      #    what `invoicer-core` needs.
      invoicerTimerFfi = craneLib.buildPackage (commonArgs
        // {
          pname = "invoicer-timer-ffi";
          cargoArtifacts = cargoArtifactsInvoicer;
          cargoExtraArgs = "--locked -p invoicer-ffi --no-default-features --features timer --lib";
          doCheck = false;
          postInstall = ''
            test -f "$out/lib/libinvoicer_ffi.a"

            # crane vendors every crate as a symlink into the store, and
            # uniffi_bindgen's askama templates find its `askama.toml` by a
            # relative path worked out through that symlink but followed
            # from its target: "couldn't read .../askama.toml". The
            # generator is built from an overlay of the vendor directory in
            # which uniffi_bindgen alone is a real folder, under the build
            # folder's real path (no symlink anywhere above it).
            for dir in $(sed -n 's/^directory = "\(.*\)"$/\1/p' "$CARGO_HOME/config.toml"); do
              for crate in "$dir"/uniffi_bindgen-*; do
                [ -e "$crate" ] || continue
                overlay="$(realpath "$TMPDIR")/vendor-$(basename "$dir")"
                mkdir -p "$overlay"
                for entry in $(ls -A "$dir"); do
                  ln -s "$dir/$entry" "$overlay/$entry"
                done
                name="$(basename "$crate")"
                rm "$overlay/$name"
                cp -R "$(realpath "$crate")" "$overlay/$name"
                chmod -R u+w "$overlay/$name"
                substituteInPlace "$CARGO_HOME/config.toml" \
                  --replace-fail "directory = \"$dir\"" "directory = \"$overlay\""
              done
            done

            cargoWithProfile run --locked -p invoicer-ffi --no-default-features --features timer,bindgen \
              --bin uniffi-bindgen -- generate "$out/lib/libinvoicer_ffi.a" \
              --language swift --no-format --metadata-no-deps --out-dir "$out/swift"
            for file in invoicer_ffi.swift invoicer_ffiFFI.h invoicer_ffiFFI.modulemap; do
              test -f "$out/swift/$file" || { echo "ERROR: uniffi-bindgen wrote no $file" >&2; exit 1; }
            done
          '';
        });

      # 2. The app, compiled by nixpkgs' swiftc against the SDK it ships with
      #    (`apple-sdk_27`: swift 6.4 propagates exactly that one), for macOS
      #    14 on Apple Silicon. build.sh sets every SDK variable itself, so the
      #    linker's cc-wrapper cannot fall back to its own SDK 14.4 and record
      #    that in LC_BUILD_VERSION; it fails the build if it did, and if the
      #    binary names any /nix/store path. A `runCommand`, so no fixup phase
      #    strips the binary after signing or points its rpath at nixpkgs'
      #    Swift runtime instead of /usr/lib/swift.
      #
      #    Signed ad-hoc and SEALED (Info.plist bound, resources sealed), with
      #    the hardened runtime: macOS knows a login item by its bundle's
      #    signature. sigtool can't seal a bundle; rcodesign can, purely.
      #    The Invoicer's icon, so Login Items and macOS's "background item
      #    added" notice show it beside "Ledgeline Timer".
      invoicerTimerSrc = lib.fileset.toSource {
        root = ./apple/timer;
        fileset = lib.fileset.unions [
          ./apple/timer/build.sh
          ./apple/timer/Info.plist.in
          ./apple/timer/Sources
        ];
      };
      invoicerTimerApp =
        pkgs.runCommand "ledgeline-timer-app-${version}" {
          nativeBuildInputs = [pkgs.swift pkgs.darwin.cctools pkgs.rcodesign];
          TIMER_SDK = pkgs.apple-sdk_27;
        } ''
          bash ${invoicerTimerSrc}/build.sh \
            --out "$TMPDIR/timer" --ffi ${invoicerTimerFfi} --version ${version} \
            --icns ${invoicerIcns} --assets-car ${./assets/invoicer/Assets.car}
          mkdir -p "$out"
          cp -R "$TMPDIR/timer/Ledgeline Timer.app" "$out/"
          rcodesign sign --code-signature-flags runtime "$out/Ledgeline Timer.app"
        '';

      # `Ledgeline Invoicer.app` (invoicer ARCHITECTURE §6.1, bundle id
      # `com.zmre.ledgeline.invoicer`), Apple Silicon only in releases.
      # No bundled hledger: the invoicer runs none, so it would only add
      # ~150 MiB to the DMG. Ledgeline Timer.app rides inside it (above).
      mkInvoicerMacApp = loginItems:
        mkMacApp {
          drvName = "ledgeline-invoicer-app";
          appName = "Ledgeline Invoicer";
          exe = "ledgeline-invoicer";
          package = invoicerWithSpa;
          infoPlist = ./assets/invoicer/Info.plist.in;
          icns = invoicerIcns;
          icnsFile = "ledgeline-invoicer.icns";
          assetsCar = ./assets/invoicer/Assets.car;
          bundleHledger = false;
          inherit loginItems;
        };
      invoicerMacApp = mkInvoicerMacApp [invoicerTimerApp];
      # The same bundle without the Timer, for CI's `macos` job: the Timer
      # (its own Rust staticlib plus a Swift compile, ~10 minutes on a
      # runner) is built by the release and by `just pre-push` on a Mac, not
      # on every PR. Everything else in the bundle is checked the same way.
      invoicerMacAppNoTimer = mkInvoicerMacApp [];

      # `Ledgeline Reporter.app` (bundle
      # id `com.zmre.ledgeline.reporter`, also `APP.bundle_id` in
      # reporter/crates/ledgeline-reporter/src/app/mod.rs), Apple Silicon
      # only, as the others. It BUNDLES hledger as Ledgeline does: every
      # hledger block runs it, and a Finder-launched app has no shell PATH,
      # so `sibling_hledger` finding this copy is what makes a downloaded
      # Reporter work (the desktop bundles hledger until the native
      # switch-over). The same ~150 MiB as Ledgeline's DMG.
      reporterMacApp = mkMacApp {
        drvName = "ledgeline-reporter-app";
        appName = "Ledgeline Reporter";
        exe = "ledgeline-reporter";
        package = reporterWithSpa;
        infoPlist = ./assets/reporter/Info.plist.in;
        icns = reporterIcns;
        icnsFile = "ledgeline-reporter.icns";
        assetsCar = ./assets/reporter/Assets.car;
        bundleHledger = true;
      };

      # 7. Combined darwin install: the `Applications/Ledgeline.app` bundle PLUS
      #    a `bin/ledgeline` that is a SYMLINK INTO the bundle
      #    (`Contents/MacOS/ledgeline`) rather than a second, standalone copy of
      #    the binary. Launching the CLI symlink resolves (via `realpath`) to a
      #    path inside `Ledgeline.app/Contents/MacOS/`, so macOS locates the
      #    bundle's Info.plist + icon and shows the real app icon in the Dock
      #    even when the binary is started from a terminal. Both entry points are
      #    thus the one real-SPA binary embedded in the bundle. A bare `nix build`
      #    (or a profile / home-manager install) still puts BOTH on the system —
      #    the CLI on PATH via `bin/`, and the app where nix-darwin /
      #    home-manager's app linking picks it up via `Applications/`. The
      #    `bin/ledgeline` link is relative so it keeps resolving into the bundle
      #    within whatever prefix the output is installed under.
      #
      #    It installs Ledgeline Invoicer.app and Ledgeline Reporter.app
      #    beside Ledgeline.app, each with its own `bin/` link, as `linuxDist`
      #    does on Linux: one `nix profile install` gives all three apps.
      #    Reporter's link resolves into its bundle,
      #    so `ledgeline-reporter` run from a terminal finds the bundled
      #    hledger beside it too.
      #
      #    `macDistNoTimer` is the same install with `invoicerMacAppNoTimer`,
      #    what CI's `macos` job builds and pushes (see that attr).
      mkMacDist = invoicerApp:
        pkgs.symlinkJoin {
          name = "ledgeline-${version}";
          paths = [macApp invoicerApp reporterMacApp repoJournal appleEmailImport fetcher];
          postBuild = ''
            mkdir -p "$out/bin"
            ln -s ../Applications/Ledgeline.app/Contents/MacOS/ledgeline "$out/bin/ledgeline"
            ln -s "../Applications/Ledgeline Invoicer.app/Contents/MacOS/ledgeline-invoicer" "$out/bin/ledgeline-invoicer"
            ln -s "../Applications/Ledgeline Reporter.app/Contents/MacOS/ledgeline-reporter" "$out/bin/ledgeline-reporter"
          '';
          meta = ledgeline.meta;
        };
      macDist = mkMacDist invoicerMacApp;
      macDistNoTimer = mkMacDist invoicerMacAppNoTimer;

      # --- Linux desktop entry + MIME type -----------------------------------
      # Without an XDG desktop entry a launcher has only the bare binary to go
      # on, cannot tell a GUI program from a command-line one, and runs it
      # through a terminal — which is where the "two windows when launched from
      # a launcher" report comes from. `Terminal=false` is the line that fixes
      # it. Nothing here is a code change; Linux has no console-subsystem flag.
      #
      # `MimeType` only does something if some type actually maps to a journal
      # file, and shared-mime-info ships none, so we declare one. Installed to
      # share/mime/packages/, which is where `update-desktop-database` /
      # `update-mime-database` pick it up when the package lands in a profile.
      # `sub-class-of text/plain` keeps journals opening in a text editor for
      # everyone who has not chosen Ledgeline.
      ledgelineMimeXml = pkgs.writeText "ledgeline-mime.xml" ''
        <?xml version="1.0" encoding="UTF-8"?>
        <mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
          <mime-type type="text/x-hledger-journal">
            <comment>hledger journal</comment>
            <sub-class-of type="text/plain"/>
            <glob pattern="*.journal"/>
            <glob pattern="*.hledger"/>
            <glob pattern="*.ledger"/>
          </mime-type>
        </mime-info>
      '';

      # `@out@` becomes the store path in `linuxDist`: an absolute Exec works
      # whether or not the install put `bin/` on $PATH.
      #
      # `StartupWMClass` is what Hyprland/sway/GNOME match a window back to its
      # launcher with. tao sets the app_id to the binary name; MEASURED with
      # `hyprctl clients -j`, which reports `"class": "ledgeline"`.
      #
      # NO `Path=` here, deliberately. mbr needs one because its path argument
      # defaults to the working directory and a launcher's cwd is arbitrary.
      # Ledgeline's `journal` argument is optional and `resolve_journal` falls
      # back to $LEDGELINE_FIXTURE → the most-recently-opened journal that
      # still exists → a relative dev fixture, so a bare launch reopens the
      # user's last journal regardless of cwd and no `Path=` would improve the
      # final fallback anyway.
      #
      # Exactly ONE main category (`Office`); `Finance` is an additional
      # category. Two main categories would list the app twice in menus.
      ledgelineDesktopItem = pkgs.writeText "ledgeline.desktop.in" ''
        [Desktop Entry]
        Type=Application
        Version=1.0
        Name=Ledgeline
        GenericName=Accounting
        Comment=Local hledger GUI — reports, journal editing and CSV imports
        Exec=@out@/bin/ledgeline %f
        Icon=ledgeline
        Terminal=false
        StartupWMClass=ledgeline
        Categories=Office;Finance;
        MimeType=text/x-hledger-journal;
        Keywords=hledger;ledger;accounting;journal;finance;bookkeeping;
      '';

      # The invoicer's entry, the same way. `StartupWMClass` is the binary's
      # name, which tao makes the app_id, as it does Ledgeline's. No
      # `MimeType`: journals open in Ledgeline, and claiming them here would
      # list a second app for them (the macOS bundle claims none either); a
      # launcher still passes a file on the command line through `%f`.
      invoicerDesktopItem = pkgs.writeText "ledgeline-invoicer.desktop.in" ''
        [Desktop Entry]
        Type=Application
        Version=1.0
        Name=Ledgeline Invoicer
        GenericName=Invoicing
        Comment=Plain-text invoices linked into hledger books
        Exec=@out@/bin/ledgeline-invoicer %f
        Icon=ledgeline-invoicer
        Terminal=false
        StartupWMClass=ledgeline-invoicer
        Categories=Office;Finance;
        Keywords=hledger;invoice;invoicing;billing;accounting;receivables;
      '';

      # Reporter's entry, the same way. No
      # `MimeType` either: journals open in Ledgeline, and a report is a
      # Markdown file that belongs to the user's editor; a launcher still
      # passes a folder or file on the command line through `%f`.
      reporterDesktopItem = pkgs.writeText "ledgeline-reporter.desktop.in" ''
        [Desktop Entry]
        Type=Application
        Version=1.0
        Name=Ledgeline Reporter
        GenericName=Reports
        Comment=Reports and trackers over hledger journals
        Exec=@out@/bin/ledgeline-reporter %f
        Icon=ledgeline-reporter
        Terminal=false
        StartupWMClass=ledgeline-reporter
        Categories=Office;Finance;
        Keywords=hledger;reports;charts;dashboard;tracker;habits;accounting;
      '';

      # --- Linux desktop install (`.#linuxDist`, and `default` on Linux) ------
      # The runnable Linux artefact, and the counterpart of `macDist`: it wraps
      # `ledgelineWithSpa` — the binary with the REAL SvelteKit UI embedded —
      # with the EGL/GBM search-path suffixes documented above, so the WebKit
      # web process finds a loadable vendor ICD and stops aborting on a
      # non-NixOS host.
      #
      # `ledgelineWithSpa`, NOT `ledgeline`: `.#ledgeline` embeds the CI
      # PLACEHOLDER SPA (web/build is absent in the crane sandbox), so a
      # `nix run` off it opened a window reading "Ledgeline SPA not built".
      # That was fine while the real-SPA path was darwin-only, and stopped
      # being fine once this became the Linux install path.
      #
      # This is deliberately a SEPARATE output rather than a `postInstall` on
      # `ledgeline`. `ledgeline` is what `checks` and CI build and what a
      # release artefact should ship: keeping it bare keeps ~1 GiB of Mesa AND
      # the whole bun/SPA build out of the CI closure, while everyone who
      # installs the app gets the wrapper. `nix run .` and `nix profile
      # install` both resolve here.
      #
      # runCommand, not symlinkJoin: the wrapper must REPLACE `bin/ledgeline`,
      # and a symlinkJoin of the unwrapped package would collide with it.
      #
      # It installs Ledgeline Invoicer beside Ledgeline:
      # `bin/ledgeline-invoicer` (from `invoicerWithSpa`, wrapped the same
      # way: the same WebKitGTK, the same EGL abort), its hicolor icons and
      # its desktop entry. One package, so `nix profile install` gives both
      # apps; `default` and `nix run .` stay Ledgeline.
      #
      # And Ledgeline Reporter, the same way. Reporter needs hledger at run time and, unlike
      # Ledgeline, reads no baked path, and a store binary has no sibling
      # hledger; so its wrapper also sets a DEFAULT $LEDGELINE_HLEDGER (this
      # flake's hledger 2, already in this closure through Ledgeline's
      # baked path). `--set-default`: a user's own value still wins.
      wrapWithMesaAnd = extra: binary: wrapper: ''
        makeBinaryWrapper ${binary} "${wrapper}" \
          --set-default __EGL_VENDOR_LIBRARY_DIRS "${glvndVendorDefaults}" \
          --suffix      __EGL_VENDOR_LIBRARY_DIRS : "${mesaEglVendorDir}" \
          --suffix      LIBGL_DRIVERS_PATH        : "${mesaDriDir}" \
          --set-default GBM_BACKENDS_PATH         "${gbmBackendsDefault}" \
          --suffix      GBM_BACKENDS_PATH         : "${mesaGbmDir}" ${extra}
      '';
      wrapWithMesa = wrapWithMesaAnd "";
      # The 1024² sources are downsized into each hicolor slot rather than
      # dropped into one claiming a size they are not; 48x48 is the slot
      # menus actually require. ≤48px uses the small variant, as the icns
      # does (`iconSourceFor`).
      hicolorIcons = icon: name:
        lib.concatMapStringsSep "\n" (s: let
          dir = "$out/share/icons/hicolor/${toString s}x${toString s}/apps";
        in ''
          mkdir -p "${dir}"
          ${resizeIcon icon s "${dir}/${name}.png"}
        '') [32 48 64 128 256 512];
      linuxDist =
        pkgs.runCommand "ledgeline-${version}"
        {
          nativeBuildInputs = [
            pkgs.makeBinaryWrapper
            pkgs.imagemagick
            pkgs.desktop-file-utils
          ];
          meta = ledgeline.meta;
        } ''
          mkdir -p "$out/bin"
          ${wrapWithMesa "${ledgelineWithSpa}/bin/ledgeline" "$out/bin/ledgeline"}
          ${wrapWithMesa "${invoicerWithSpa}/bin/ledgeline-invoicer" "$out/bin/ledgeline-invoicer"}
          ${wrapWithMesaAnd "--set-default LEDGELINE_HLEDGER ${hledger2}/bin/hledger" "${reporterWithSpa}/bin/ledgeline-reporter" "$out/bin/ledgeline-reporter"}
          ln -s ${repoJournal}/bin/ledgeline-repo-journal "$out/bin/ledgeline-repo-journal"
          ln -s ${appleEmailImport}/bin/ledgeline-apple-email-import "$out/bin/ledgeline-apple-email-import"
          ln -s ${fetcher}/bin/ledgeline-fetcher "$out/bin/ledgeline-fetcher"

          ${hicolorIcons ledgelineIcon "ledgeline"}
          ${hicolorIcons invoicerIcon "ledgeline-invoicer"}
          ${hicolorIcons reporterIcon "ledgeline-reporter"}

          mkdir -p "$out/share/mime/packages"
          cp ${ledgelineMimeXml} "$out/share/mime/packages/ledgeline.xml"

          mkdir -p "$out/share/applications"
          substitute ${ledgelineDesktopItem} "$out/share/applications/ledgeline.desktop" \
            --subst-var out
          substitute ${invoicerDesktopItem} "$out/share/applications/ledgeline-invoicer.desktop" \
            --subst-var out
          substitute ${reporterDesktopItem} "$out/share/applications/ledgeline-reporter.desktop" \
            --subst-var out

          # Catches a bad Categories= list, a missing trailing semicolon and the
          # rest of the entry's sharp edges at BUILD time rather than as an app
          # that silently never appears in a menu.
          desktop-file-validate "$out/share/applications/ledgeline.desktop"
          desktop-file-validate "$out/share/applications/ledgeline-invoicer.desktop"
          desktop-file-validate "$out/share/applications/ledgeline-reporter.desktop"
        '';
      # --- Push gate: formatters + `just pre-push` ----------------------------
      # Both formatters CI cares about, then what CI gates on except the
      # Invoicer's browser tests (`just pre-push`), run before a push leaves the
      # machine. Entering `nix develop` installs the hook into
      # `.git/hooks/pre-push`; there is nothing to run by hand.
      #
      # PRE-PUSH, NOT PRE-COMMIT, deliberately. A pre-commit hook fires on every
      # WIP and fixup commit, where half-formatted code is normal and being
      # blocked is just friction — and friction is what teaches people to reach
      # for `--no-verify`, which disables the hook for the one case it exists to
      # catch. Pushing is the moment the code stops being private, and it is
      # also the last moment before CI spends 20 minutes telling you the same
      # thing.
      #
      # What this catches, concretely: renaming `ledgeline-server` to
      # `ledgeline` reordered `use` statements (rustfmt sorts them, and
      # `ledgeline` sorts before `ledgeline_core` where `ledgeline_server`
      # sorted after). `cargo check` and `cargo test` both pass on mis-sorted
      # imports, so it reached CI and failed there instead.
      gitHooks = git-hooks.lib.${system}.run {
        src = ./.;
        # Every hook below, at push time. Setting it here rather than per-hook
        # means a hook added later cannot silently default back to pre-commit.
        default_stages = ["pre-push"];
        hooks = {
          # NOT the built-in `rustfmt` hook: it runs `cargo fmt` from nixpkgs'
          # cargo, and this repo pins its toolchain in rust-toolchain.toml. Two
          # rustfmt versions disagree about enough to fail a push over a file
          # CI is perfectly happy with, which is the worst possible failure for
          # a hook -- it trains people to bypass it.
          #
          # `--all` because this is a VIRTUAL workspace (no root bin or lib).
          # Bare `cargo fmt` happens to walk the members correctly on the
          # current toolchain, but it has not always, and `--all` is what
          # crane's `cargoFmt` -- the `.#fmt` derivation CI builds -- passes.
          # Matching CI exactly is the whole point.
          rustfmt-workspace = {
            enable = true;
            name = "rustfmt (workspace)";
            entry = "${rustToolchain}/bin/cargo fmt --all -- --check";
            files = "\\.rs$";
            # One workspace-wide invocation, not one per changed file: rustfmt
            # resolves modules through Cargo, so handing it a bare path is both
            # slower and subtly different from what CI does.
            pass_filenames = false;
          };
          # flake.nix is the only .nix file today, but it is also the file most
          # likely to be edited by someone who is not set up for Nix. Nothing in
          # CI checks Nix formatting, so this hook is the only thing that does.
          alejandra.enable = true;
          # What else CI gates on: audits, the spaNodeModules pin check, clippy,
          # lint, svelte-check, both vitest passes, cargo test and Ledgeline's
          # Playwright suite. Not the Invoicer's or Reporter's (see `pre-push`
          # in the justfile).
          # Minutes, not seconds — it used to be a command to remember instead,
          # and the failures it catches kept reaching CI anyway. `git push
          # --no-verify` is the escape hatch.
          #
          # Runs against the WORKING TREE: pre-push hooks get no stash, so
          # uncommitted edits are tested too. Commit or stash them first if
          # that matters.
          just-pre-push = {
            enable = true;
            name = "just pre-push (audits, lint, tests, Ledgeline e2e)";
            entry = "${pkgs.writeShellScript "ledgeline-just-pre-push" ''
              # git exports GIT_DIR, GIT_INDEX_FILE and friends to hooks. Left
              # in place, every `git` the test suites run in a temp repo acts
              # on THIS repository instead: on 2026-10-06 that rewrote the
              # shared .bare/config (identity, signing, hooksPath) and
              # committed over the branch. The suites now guard themselves too;
              # this keeps anything else `just pre-push` runs from depending on it.
              unset $(git rev-parse --local-env-vars)

              # A push from outside the dev shell (a GUI git client, a plain
              # terminal) has no cargo, bun, hledger or Playwright browsers on
              # PATH, so enter it first.
              if [ -n "''${IN_NIX_SHELL:-}" ]; then
                exec ${pkgs.just}/bin/just pre-push
              fi
              exec nix develop --command ${pkgs.just}/bin/just pre-push
            ''}";
            pass_filenames = false;
            # Not gated on which files changed: an advisory or a stale pin can
            # fail it with no relevant file touched at all.
            always_run = true;
            require_serial = true;
          };
        };
      };
    in {
      # Buildable outputs. `nix build .#ledgeline` proves the GUI deps resolve
      # (webkitgtk on Linux, system WebKit on macOS); the checks reuse the
      # cached dependency layer.
      packages =
        {
          inherit ledgeline clippy fmt tests;
          # The crane dependency layer, exposed so CI can push exactly this
          # path to Cachix (`nix build .#cargoArtifacts`) instead of letting
          # the cachix daemon upload everything a job builds. It is the
          # expensive, rarely-changing part of every cold build — see
          # docs/development/building.md → "What CI pushes".
          # `cargoArtifactsCi` is the same for the `ci` profile the checks use;
          # `cargoArtifactsInvoicer` is the invoicer's release-profile layer,
          # chained on `cargoArtifacts`.
          # `cargoArtifactsReporter` is Reporter's, chained on the invoicer's.
          inherit cargoArtifacts cargoArtifactsCi cargoArtifactsInvoicer cargoArtifactsReporter;
          # hledger 2 built from source: the one the baked
          # path, the nix tests and the dev shell use. CI pushes it to cachix.
          inherit hledger2;
          # The repo-activity CLI alone; the default installs carry it too.
          ledgeline-repo-journal = repoJournal;
          # The Apple receipt importer alone; the default installs carry it too.
          ledgeline-apple-email-import = appleEmailImport;
          # The REST-to-CSV CLI alone; the default installs carry it too.
          ledgeline-fetcher = fetcher;
          default = ledgeline;
        }
        # Linux-only: the wrapped desktop install, plus the SPA-in-Nix pieces it
        # is built from. `default` is OVERRIDDEN to it so `nix build` /
        # `nix profile install` give a `bin/ledgeline` that (a) embeds the REAL
        # SvelteKit UI and (b) has a WebKit web process that can actually create
        # an EGL display off NixOS. `.#ledgeline` stays the bare,
        # placeholder-SPA binary on every system (CI + releases).
        #
        # Both platform blocks need `hasRealSpa`: on a system with no pinned
        # `spaNodeModules` hash (aarch64-linux) they are absent and `default`
        # stays the bare `ledgeline`, which evaluates and builds anywhere.
        // lib.optionalAttrs (pkgs.stdenv.hostPlatform.isLinux && hasRealSpa) {
          inherit linuxDist spaNodeModules spaBuild ledgelineWithSpa;
          inherit invoicerSpaBuild invoicerWithSpa;
          # Reporter's pieces (linuxDist installs it).
          inherit reporterSpaBuild reporterWithSpa reporterForE2e;
          default = linuxDist;
        }
        # macOS-only: the app bundle, the combined `macDist` install, and the
        # SPA-in-Nix pieces they are assembled from. Guarded so `nix flake check`
        # / builds on Linux never force the platform-specific (aarch64-darwin) SPA
        # node_modules FOD. On darwin `default` is OVERRIDDEN to `macDist` —
        # `result/bin/{ledgeline,ledgeline-invoicer,ledgeline-reporter}` (CLIs,
        # real SPAs) + `result/Applications/{Ledgeline.app,Ledgeline
        # Invoicer.app,Ledgeline Reporter.app}` — so a bare `nix build` (or a
        # profile install) puts all three binaries on PATH and all three apps
        # where nix-darwin / home-manager pick them up. `.#macApp` is
        # the Ledgeline bundle alone. On Linux `default` is `linuxDist` (above).
        # `.#ledgeline` remains the bare binary on every system (CI).
        // lib.optionalAttrs (pkgs.stdenv.hostPlatform.isDarwin && hasRealSpa) {
          inherit macApp macDist spaNodeModules spaBuild ledgelineWithSpa ledgelineIcns bundledHledger;
          # Ledgeline Invoicer.app (`result/Applications/Ledgeline Invoicer.app`)
          # and what it is assembled from. `macDist`/`default` installs it.
          inherit invoicerMacApp invoicerWithSpa invoicerSpaBuild invoicerIcns;
          # Both without Ledgeline Timer.app: what CI's `macos` job builds.
          inherit invoicerMacAppNoTimer macDistNoTimer;
          # Ledgeline Reporter.app
          # (`result/Applications/Ledgeline Reporter.app`), likewise.
          inherit reporterMacApp reporterWithSpa reporterForE2e reporterSpaBuild reporterIcns;
          default = macDist;
        }
        # Ledgeline Timer.app alone (`result/Ledgeline Timer.app`) and its Rust
        # half; `invoicerMacApp` nests the app. No SPA, so no `hasRealSpa`.
        // lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin {
          inherit invoicerTimerFfi invoicerTimerApp;
        };

      # `nix flake check` runs all of these; CI invokes them individually
      # (`nix build .#{fmt,clippy,tests}`; `ledgeline` is flake-check only) — the
      # bare attr resolves to the current system automatically. `tests` also
      # covers both shells' CSP against the real SPAs wherever `hasRealSpa`.
      checks = {
        inherit ledgeline clippy fmt tests;
      };

      # `nix run .` → the REAL app on BOTH platforms, so
      # `nix run github:zmre/ledgeline -- ~/finance/2026.journal` opens the real
      # GUI on that journal anywhere. darwin runs `ledgelineWithSpa` directly;
      # Linux runs `linuxDist`, which wraps that same real-SPA binary with the
      # EGL/GBM suffixes — an unwrapped `nix run` aborts in the WebKit web
      # process on any host without /run/opengl-driver.
      #
      # Linux used to run the PLACEHOLDER-SPA `ledgeline` here, because the
      # `spaNodeModules` FOD hash was pinned for aarch64-darwin only. It is now
      # keyed by system (see `spaNodeModulesHashes`), so both platforms get the
      # actual SvelteKit UI.
      #
      # `name` is passed EXPLICITLY and is load-bearing. `mkApp` defaults it to
      # `drv.pname or drv.name`, and only the crane outputs carry a `pname` —
      # `linuxDist` is a `runCommand`, which has just `name =
      # "ledgeline-${version}"`. Leaving it to infer therefore pointed
      # `nix run` at `bin/ledgeline-0.1.0`, a path that does not exist, and it
      # failed for everyone on Linux while `nix build` / `nix profile install`
      # stayed fine. Nothing in `nix flake check` builds an app's program path,
      # so this is not caught by the gate; say the name out loud instead.
      #
      # With no pinned SPA hash (aarch64-linux) this falls back to the bare,
      # placeholder-SPA `ledgeline`, as `packages.default` does: a working
      # `nix run -- --server …` and an evaluable flake, rather than an error.
      # `nix run .#ledgeline-repo-journal -- sync --file git.journal`.
      apps.ledgeline-repo-journal = flake-utils.lib.mkApp {
        drv = repoJournal;
        name = "ledgeline-repo-journal";
      };

      # `nix run .#ledgeline-apple-email-import -- fetch --account proton -o apple.csv`.
      apps.ledgeline-apple-email-import = flake-utils.lib.mkApp {
        drv = appleEmailImport;
        name = "ledgeline-apple-email-import";
      };

      apps.default = flake-utils.lib.mkApp {
        drv =
          if !hasRealSpa
          then ledgeline
          else if pkgs.stdenv.hostPlatform.isDarwin
          then ledgelineWithSpa
          else linuxDist;
        name = "ledgeline";
      };

      # Dev shell — preserved from the pre-crane flake. Every tool the team and
      # the SPA tests depend on stays available; only crane's inputs are new.
      devShells.default = pkgs.mkShell {
        nativeBuildInputs =
          (with pkgs; [
            rustToolchainDev # Rust engine: crates/ledgeline-{core,server,ffi} (+ iOS std on Darwin)
            cargo-audit # RUSTSEC advisory scan of Cargo.lock (SEC-14; see the `audit` CI job)
            pkg-config # locates the Linux GUI libs below (no-op on macOS)
            nodejs_24 # runtime for vite/svelte tooling
            bun # package manager + script runner
            just # task runner (see justfile)
            playwright-driver.browsers # browsers for playwright e2e (version must match web/package.json @playwright/test — asserted in shellHook)
            poppler-utils # pdftotext: the invoicer e2e reads the text of an exported PDF
            alejandra # Nix formatter — also what the pre-push hook runs, so it
            # is here for `alejandra .` by hand too
          ])
          # `pre-commit` itself plus every tool the hooks invoke. Without this
          # the installed hook exists but cannot run.
          ++ gitHooks.enabledPackages
          # `hledger` is 2.0, built here: golden fixture
          # generation, journal validation, differential oracle. nixpkgs' 1.52
          # stays as `hledger1` for the dual-version checks
          # (`just hledger-checks hledger1`), and `hledger2` names 2.0
          # explicitly for scripts that compare the two.
          ++ [hledger2 hledgerDevAliases]
          # hledger-web (1.52, nixpkgs): JSON API server for local dev + e2e +
          # wire-parity oracle. Only its binary: the package propagates
          # nixpkgs' hledger 1.52, which would shadow 2.0 as `hledger`.
          ++ [hledgerWebOnly];

        # Desktop GUI (wry/tao) native deps — the SAME list the package builds
        # against, rather than a hand-maintained subset. The subset that used
        # to be here was missing `xdotool`, so `cargo build` in this shell died
        # at link time with `unable to find library -lxdo` (tao links libxdo)
        # and the GUI could only ever be built through `nix build`. Sharing the
        # one list is what stops the two drifting apart again.
        # macOS uses the system WKWebView, so this is empty there.
        inherit buildInputs;

        shellHook = ''
          # Writes .git/hooks/pre-push (and the pre-commit config it reads).
          # Idempotent, and it warns rather than fails outside a git checkout.
          ${gitHooks.shellHook}

          export LEDGELINE_FIXTURE="$PWD/fixtures/sample.journal"
          # Shadow mode: a debug build of Reporter also runs each block its
          # native engine computes on hledger, and prints any difference to
          # stderr (docs/development/oracle.md). Release builds ignore it.
          export LEDGELINE_REPORTER_SHADOW=1
          export PLAYWRIGHT_BROWSERS_PATH=${pkgs.playwright-driver.browsers}
          export PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true
          ${lib.optionalString pkgs.stdenv.hostPlatform.isDarwin ''
            # Link with LLVM's lld, not Apple's ld64. Apple's table for
            # unwinding a panic points into __eh_frame with 24 bits, so it
            # reaches 16 MiB, and our debug builds are past that (21 MiB for
            # `ledgeline`). ld64 cuts the longer offsets short without a word,
            # and a panic in one of those functions, caught or not, can then
            # crash with SIGSEGV. lld writes 0, which has the unwinder search.
            # Release builds are far below the limit and keep ld64.
            export CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS="-C link-arg=-fuse-ld=${pkgs.lld}/bin/ld64.lld"
          ''}
          ${lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
            # `cargo run` in this shell links the SAME Nix WebKitGTK as the
            # packaged binary and hits the same EGL abort, so the dev shell needs
            # the same last-resort Mesa vendor that `linuxDist` wraps in. The
            # `''${VAR:-…}` / `''${VAR:+…}` forms reproduce the wrapper's
            # `--set-default` + `--suffix` ordering: a value the user (or nixGL)
            # already exported is kept, and the store path is still appended
            # LAST so a working host driver keeps winning.
            export __EGL_VENDOR_LIBRARY_DIRS="''${__EGL_VENDOR_LIBRARY_DIRS:-${glvndVendorDefaults}}:${mesaEglVendorDir}"
            export LIBGL_DRIVERS_PATH="''${LIBGL_DRIVERS_PATH:+''${LIBGL_DRIVERS_PATH}:}${mesaDriDir}"
            export GBM_BACKENDS_PATH="''${GBM_BACKENDS_PATH:-${gbmBackendsDefault}}:${mesaGbmDir}"
          ''}

          # The e2e BROWSERS come from nixpkgs (above) while the RUNNER comes
          # from web/package.json, and Playwright refuses to launch a browser
          # build its runner does not expect — so these two have to move
          # together. `@playwright/test` is pinned EXACTLY (no caret) for that
          # reason.
          #
          # This is asserted rather than merely documented because the failure
          # is remote from the cause and reads like a broken checkout: a
          # `nix flake update` bumps playwright-driver, and every one of the 65
          # e2e specs then fails in about a millisecond with "Executable
          # doesn't exist at /nix/store/…", telling you to run
          # `npx playwright install` — which is the one thing that must not be
          # done here. Exactly that happened on 2026-08-20 (driver 1.60.0 →
          # 1.61.1). CI never sees it: the e2e job installs its own browsers
          # with `bunx playwright install`, so this is a dev-shell-only trap.
          #
          # A warning, not an error: a mismatched shell is still perfectly good
          # for everything that is not e2e, and refusing to open would be worse
          # than saying so.
          if [ -f web/package.json ]; then
            pinnedPlaywright=$(sed -n -E 's/.*"@playwright\/test": "([^"]+)".*/\1/p' web/package.json | head -1)
            if [ -n "$pinnedPlaywright" ] \
               && [ "$pinnedPlaywright" != "${pkgs.playwright-driver.version}" ]; then
              echo "WARNING: Playwright version drift — e2e will fail."
              echo "  web/package.json @playwright/test : $pinnedPlaywright"
              echo "  nixpkgs playwright-driver         : ${pkgs.playwright-driver.version}"
              echo "  Fix: set @playwright/test to ${pkgs.playwright-driver.version} in web/package.json,"
              echo "       run 'bun install', then re-pin spaNodeModules' outputHash in flake.nix."
            fi
          fi

          echo "ledgeline dev shell: node $(node --version), bun $(bun --version), $(hledger --version | head -1), $(rustc --version)"
        '';
      };

      # Minimal shell for the `audit` CI job (SEC-14): cargo-audit ALONE.
      # `devShells.default` would drag in the Rust toolchain, hledger,
      # hledger-web and the Playwright browser bundle — hundreds of MB that a
      # Cargo.lock scan has no use for, and which no other CI job currently
      # builds (they all go through `nix build .#…`). Pinned to the same
      # nixpkgs input as everything else, so CI and `nix develop` agree on the
      # cargo-audit version.
      #
      # NOTE this is deliberately NOT a `checks.` derivation: cargo-audit
      # fetches the RUSTSEC advisory DB from GitHub at run time and the Nix
      # build sandbox has no network, so an audit can only ever run in a
      # shell, never in a build.
      devShells.audit = pkgs.mkShell {
        nativeBuildInputs = [pkgs.cargo-audit];
      };

      # Minimal shell for the `spa-audit` CI job: bun ALONE, for exactly the
      # reason `devShells.audit` above is minimal — `devShells.default` would
      # drag in the Rust toolchain, hledger, hledger-web and the Playwright
      # browser bundle, none of which a lockfile scan has any use for.
      #
      # Also deliberately NOT a `checks.` derivation, same as the Rust audit:
      # `bun audit` queries the GitHub advisory API over the network at run
      # time and the Nix build sandbox has none, so it can only run in a
      # shell. It needs no `bun install` — it reads web/package.json and
      # web/bun.lock directly, with no node_modules present.
      devShells.spaAudit = pkgs.mkShell {
        nativeBuildInputs = [pkgs.bun];
      };

      # For the macOS DMG only: python with the two libraries that write
      # a Finder window layout (scripts/dmg-layout.py), and what
      # scripts/gen-dmg-art.sh draws the window's picture with. Minimal for the
      # same reason as the shells above: the release's `dmg` job enters it.
      devShells.dmg = pkgs.mkShellNoCC {
        nativeBuildInputs = [
          (pkgs.python3.withPackages (ps: [ps.ds-store ps.mac-alias]))
          pkgs.imagemagick
          pkgs.resvg
        ];
        DMG_FONTS = "${pkgs.inter}/share/fonts/truetype";
      };
    });
}
