#!/bin/sh
# Signs the packaged zip with the release key and prints update-darwin-arm64.json, the manifest
# Hostwatch.app checks for updates. The key is a P-256 private key in PEM; its public half is
# update::PUBLIC_KEY in the app. Notes are the commit subjects (merges left out) since the
# previous tag.
# Usage: scripts/sign-update.sh KEY.pem > dist/update-darwin-arm64.json
set -eu
project_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$project_root"
key=${1:?usage: scripts/sign-update.sh KEY.pem}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="Hostwatch-$version-macos-arm64.zip"
zip="dist/$name"
test -f "$zip" || { echo "$zip not found; run scripts/package-app.sh first" >&2; exit 1; }

# The key must match the public key built into the app, or no installed copy could update.
expected=$(sed -n 's/^pub const PUBLIC_KEY: &str = "\(.*\)";/\1/p' src/update.rs)
actual=$(openssl ec -in "$key" -pubout -outform DER 2>/dev/null | tail -c 65 | xxd -p | tr -d '\n')
if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
  echo "The signing key does not match update::PUBLIC_KEY in src/update.rs." >&2
  exit 1
fi

signature=$(openssl dgst -sha256 -sign "$key" "$zip" | base64 | tr -d '\n')
size=$(wc -c < "$zip" | tr -d ' ')
previous=$(git describe --tags --abbrev=0 "v$version^" 2>/dev/null || true)
notes=$(git log --no-merges --format='- %s' ${previous:+"$previous..HEAD"} | grep -v '^- Release v' | head -20)
python3 -I - "$version" "$zip" "$size" "$signature" "$notes" <<'PY'
import datetime, json, sys
version, zip_path, size, signature, notes = sys.argv[1:6]
print(json.dumps({
    "version": version,
    "notes": notes,
    "date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "url": f"https://github.com/corn12138/hostwatch/releases/download/v{version}/{zip_path.split('/')[-1]}",
    "size": int(size),
    "signature": signature,
}, ensure_ascii=False, indent=2))
PY
