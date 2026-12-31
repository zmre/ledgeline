#!/usr/bin/env bash
# Stage made-up books in a protected file for the browser tests:
#   stage-locked-books.sh <world> <books>
# <world> is started afresh; <books> is a folder, or one journal. A server
# built with `--features test-fakes` and LEDGELINE_LOCKED_BOOKS_FAKE=<world>
# opens "<world>/Our Books.dmg" with the password below. What is in a world:
# crates/ledgeline-shell/src/locked_books/fake.rs.
set -euo pipefail
world=${1:?usage: stage-locked-books.sh <world> <books>}
books=${2:?usage: stage-locked-books.sh <world> <books>}

rm -rf "$world"
mkdir -p "$world/.locked/Our Books/Books"
if [ -d "$books" ]; then cp -R "$books/." "$world/.locked/Our Books/Books/"; else cp "$books" "$world/.locked/Our Books/Books/"; fi
printf 'password = four unrelated words\nid = made-up-1\n' > "$world/Our Books.dmg"
