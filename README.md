# Book Learning

A paginated EPUB reader for macOS, written in Rust with
[gpui](https://crates.io/crates/gpui). It reads books aloud, tracks what you
have read, and turns each chapter into spaced retrieval questions written by
Claude, so you keep what you read.

The interface is in Spanish for now.

<!-- TODO: add screenshots taken with public-domain books (Project Gutenberg,
Standard Ebooks). Do not use screenshots of commercial books. -->

## Features

- **Library**: your books as covers, in rows (the current book, in
  progress, not started, finished), with a weekly reading card.
- **Reader**: an in-house EPUB layout engine (container, XHTML, a CSS subset,
  line breaking, hyphenation and pagination) with real pages, not a scrolled
  web view. Contents, highlights and notes.
- **Read aloud**: sentence by sentence, with the sentence highlighted on the
  page. Uses [Fish Audio](https://fish.audio) when you give it a key, or the
  macOS system voice otherwise. Audio is cached on disk; the speed changes
  without changing the pitch.
- **Statistics**: reading time, sittings and streaks, counted with explicit
  rules for what counts as read.
- **Study**: after a chapter, Claude writes questions (true/false and written
  answers) about its key ideas; they come back on a spaced-repetition
  schedule.
- **Entities**: people, places and ideas found in a book with a local GLiNER
  model.

## Requirements

- macOS 13 or later.
- Rust, the version pinned in `rust-toolchain.toml` (rustup installs it on
  the first build).
- Xcode Command Line Tools (`xcode-select --install`).

## Install from a release

Download `Book-Learning-<version>-macos-arm64.zip` from the Releases page,
unzip it and move `Book Learning.app` to `/Applications`.

The app is signed ad hoc and not notarized, so macOS blocks the first
launch. Right-click the app and choose **Open**, then **Open** again; or run
`xattr -dr com.apple.quarantine "/Applications/Book Learning.app"`. Releases
are Apple Silicon only.

## Build and run

```sh
cargo run --release -p bl-app                  # open the library
cargo run --release -p bl-app -- add book.epub # add books to the library
cargo run --release -p bl-app -- book.epub     # open one file, without the library
```

With the binary on your `PATH`, the same commands are `bl-app`,
`bl-app add <file.epub>...` and `bl-app <book.epub> [chapter] [page]`.
`add` copies each EPUB into the data folder, so the original file can move.

To build a `.app` bundle:

```sh
NO_INSTALL=1 scripts/bundle-macos.sh   # leaves "Book Learning.app" in target/bundle
scripts/bundle-macos.sh                # also installs it in /Applications
```

The bundle is signed ad hoc (no certificate). `BUNDLE_ID` overrides its
bundle identifier.

## Keys and models

- **Claude** writes the study questions and chapter indexes. Store an
  Anthropic API key in the macOS Keychain with `bl-app set-anthropic-key`
  (you type it into the system's own prompt). Without a key, the app falls
  back to the `claude -p` command of [Claude Code](https://claude.com/claude-code)
  if it is installed.
- **Fish Audio** (optional) voices the read-aloud: `bl-app set-fish-key`.
  Without it, the macOS system voice reads.
- **GLiNER**: the entities feature downloads
  [`knowledgator/gliner-x-base`](https://huggingface.co/knowledgator/gliner-x-base)
  (Apache-2.0) into the data folder the first time it runs.

Keys are read from the Keychain at runtime and never written to disk or to
the logs.

## Where data lives

Everything is in `~/Library/Application Support/book-learning-rs`: the
library database (`library.db`), the copied EPUBs and covers, the audio cache
and the downloaded model. Set `BL_DATA_DIR` to use another folder, for
example to try the app with an empty library:

```sh
BL_DATA_DIR=/tmp/bl-test cargo run --release -p bl-app
```

## Keyboard shortcuts

| Where | Keys |
| --- | --- |
| Library | `← → ↑ ↓` choose, `Enter` open, `Space` start reading, `w` weekly recap, `t` mark finished, `m` chapter map, `e` statistics, `s` study, `,` settings |
| Reader | `→ ←` pages, `Space` read aloud / pause, `j k` or `↓ ↑` next / previous sentence, `> <` faster / slower, `t` transcript, `o` contents, `h` highlight, `n` note, `Shift-H` highlights, `d` take a rest, `p` / `Shift-P` prepare audio for the chapter / book, `Esc` back |
| Contents | `↑ ↓` choose, `Enter` open, `l` mark read, `s` skip, `g` write an index with Claude, `Esc` close |
| Study | `v` / `f` true / false, `1`-`4` grade, `Space` flip, `p` show the passage, `Tab` don't know, `Enter` submit, `Esc` close |

## Crates

- `bl-core`: pure rules (reading sessions, what counts as read, statistics,
  spaced repetition, exercise checks). No I/O.
- `bl-epub`: EPUB container, OPF/nav/NCX, XHTML block tree, CSS subset.
- `bl-layout`: styled tree to lines and pages, hit-testing and geometry.
- `bl-store`: SQLite storage, migrations and repositories.
- `bl-ai`: Anthropic over HTTP with a `claude -p` fallback, and the job queue.
- `bl-voice`: read-aloud: sentences, Fish and system voices, synthesis queue,
  disk cache, playback.
- `bl-app`: the gpui application: window, views, actions and keymap.
- `bl-import-legacy`: optional import from the private app this one replaces.
  Off by default; build with `--features legacy-import` to enable it.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
```

Some tests read a local library from the original app and skip when it is
absent.

## Releasing

1. Set `version` in the root `Cargo.toml` and commit.
2. `git tag v<version> && git push origin v<version>`.

`.github/workflows/release.yml` checks that the tag matches the version,
runs the tests, builds the bundle and publishes a GitHub Release with the
zipped app, its SHA-256 and notes generated from the commits.

## Third-party assets

Fonts, sounds and the GLiNER model have their own licenses; see
[`THIRD_PARTY.md`](THIRD_PARTY.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE))
- MIT license ([`LICENSE-MIT`](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in this work, as defined in the Apache-2.0 license,
shall be dual licensed as above, without any additional terms or conditions.
