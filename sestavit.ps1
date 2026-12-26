# Sestaví SiDi-CardKit.exe pomocí Rustu uloženého v .toolchain (nemění PATH ani registr).
# Použití: powershell -ExecutionPolicy Bypass -File sestavit.ps1 [parametry pro cargo]
$root = $PSScriptRoot
$env:RUSTUP_HOME = Join-Path $root '.toolchain\rustup'
$env:CARGO_HOME = Join-Path $root '.toolchain\cargo'
$bin = (Get-Item (Join-Path $env:RUSTUP_HOME 'toolchains\*\lib\rustlib\x86_64-pc-windows-gnu\bin') | Select-Object -First 1).FullName
$sc = Join-Path $bin 'self-contained'
$env:PATH = (Join-Path $root '.toolchain\bin') + ';' + (Join-Path $env:CARGO_HOME 'bin') + ';' + $sc + ';' + $env:PATH
# Knihovny Windows vytváří llvm-dlltool a GNU ld je spojí špatně (exe spadne hned při startu).
# Přibalený gcc volá vždycky program "ld", proto mu pod tím jménem nabídneme LLD.
$lld = Join-Path $root '.toolchain\lld'
if (-not (Test-Path (Join-Path $lld 'ld.exe'))) {
    New-Item -ItemType Directory -Force $lld | Out-Null
    Copy-Item (Join-Path $bin 'rust-lld.exe') (Join-Path $lld 'ld.exe')
}
$env:CARGO_ENCODED_RUSTFLAGS = '-Clink-arg=-B' + ($lld -replace '\\', '/')
Set-Location $root
if ($args.Count -gt 0) { & cargo @args; exit $LASTEXITCODE }
& cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
New-Item -ItemType Directory -Force (Join-Path $root 'dist') | Out-Null
$ErrorActionPreference = 'Stop'
$exe = Join-Path $root 'dist\SiDi-CardKit.exe'
$old = Join-Path $root 'dist\SiDi-CardKit.stara.exe'
# Spuštěnou aplikaci nejde přepsat, ale jde přejmenovat. Stará verze se smaže při dalším sestavení.
if (Test-Path $old) { try { Remove-Item $old -Force } catch { $old = Join-Path $root "dist\SiDi-CardKit.stara-$(Get-Random).exe" } }
if (Test-Path $exe) { Move-Item $exe $old }
Copy-Item (Join-Path $root 'target\release\SiDi-CardKit.exe') $exe
Get-ChildItem (Join-Path $root 'dist\SiDi-CardKit.stara*.exe') | ForEach-Object { try { Remove-Item $_.FullName -Force } catch {} }
Copy-Item (Join-Path $root 'README.md'), (Join-Path $root 'THIRD-PARTY-LICENSES.txt'), (Join-Path $root 'LICENSE') (Join-Path $root 'dist') -Force
Copy-Item (Join-Path $root 'docs') (Join-Path $root 'dist') -Recurse -Force
Write-Host "Hotovo: $root\dist\SiDi-CardKit.exe"
