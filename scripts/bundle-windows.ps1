# Builds the release binary and zips it, left in target/bundle. Fonts and
# sounds are compiled into the binary and ONNX Runtime is linked statically;
# the DLLs that the ONNX Runtime package puts next to the binary (DirectML) go
# along with it.
#
# Untested on a real Windows machine so far.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

cargo build --release -p bl-app
# A failing program does not stop a PowerShell script by itself.
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$stage = "target/bundle/Book Learning"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item target/release/bl-app.exe $stage
Copy-Item target/release/*.dll $stage
Compress-Archive -Path $stage -DestinationPath target/bundle/Book-Learning-windows-x86_64.zip -Force
