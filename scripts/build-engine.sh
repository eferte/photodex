#!/bin/sh
# Compile le moteur de dessin des avatars (stable-diffusion.cpp), à livrer à
# côté de l'exécutable de Photodex, dans un dossier `engines`.
#
# La version est figée, et le moteur est compilé sans chiffrement réseau :
# Photodex le lance en plus dans un bac à sable qui lui interdit le réseau.
# Usage : scripts/build-engine.sh [dossier de destination]
set -eu

REVISION=786ac39                       # étiquette master-1239-786ac39
SOURCE=https://github.com/leejet/stable-diffusion.cpp
DEST=${1:-"$HOME/.photodex/engines"}
WORK=${TMPDIR:-/tmp}/photodex-engine

rm -rf "$WORK"
git clone --quiet "$SOURCE" "$WORK"
git -C "$WORK" checkout --quiet "$REVISION"
git -C "$WORK" submodule update --init --recursive --quiet

BACKEND=""
[ "$(uname)" = Darwin ] && BACKEND="-DSD_METAL=ON"
cmake -S "$WORK" -B "$WORK/build" $BACKEND -DSD_OPENSSL=OFF -DCMAKE_BUILD_TYPE=Release
cmake --build "$WORK/build" --config Release --target sd-cli -j 8

mkdir -p "$DEST"
cp "$WORK/build/bin/sd-cli" "$DEST/sd-cli"
echo "Moteur installé : $DEST/sd-cli"
