#!/usr/bin/env bash
# Runs the checks on this Mac with unsigned executable memory refused, which is the rule on an
# iPhone. The simulator can't show this, because it lets apps run machine code they've made.
#
# It signs the checks with the hardened runtime and no entitlements, then runs each one in a
# process of its own. It passes if every Pulley check passes and every Cranelift mode is refused.
# If a Cranelift mode passes, macOS didn't apply the rule, and this run shows nothing.
set -euo pipefail

CHECKS="CraneliftOnDevice CraneliftPrecompiled PulleyOnDevice PulleyPrecompiled CraneliftCompileFirst CraneliftCompileAgain PulleyCompileFirst PulleyCompileAgain BadSavedFiles PulleyTimeLimit"

HERE="$(cd "$(dirname "$0")" && pwd)"
[ "$(uname -s)" = "Darwin" ] || { echo "This check needs macOS." >&2; exit 1; }

echo "==> Building the checks for this Mac"
cargo build --release --locked --manifest-path "$HERE/rust/Cargo.toml" --bin checks

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
cp "$HERE/rust/target/release/checks" "$WORK/checks"

echo "==> Signing them with the hardened runtime and no entitlements"
codesign --force --sign - --options runtime "$WORK/checks"
codesign --display --verbose=2 "$WORK/checks" 2>&1 | grep -E '^(CodeDirectory|Signature)'
if codesign --display --entitlements - "$WORK/checks" 2>/dev/null | grep -q 'allow-'; then
    echo "The signed program has an entitlement that allows executable memory." >&2
    exit 1
fi

echo "==> Running each check"
wrong=0
for check in $CHECKS; do
    set +e
    line="$("$WORK/checks" "$WORK/files" "$check" 2>&1 | tail -1)"
    status="${PIPESTATUS[0]}"
    set -e
    if [ "$status" -gt 128 ]; then
        line="KILLED $check: by signal $((status - 128))"
    fi
    echo "$line"
    case "$check" in
        Cranelift*)
            # Machine code that this program made itself must not run.
            case "$line" in PASS*) wrong=$((wrong + 1)) ;; esac ;;
        *)
            case "$line" in PASS*) ;; *) wrong=$((wrong + 1)) ;; esac ;;
    esac
done

if [ "$wrong" -gt 0 ]; then
    echo "==> $wrong checks didn't go as an iPhone's rule predicts" >&2
    exit 1
fi
echo "==> As predicted: the interpreter needs no executable memory, and machine code was refused"
