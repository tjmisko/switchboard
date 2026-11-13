#!/usr/bin/env bash
# Sign the installed binaries with a stable local identity. Not needed for the
# Accessibility grant: tccd on macOS 27 rejects this self-signed requirement even
# when the certificate is trusted, so the LaunchAgents hold the grant through
# switchboard-launch instead (see scripts/switchboard-launch.c).
#   sign-macos.sh [BINARY...]   default: switchboard and switchboard-hook on PATH
# Creates the self-signed identity in the login keychain on first use.
set -euo pipefail
identity=${SWITCHBOARD_SIGN_IDENTITY:-switchboard local signing}

if ! security find-identity -p codesigning | grep -q "\"$identity\""; then
  dir=$(mktemp -d)
  trap 'rm -rf "$dir"' EXIT
  pass=$(openssl rand -hex 12)
  openssl req -x509 -newkey rsa:2048 -sha256 -days 3650 -nodes \
    -keyout "$dir/key.pem" -out "$dir/cert.pem" -subj "/CN=$identity" \
    -addext "keyUsage=critical,digitalSignature" \
    -addext "extendedKeyUsage=critical,codeSigning" \
    -addext "basicConstraints=critical,CA:false" 2>/dev/null
  openssl pkcs12 -export -legacy -inkey "$dir/key.pem" -in "$dir/cert.pem" \
    -name "$identity" -out "$dir/id.p12" -passout "pass:$pass"
  security import "$dir/id.p12" -k ~/Library/Keychains/login.keychain-db \
    -P "$pass" -T /usr/bin/codesign >/dev/null
  echo "created signing identity \"$identity\" in the login keychain"
fi

[ $# -gt 0 ] || set -- "$(command -v switchboard)" "$(command -v switchboard-hook)"
for bin in "$@"; do
  name=$(basename "$bin")
  codesign --force --sign "$identity" --identifier "com.switchboard.$name" "$bin" 2>/dev/null
  echo "signed $bin as com.switchboard.$name"
done
