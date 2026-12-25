#!/usr/bin/env bash
# Says whether a push changes only documentation that no build or test reads, so CI can leave
# out its long jobs (`changes` in .github/workflows/ci.yml).
#   usage: ci-docs-only.sh BASE [HEAD]
# Prints `true` or `false`, and the reason on stderr. BASE must be a commit the long jobs
# passed on (or were rightly left out on). Anything uncertain is `false`: no BASE, one that is
# not here, or one HEAD does not descend from (a force push).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

base=${1:-}
head=${2:-HEAD}

answer() {
  echo "$2" >&2
  echo "$1"
  exit 0
}

[ -n "$base" ] || answer false "no known base"
git cat-file -e "$base^{commit}" 2>/dev/null || answer false "base $base is not in the history"
git merge-base --is-ancestor "$base" "$head" || answer false "$head does not descend from $base"

# Without rename detection a source file moved into docs/ still counts as a source change.
# A failed diff ends the script (pipefail), and the caller then runs everything.
files=$(git diff --name-only --no-renames "$base" "$head")
while IFS= read -r f; do
  case $f in
    "") ;;
    # Read by tests: ac2-proto `doc_parity`, ac2-ui `keymap_doc`. A test that reads another
    # document adds it here. (tools/crosscheck's own documents are outside the list below.)
    docs/protocol.md | docs/user-guide.md) answer false "$f is read by a test" ;;
    docs/*.md | testing/*.md) ;;
    */*) answer false "$f is not documentation" ;;
    *.md) ;;
    *) answer false "$f is not documentation" ;;
  esac
done <<<"$files"
answer true "only documentation changed since $base"
