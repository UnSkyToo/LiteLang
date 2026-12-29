# Shared by setup and by the independent Windows toolchain checks.
function Get-LiteDigest([string]$Path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

function Write-LiteManifest([string]$Path, [string[]]$Lines) {
    [IO.File]::WriteAllText($Path, ($Lines -join "`n") + "`n", [Text.UTF8Encoding]::new($false))
}

function Enter-LiteMsvc {
    if ($env:VSCMD_ARG_TGT_ARCH -ne 'x64' -or $env:VSCMD_ARG_HOST_ARCH -ne 'x64') {
        $locator = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
        $vs = & $locator -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if (!$vs) { throw 'Install x64 MSVC Build Tools and Windows SDK' }
        Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
        Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=amd64 -host_arch=amd64' | Out-Null
    }
    if (!$env:VCToolsInstallDir -or !$env:WindowsSDKVersion -or !$env:LIB) {
        throw 'Incomplete x64 MSVC and Windows SDK environment'
    }
    foreach ($name in 'CL','_CL_','LINK','_LINK_') {
        if ([Environment]::GetEnvironmentVariable($name)) { throw "Unset $name before preparing the toolchain" }
    }
    Join-Path $env:VCToolsInstallDir 'bin/Hostx64/x64'
}
