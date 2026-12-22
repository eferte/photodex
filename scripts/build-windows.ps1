# Fabrique dist\Photodex : l'application pour Windows, le moteur des avatars
# et, s'ils sont présents, les modèles à livrer. À lancer sur un PC Windows,
# dans PowerShell, depuis le dossier du projet :
#     powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
#
# Prérequis à installer une fois :
#   - Rust (https://rustup.rs), avec la chaîne MSVC proposée par défaut ;
#   - Visual Studio Build Tools, charge « Développement Desktop en C++ »
#     (elle apporte le compilateur, CMake et le SDK Windows) ;
#   - Git pour Windows.
#
# Modèles : copier le dossier `models` d'un poste déjà équipé dans
# %USERPROFILE%\.photodex\models, ou laisser l'application les télécharger
# à son premier lancement.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

# Empreinte complète du commit : une étiquette du même nom ne peut pas la détourner.
$revision = "786ac39b36526c7d1b880b4f5bb316d278dc7b75"   # étiquette master-1239-786ac39 de stable-diffusion.cpp
$dist     = "dist\Photodex"
$models   = if ($env:PHOTODEX_MODELS) { $env:PHOTODEX_MODELS } else { "$env:USERPROFILE\.photodex\models" }
$work     = Join-Path $env:TEMP "photodex-engine"

cargo build --release
if ($LASTEXITCODE -ne 0) { throw "la compilation de Photodex a échoué" }

# Moteur des avatars : version figée, compilé sans chiffrement réseau.
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
git clone --quiet https://github.com/leejet/stable-diffusion.cpp $work
git -C $work checkout --quiet --detach $revision
if ((git -C $work rev-parse HEAD) -ne $revision) { throw "révision inattendue du moteur" }
git -C $work submodule update --init --recursive --quiet
cmake -S $work -B "$work\build" -DSD_VULKAN=OFF -DSD_OPENSSL=OFF
cmake --build "$work\build" --config Release --target sd-cli
if ($LASTEXITCODE -ne 0) { throw "la compilation du moteur a échoué" }

if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force "$dist\engines", "$dist\models" | Out-Null
Copy-Item target\release\photodex.exe $dist
# ONNX Runtime est lié à DirectML : sans cette DLL à côté, l'exe ne démarre pas.
Copy-Item target\release\DirectML.dll $dist
Copy-Item "$work\build\bin\Release\sd-cli.exe" "$dist\engines"

# Seuls les fichiers de la liste de l'application sont livrés.
# L'exe est sans console : PowerShell lit sa sortie seulement à travers un tube.
foreach ($file in (& target\release\photodex.exe --shipped-models | Write-Output)) {
    $source = Join-Path $models $file
    if (Test-Path $source) {
        $target = Join-Path "$dist\models" $file
        New-Item -ItemType Directory -Force (Split-Path $target) | Out-Null
        Copy-Item $source $target
    } else {
        Write-Warning "modèle absent, il sera téléchargé au premier lancement : $file"
    }
}
Write-Host "Livrable prêt : $dist"
