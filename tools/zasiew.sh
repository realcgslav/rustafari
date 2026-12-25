#!/bin/sh
# Daje nowemu worktree gotowe zależności z głównego katalogu, żeby budował tylko nasze crate'y.
# To twarde dowiązania: trwa ułamek sekundy i nie zajmuje miejsca.
set -e
cd "$(git rev-parse --show-toplevel)"
main="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")"
[ "$main" != "$PWD" ] || exit 0
for from in "$main"/target/build-dir/*/build; do
    to="target/build-dir/$(basename "$(dirname "$from")")/build"
    mkdir -p "$to"
    for crate in "$from"/*; do
        name="$(basename "$crate")"
        case "$name" in rf-* | rustafari) continue ;; esac
        [ -e "$to/$name" ] || cp -al "$crate" "$to/$name"
    done
done
# A new worktree is a good moment to throw away what older builds have left.
"$(git rev-parse --show-toplevel)/tools/tidy.py"
