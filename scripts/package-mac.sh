#!/bin/sh
# Fabrique dist/Photodex.app : l'application, le moteur des avatars et les
# modèles à livrer (tous sauf FLUX, trop gros, qui se télécharge à la demande).
#
# Prérequis : les modèles sont déjà dans le dossier de données (une première
# utilisation de l'application les y a mis) et le moteur est compilé
# (scripts/build-engine.sh).
# Usage : scripts/package-mac.sh
set -eu
cd "$(dirname "$0")/.."

MODELS=${PHOTODEX_MODELS:-"$HOME/.photodex/models"}
ENGINE=${PHOTODEX_ENGINE:-"$HOME/.photodex/engines/sd-cli"}
APP=dist/Photodex.app
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

cargo build --release
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS/engines" "$APP/Contents/Resources/models"
cp target/release/photodex "$APP/Contents/MacOS/photodex"
cp "$ENGINE" "$APP/Contents/MacOS/engines/sd-cli"

# Seuls les fichiers de la liste de l'application sont livrés.
target/release/photodex --shipped-models | while read -r file; do
    mkdir -p "$APP/Contents/Resources/models/$(dirname "$file")"
    cp "$MODELS/$file" "$APP/Contents/Resources/models/$file"
done

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Photodex</string>
    <key>CFBundleDisplayName</key><string>Photodex</string>
    <key>CFBundleIdentifier</key><string>local.photodex</string>
    <key>CFBundleExecutable</key><string>photodex</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# Signature locale : suffisante sur ce Mac. Pour distribuer à d'autres, il
# faut signer avec un certificat Apple Developer et faire notariser.
codesign --force --deep --sign - "$APP"
du -sh "$APP"
