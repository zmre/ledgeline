---
title: The docs site
description: "How this manual is built with mbr, previewed and link-checked with just, and published to GitHub Pages on each release."
order: 30
tags: [development]
---

# The docs site

This manual is the `docs/` folder, built into a static site by [mbr](https://github.com/zmre/mbr-markdown-browser) and published at <https://zmre.github.io/ledgeline/>. The same Markdown files also render on GitHub.

## Previewing and building

Both recipes run mbr v0.8.0 through `nix run`, the same release CI uses, so nothing has to be installed:

```sh
just docs          # live preview server; mbr prints the URL
just docs-build    # static build into /tmp/ledgeline-docs-build, failing on any broken link
just docs-build ./site       # the same, into another folder
```

Run `just docs-build` before you push a docs change. It is the check CI runs, and it fails on a link to a page that doesn't exist.

mbr doesn't check `#anchor` fragments, so a link to a renamed heading still builds. mbr and GitHub also make heading ids differently. GitHub drops punctuation, while mbr turns each piece into an extra `-`. `## Income, and the sign` would be `income-and-the-sign` on GitHub but `income--and-the-sign` in mbr. To keep anchors working in both places, don't put punctuation (commas, colons, semicolons, apostrophes, backticks) in a heading that something links to.

## Screenshots

```sh
just docs-screenshots
```

This regenerates every PNG under `docs/**/images/` from the Playwright harness in `web/docs-screenshots/`. It starts the same engine and preview servers as the e2e suite, pins the clock to 2026-07-08, and loads the fixture journals under `fixtures/`, so the images come out the same on every machine. Circles, arrows and boxes are drawn in the page as an SVG overlay before the shot is taken, so they follow the UI when it changes. Commit the regenerated images.

Images live next to the page that uses them, in an `images/` folder, and are linked with relative paths.

## The demo videos

The loop at the top of the manual's home page and the README comes from
`just demo-video`. It drives the real app over staged copies of the fixtures
(`web/demo-video/demo.demo.ts`, the `demo` and `demoReview` sets in
`web/docs-screenshots/stage.ts`), records each shot's frames through Chromium's
screencast, and `scripts/demo-video.sh` joins them into
`docs/images/demo.{webp,mp4,webm,gif}` and `demo-poster.png`:

- `demo.webp`: the README's (GitHub shows an animated WebP as an image, but won't play a video from the repository).
- `demo.webm`, then `demo.mp4`: the home page's `<video>` sources, with the poster shown until it plays.
- `demo.gif`: a fallback for places that take nothing else.

Re-run it after a UI change that the video shows, look at the result, and commit the five files together.

The Invoicer's and Reporter's pages have one each, made the same way and without the GIF:

| Command                    | Script                            | Writes                              |
| -------------------------- | --------------------------------- | ----------------------------------- |
| `just demo-video`          | `web/demo-video/demo.demo.ts`     | `docs/images/demo*`                 |
| `just demo-video-invoicer` | `web/demo-video/invoicer.demo.ts` | `docs/invoicer/images/demo*`        |
| `just demo-video-reporter` | `web/demo-video/reporter.demo.ts` | `docs/reporter/images/demo*`        |

`web/demo-video/cards.ts` draws the text editor and the end card, which aren't part of the app. Reporter's video runs on the real date, because its reports ask hledger for "this month".

## The iPhone and iPad pictures

`just ios-docs-shots` makes everything under `docs/mobile/images/`. It builds the three apps for the simulator, then `scripts/ios-docs-shots.sh` opens each on its own sample. It uses two simulators it creates, "Ledgeline Docs iPhone" and "Ledgeline Docs iPad", so nobody's saved books are in the pictures. The samples are dated to the day of the run, so the numbers change each time.

`simctl` can't tap, so for the video a script per app (`apple/ios/docs-shots/`) runs in the app's page and draws a dot where a finger would be. Once the apps are built, `scripts/ios-docs-shots.sh stills` or `video` makes just that part.

## How the site is laid out

The site root is `docs/`, marked by `docs/.mbr/config.toml`. Without that file, mbr would look further up and publish the whole repository.

- Each folder's landing page is its `index.md`. A `README.md` would be an ordinary page.
- Pages and folders are sorted by the `order` frontmatter field, then by `title`. A folder's position comes from its `index.md`.
- The sidebar is a single tree (`sidebar_style = "single"`), and every page title is prefixed with "Ledgeline | ".

Every page starts with YAML frontmatter:

```yaml
---
title: Importing from QuickBooks
description: "Export the Journal report from QuickBooks Online and bring it into your hledger journal."
order: 40
tags: [imports, quickbooks]
---
```

Invalid YAML makes mbr drop the whole block without an error, so quote any value that contains a colon. Tags come from a small fixed list: `imports`, `reports`, `holdings`, `budget`, `projections`, `journal`, `account-tags`, `export`, `quickbooks`, `prices` and `development`. `account-tags` marks every page that explains an account tag Ledgeline reads, such as `bsgroup:` or `holdings:`.

A few more rules come from mbr:

- Links between pages are relative Markdown links (`[x](../reports/index.md)`). A link that leaves `docs/`, to a source file for example, counts as broken, so those use full `https://github.com/zmre/ledgeline/blob/main/...` URLs.
- Callouts can be `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]` or `[!CAUTION]`. `[!INFO]` doesn't exist in mbr or on GitHub.
- mbr's default ignore list skips files such as `*.sh`, `*.ts` and `*.css`, and folders such as `build` and `templates`. Don't put pages or images under those names.

## Publishing

[`.github/workflows/docs.yml`](https://github.com/zmre/ledgeline/blob/main/.github/workflows/docs.yml) runs in three cases:

| Trigger | What happens |
| --- | --- |
| A `v*` tag is pushed | Build, link-check, deploy to GitHub Pages |
| Run by hand (workflow dispatch) | Build, link-check, deploy |
| A pull request touches `docs/**` | Build and link-check only |

The job builds mbr with Nix from the release pinned in `MBR_FLAKE`, which is tag v0.8.0, named by its commit (`github:zmre/mbr-markdown-browser/0495ef4…#mbr`) so that moving the tag cannot change what builds the site. mbr's CI pushes each release's build to the `zmre` Cachix, so this downloads in seconds. The earlier pin was a commit no cache held, and it took 16 to 27 minutes to compile. mbr's Linux release binary can't be used instead, because it links into `/nix/store` and won't start on a stock runner. The job then runs `mbr -b --fail-on-broken-links`. The output is tarred by hand with `--dereference`, because mbr symlinks its assets and `upload-pages-artifact` would drop the `.mbr/` folder that holds the theme and the search index.

### One-time repository setup

Two settings have to be changed by hand before the first deploy works:

1. In **Settings → Pages**, set the source to "GitHub Actions".
2. In **Settings → Environments → github-pages**, add a deployment tag rule for `v*`. The default rule only allows the default branch, so a deploy from a tag is rejected without it.
