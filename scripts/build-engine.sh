#!/bin/sh
# Compile le moteur de dessin des avatars (stable-diffusion.cpp), à livrer à
# côté de l'exécutable de Photodex, dans un dossier `engines`.
#
# La version est figée, et le moteur est compilé sans chiffrement réseau :
# Photodex le lance en plus dans un bac à sable qui lui interdit le réseau.
# Usage : scripts/build-engine.sh [dossier de destination]
set -eu

# Empreinte complète du commit : une étiquette du même nom ne peut pas la détourner.
REVISION=786ac39b36526c7d1b880b4f5bb316d278dc7b75   # étiquette master-1239-786ac39
SOURCE=https://github.com/leejet/stable-diffusion.cpp
DEST=${1:-"$HOME/.photodex/engines"}
WORK=${TMPDIR:-/tmp}/photodex-engine

rm -rf "$WORK"
git clone --quiet "$SOURCE" "$WORK"
git -C "$WORK" checkout --quiet --detach "$REVISION"
[ "$(git -C "$WORK" rev-parse HEAD)" = "$REVISION" ] || { echo "révision inattendue du moteur" >&2; exit 1; }
git -C "$WORK" submodule update --init --recursive --quiet

BACKEND=""
[ "$(uname)" = Darwin ] && BACKEND="-DSD_METAL=ON"
cmake -S "$WORK" -B "$WORK/build" $BACKEND -DSD_OPENSSL=OFF -DCMAKE_BUILD_TYPE=Release
cmake --build "$WORK/build" --config Release --target sd-cli -j 8

mkdir -p "$DEST"
cp "$WORK/build/bin/sd-cli" "$DEST/sd-cli"
echo "Moteur installé : $DEST/sd-cli"
