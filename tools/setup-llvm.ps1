# Install the build-time LLVM implementation inside this checkout only.
[CmdletBinding()]
param([string]$Python = "python")
$ErrorActionPreference = "Stop"
$packages = Join-Path $PSScriptRoot "..\target\llvm"
if (!(Test-Path -LiteralPath (Join-Path $packages "llvmlite-0.46.0.dist-info\METADATA"))) {
    & $Python -I -m pip install --upgrade --no-deps --only-binary=:all: --disable-pip-version-check --target $packages llvmlite==0.46.0
    if ($LASTEXITCODE -ne 0) { throw "Failed to install llvmlite for Windows x64" }
}
& $Python -I -B -S -c "import sys; sys.path.insert(0,sys.argv[1]); import llvmlite.binding as l; assert l.llvm_version_info == (20,1,8) and l.get_default_triple() == 'x86_64-pc-windows-msvc'; print('LLVM', l.llvm_version_info, l.get_default_triple())" $packages
if ($LASTEXITCODE -ne 0) { throw "LLVM installation check failed" }
