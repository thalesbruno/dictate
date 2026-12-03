#!/usr/bin/env bash
# Create a self-signed code-signing certificate in your login keychain.
#
# macOS ties privacy permissions (Accessibility, Input Monitoring, Microphone)
# to an app's signature. Ad-hoc signatures change on every build, so macOS
# forgets the permissions after each rebuild. Signing with a stable local
# certificate keeps them. This certificate never leaves your Mac.
set -euo pipefail

NAME="${DICTATE_SIGN_IDENTITY:-Dictate Local Signing}"
KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"

if security find-identity -p codesigning | grep -q "\"$NAME\""; then
  echo "\"$NAME\" already exists."
  exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cat > "$TMP/cert.cnf" <<CNF
[req]
distinguished_name = dn
prompt = no
x509_extensions = ext
[dn]
CN = $NAME
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF

# /usr/bin/openssl is LibreSSL, whose PKCS#12 output the macOS keychain accepts.
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
  -keyout "$TMP/key.pem" -out "$TMP/cert.pem" -config "$TMP/cert.cnf" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
  -out "$TMP/cert.p12" -passout pass:dictate -name "$NAME"

security import "$TMP/cert.p12" -k "$KEYCHAIN" -P dictate -T /usr/bin/codesign
echo "Trusting the certificate for code signing (macOS will ask for your password)…"
security add-trusted-cert -r trustRoot -p codeSign -k "$KEYCHAIN" "$TMP/cert.pem"

security find-identity -p codesigning | grep "\"$NAME\"" && echo "Created \"$NAME\"."
