#!/usr/bin/env bash
# The project's lint rules (AGENTS.md, "Lint rules"): the one command to run
# before a commit, in `nix develop`, from any directory.
#
#   rules/check.sh
#
# It runs every step, says which ones failed, and exits with 1 if any did:
#   1. ast-grep test: the rules against their tests in rule-tests/.
#   2. ast-grep scan: the repository against the rules. A suppression that turns
#      off nothing, or names a rule that does not exist, fails too.
#   3. Suppressions: each "ast-grep-ignore" names its rules, and none names a
#      meta- rule. The scan cannot check this alone: a bare one at the top of
#      a file or at the end of a line also turns off the rule that would
#      report it. In YAML files only the meta rules apply, so none is allowed.
#   4. GitHub workflows: every action is pinned to a full commit hash. A tag can
#      be moved to other code. ast-grep does not read .github/.
#   5. Every rule has a test file with valid and invalid code, and every test
#      file has a rule.
# It only reads. Step 3 reads what git tracks and new files git does not ignore.
set -euo pipefail
export LC_ALL=C
cd "$(dirname "${BASH_SOURCE[0]}")/.."

for tool in ast-grep git; do
  command -v "$tool" >/dev/null || {
    echo "rules/check.sh: $tool is not on PATH; run this in nix develop" >&2
    exit 1
  }
done

failed=()

# git grep over tracked and new files. No match (1) is fine, more is an error.
find_lines() {
  local status=0
  git grep --untracked -n --no-color --full-name -E "$@" || status=$?
  ((status <= 1)) || { echo "rules/check.sh: git grep failed ($status)" >&2; return 1; }
}

suppressions() {
  local word='ast-grep-ignore' id='[a-z0-9][A-Za-z0-9_-]*' code yaml line text named bad=0
  named="$word: *$id( *, *$id)*[[:space:]]*((\*/|-->).*)?\$"
  code=$(find_lines "$word" -- '*.rs' '*.ts' '*.mts' '*.cts' '*.tsx' '*.js' '*.mjs' '*.cjs' '*.jsx' \
    '*.sol' '*.css' '*.html' '*.astro' '*.json' ':(exclude)contracts/split/vendor') || return 1
  yaml=$(find_lines "(^|[[:space:]])#.*$word" -- '*.yml' '*.yaml') || return 1
  while IFS= read -r line; do
    [[ -n $line ]] || continue
    text=${line#*:*:}
    if ! [[ $text =~ $named ]] || [[ $text == *"$word"*"$word"* ]]; then
      echo "$line"
      echo "  Name the rule, and nothing after it: \"$word: <rule id>\", with \"Reason: <why>\" in the comment above."
      bad=1
    elif [[ ${BASH_REMATCH[0]} =~ [:,]\ *meta- ]]; then
      echo "$line"
      echo "  A meta- rule cannot be turned off. Give the reason it asks for."
      bad=1
    fi
  done <<<"$code"
  while IFS= read -r line; do
    [[ -n $line ]] || continue
    echo "$line"
    echo "  A rule file cannot turn off the rules for rule files. Fix the rule file."
    bad=1
  done <<<"$yaml"
  return "$bad"
}

actions() {
  local loose
  loose=$(find_lines '^[[:space:]-]*uses:' -- '.github/*.yml' '.github/*.yaml') || return 1
  loose=$(grep -Ev 'uses:[[:space:]]*(\./|[^@[:space:]]+@[0-9a-f]{40}([[:space:]]|$))' <<<"$loose") || return 0
  echo "$loose"
  echo "  Pin the action to a full commit hash, with the version in a comment: owner/name@<40 hex digits> # v1.2.3"
  return 1
}

# The ids at the top level of the YAML files in a directory, sorted.
ids() {
  find "$1" -type f \( -name '*.yml' -o -name '*.yaml' \) -exec awk '
    /^id:/ { sub(/^id:[ \t]*/, ""); sub(/[ \t]+#.*$/, ""); gsub(/["\047\r \t]/, ""); print }' {} + | sort
}

pairs() {
  local rules tests out bad=0
  rules=$(ids rules)
  tests=$(ids rule-tests)
  [[ -n $rules ]] || { echo "rules/: no rule found"; return 1; }
  out=$(
    comm -23 <(uniq <<<"$rules") <(uniq <<<"$tests") | sed '/^$/d; s/$/: no test file in rule-tests\/ has this id; add one/'
    comm -13 <(uniq <<<"$rules") <(uniq <<<"$tests") | sed '/^$/d; s/$/: a test file in rule-tests\/ has this id, but no rule in rules\/ does/'
    uniq -d <<<"$rules" | sed '/^$/d; s/$/: more than one rule in rules\/ has this id/'
    # A test file needs at least one entry under valid: and under invalid:.
    find rule-tests -type f \( -name '*.yml' -o -name '*.yaml' \) -exec awk '
      function done() {
        if (file == "") return
        if (!n["id"]) print file ": no id"
        if (!n["valid"]) print file ": no code under valid:"
        if (!n["invalid"]) print file ": no code under invalid:"
      }
      FNR == 1 { done(); file = FILENAME; key = ""; delete n }
      /^[A-Za-z]+:/ { key = $0; sub(/:.*/, "", key); if (key == "id") n[key]++; next }
      /^ *- *[^ ]/ { n[key]++ }
      END { done() }' {} +
  )
  [[ -z $out ]] || { echo "$out"; bad=1; }
  return "$bad"
}

step() {
  local name=$1
  shift
  echo "== $name"
  "$@" || failed+=("$name")
}

step "rule tests" ast-grep test --skip-snapshot-tests
step "scan" ast-grep scan --error=unused-suppression
step "suppressions" suppressions
step "pinned workflow actions" actions
step "a test for every rule" pairs

if ((${#failed[@]})); then
  printf 'FAILED: %s\n' "${failed[@]}" >&2
  exit 1
fi
echo "All lint rules pass."
