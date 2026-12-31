# Functions shared by one invocation of rebuild.ps1. The caller fixes the
# source inventory, parent receipt and empty root before compiling anything.
function Assert-BootFile([string]$File, [string]$Hash) {
    if ($Hash -cnotmatch '^[0-9a-f]{64}$' -or !(Test-Path -LiteralPath $File -PathType Leaf) -or
        ((Get-Item -LiteralPath $File -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-Lite07Hash $File) -cne $Hash) {
        throw "Missing, redirected or changed input $File (expected $Hash)"
    }
}

function Copy-BootFile([string]$From, [string]$To, [string]$Hash) {
    Assert-BootFile $From $Hash
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($To))
    [IO.File]::Copy($From, $To, $false)
    Assert-BootFile $To $Hash
}

function Confirm-BootFiles($Table) {
    foreach ($name in $Table.Keys) { Assert-BootFile $name $Table[$name] }
}

function Read-StageLock([string]$Path) {
    Assert-BootFile $Path $spec.previous.lock
    ConvertFrom-StringData ([IO.File]::ReadAllText($Path))
}

function New-StageLock($C0, $Compilers, [string]$Path, [switch]$Child) {
    if ($Stage -eq 'C1' -and !$Child) {
        Copy-BootFile "$root/bootstrap/L0-v08.txt" $Path $spec.previous.lock
    } else {
        $fields = [Collections.Generic.SortedDictionary[string,string]]::new([StringComparer]::Ordinal)
        foreach ($name in $C0.Keys) { if (!$name.StartsWith('std.')) { $fields.Add($name, $C0[$name]) } }
        foreach ($rt in 'rt','gc','rt_test','gc_test') { $fields[$rt] = $spec.runtime["lite_$rt.lib"] }
        $fields['std'] = $spec.std
        $fields['format'] = '2'
        $fields['lite'] = $Compilers['lite']
        $fields['native'] = $Compilers['native']
        $fields['jobs'] = $spec.platform.jobs
        $fields['version'] = $spec.version
        $fields['target'] = $spec.target
        $fields['llvm'] = $spec.platform.llvm
        foreach ($module in $spec.standard) {
            $file = "std/$module.lite"
            $fields["std.$module.lite"] = "$((Get-Item -LiteralPath "$root/$file").Length):$($spec.files[$file])"
        }
        $lines = foreach ($key in $fields.Keys) { "$key=$($fields[$key])" }
        [IO.File]::WriteAllText($Path, ($lines -join [char]10) + [char]10)
    }
    Get-Lite07Hash $Path
}

function Invoke-StageCommand {
    param([string]$Label, [string]$Program, [string[]]$Arguments, [string]$Directory, $Files,
          [int]$Builds = 0, [string[]]$Reads = @(), [string]$InputText = '', [int]$Expected = 0,
          [int]$Workers = 1, [string[]]$Writes = @())
    if (!$Files.Contains($Program)) { throw "Missing program authorization $Program" }
    Confirm-BootFiles $Files
    $log = "$out/log/$Label"
    $params = @{
        Exe = $Program; Argv = $Arguments; Cwd = $Directory; Log = $log; InputText = $InputText
        Expected = $Expected; Timeout = 1800; Vars = @{}
    }
    if ($Builds) {
        Confirm-BootFiles $platformInputs
        $params.Vars = @{LIB = $libs; LITE_TOOLCHAIN = $tools}
    }
    if ($Audit) {
        if ($Builds) { $params.PlatformInputs = $platformInputs }
        $text = & $observer @params -Inputs $Files -BuildCount $Builds -RequireRead $Reads -Jobs $Workers -WriteRoot $Writes -VsSetupSha256 $spec.platform.setup
        $report = Get-Content -Raw -LiteralPath "$log/audit.json" | ConvertFrom-Json -AsHashtable
        if ($report.status -cne 'passed' -or $report.code -ne 0) { throw "Unaudited action $Label" }
    } else {
        $text = Invoke-Lite07Process @params
    }
    if ((Get-Item -LiteralPath "$log/stderr").Length -ne 0) { throw "Unexpected stderr in $log" }
    Confirm-BootFiles $Files
    if ($Builds) { Confirm-BootFiles $platformInputs }
    $record = [ordered]@{ name = $Label; builds = $Builds; command = Get-Lite07Hash "$log/command.json"
                          stdout = Get-Lite07Hash "$log/stdout"; stderr = Get-Lite07Hash "$log/stderr" }
    if ($Audit) {
        $record.audit = Get-Lite07Hash "$log/audit.json"
        $record.events = Get-Lite07Hash "$log/events.jsonl"
    }
    $actions.Add($record)
    $text
}

function Get-BootProducts($Report, [string[]]$Names, [string]$Project) {
    if (!$Report.ok -or $Report.stage -cne 'complete' -or $Report.publication -cne 'published' -or
        $Report.version -ne 2 -or $Report.backend -cne 'selfhost' -or $Report.diagnostics.Count) {
        throw 'Incomplete build or diagnostics'
    }
    $rows = @($Report)
    if ($Report.Contains('outputs')) { $rows = @($Report.outputs) }
    if ($rows.Count -ne $Names.Count) { throw 'Wrong number of target rows' }
    $rootPath = [IO.Path]::GetFullPath((Join-Path $Project '.lite')) + '\'
    $expected = [ordered]@{exe='program.exe'; ir='program.ll'; object='program.obj'; map='program.map'; instances='instances.json'}
    $produced = [ordered]@{}
    foreach ($row in $rows) {
        $target = $row.target
        if ($Names -cnotcontains $target -or $produced.Contains($target)) { throw "Foreign or duplicate target $target" }
        if ($row.config.gc -or !$row.config.no_gc -or !$row.config.locked -or !$row.config.reproducible -or
            $row.config.profile -cne 'release' -or $row.config.optimize -cne 'speed' -or $row.config.debug -cne 'none' -or
            $row.config.linker -cne 'lld' -or $row.config.platform -cne 'windows-x64') { throw "Wrong configuration $target" }
        if ($row.artifacts.Count -ne $expected.Count -or $row.sha256.Count -ne $expected.Count -or
            $row.output -cne $row.artifacts.exe) { throw "Incomplete artifact mapping $target" }
        $product = [ordered]@{}
        foreach ($key in $expected.Keys) {
            $path = [IO.Path]::GetFullPath($row.artifacts[$key])
            if (!$path.StartsWith($rootPath,[StringComparison]::OrdinalIgnoreCase) -or
                [IO.Path]::GetFileName($path) -cne $expected[$key] -or
                [IO.Path]::GetDirectoryName($path) -cne [IO.Path]::GetDirectoryName($row.output)) {
                throw "Wrong artifact path $path"
            }
            Assert-BootFile $path $row.sha256[$key]
            $product[$key] = [ordered]@{file=$path; bytes=(Get-Item -LiteralPath $path).Length; sha256=$row.sha256[$key]}
        }
        $info = Get-Content -Raw -LiteralPath $row.artifacts.instances | ConvertFrom-Json -AsHashtable -Depth 64
        if (!$info.mir.verified -or $info.instances.Count -eq 0 -or $info.abi -cne $spec.abi) {
            throw "No verified MIR for $target"
        }
        $produced[$target] = $product
    }
    $produced
}

function Confirm-StageParent([string]$File, [string]$Expected) {
    Assert-BootFile $File $Expected
    $prior = Get-Content -Raw -LiteralPath $File | ConvertFrom-Json -AsHashtable -Depth 64
    $previous = if ($Stage -eq 'C2') { 'C1' } else { 'C2' }
    if ($prior.format -ne 2 -or $prior.version -cne $spec.version -or $prior.stage -cne $previous -or
        $prior.status -cne 'complete' -or $prior.targets.Count -ne $spec.targets.Count -or
        ($Audit -and !$prior.audit)) { throw "Expected a complete $previous build" }
    if ($Stage -notin 'Variant','Next' -and $prior.source -cne $ManifestHash) { throw 'Source identity changed' }
    if ($Stage -in 'Variant','Next' -and ($prior.source -ceq $ManifestHash -or $BaselineHash -cne $prior.source)) {
        throw 'Unapproved variant baseline'
    }
    foreach ($name in $spec.targets) {
        if ($prior.targets[$name].exe.sha256 -cne $prior.install["$name.exe"]) { throw "Parent target mismatch $name" }
    }
    if (!$spec.coreOnly) {
        foreach ($name in $spec.downstream) {
            if ($prior.clients[$name].exe.sha256 -cne $prior.install["$name.exe"]) { throw "Parent SDK mismatch $name" }
        }
    }
    $prior
}

function Test-BootPrograms($Install) {
    $probe = (New-Item -ItemType Directory -Path "$out/probe").FullName
    $body = 'int Main() { return 42; }' + [char]10
    [IO.File]::WriteAllText("$probe/main.lite",$body)
    foreach ($name in $spec.targets) {
        $app = "$out/install/$name.exe"
        $use = @{$app = $Install["$name.exe"]}
        $argv = @('--version')
        $stdin = ''
        if ($name -in 'lexer','parser') { $stdin = $body; $argv = @() }
        if ($name -in 'checker','resolver') {
            $argv = @('main.lite','--count-only')
            $use["$probe/main.lite"] = Get-Lite07Hash "$probe/main.lite"
        }
        $text = Invoke-StageCommand "probe-$name" $app $argv $probe $use -InputText $stdin
        if ($name -in 'lite','native') {
            if ($text -cne "$name $($spec.version)$([char]10)") { throw "Unexpected version from $name" }
        } elseif ($name -in 'checker','resolver') {
            $summary = $text | ConvertFrom-Json -AsHashtable
            if ($summary.event -cne 'Summary' -or $summary.errors -ne 0 -or $summary.truncated) { throw "$name failed its probe" }
        } elseif ($name -eq 'lexer') {
            if ($text -cnotmatch '"kind":"Digits","start":20,"end":22' -or $text -cnotmatch '"kind":"Eof"') {
                throw 'lexer failed its probe'
            }
        } elseif ($text -cnotmatch '"version":3' -or $text -cnotmatch 'Main') { throw 'parser failed its probe' }
    }
}

# New syntax is confined to clients compiled by this generation, with its
# own executable pair, runtime and standard library. Never reuse the parent lock.
function Build-BootClients($Install, $Order) {
    $tools = [IO.Path]::GetFullPath("$out/install/toolchain")
    $platformInputs = $systemInputs.Clone()
    foreach ($key in $Install.Keys) {
        if ($key.StartsWith('toolchain/')) { $platformInputs["$out/install/$key"] = $Install[$key] }
    }
    $compiler = [IO.Path]::GetFullPath("$out/install/lite.exe")
    $pair = @{lite=$Install['lite.exe']; native=$Install['native.exe']}
    $childLock = "$out/child.lock"
    $receipt.childLock = New-StageLock $initial $pair $childLock -Child
    $receipt.clients = [ordered]@{}
    $dir = (New-Item -ItemType Directory -Path "$out/clients/probe").FullName
    Copy-BootFile "$root/bootstrap/probe.lite" "$dir/main.lite" $spec.files['bootstrap/probe.lite']
    Copy-BootFile $childLock "$dir/lite.toolchain.lock" $receipt.childLock
    $programs = @{$compiler=$pair.lite; "$out/install/native.exe"=$pair.native}
    $files = $programs + @{"$dir/main.lite"=$spec.files['bootstrap/probe.lite']; "$dir/lite.toolchain.lock"=$receipt.childLock}
    $cmd = @('build','main.lite') + $flags
    $text = Invoke-StageCommand 'client-probe' $compiler $cmd $dir $files 1 @("$dir/main.lite","$dir/lite.toolchain.lock")
    $products = Get-BootProducts ($text | ConvertFrom-Json -AsHashtable -Depth 80) @('main') $dir
    $receipt.clients.probe = $products.main
    $exe = $products.main.exe
    $use = @{}
    $use[$exe.file] = $exe.sha256
    $stdout = Invoke-StageCommand 'run-client' $exe.file @() $dir $use -Expected 42
    if ($stdout.Length) { throw 'Unexpected client output' }
    if ($spec.coreOnly) { return }
    if (($spec.downstream -join ',') -cne 'bench,codec,runner') { throw 'Incomplete SDK target set' }
    $dir = (New-Item -ItemType Directory -Path "$out/clients/sdk").FullName
    $inputs = @{}
    foreach ($name in $Order) {
        if (!$name.StartsWith('sdk/')) { continue }
        $dst = Join-Path "$out/clients" $name
        Copy-BootFile "$root/$name" $dst $spec.files[$name]
        $inputs[$dst] = $spec.files[$name]
    }
    Copy-BootFile $childLock "$dir/lite.toolchain.lock" $receipt.childLock
    $inputs["$dir/lite.toolchain.lock"] = $receipt.childLock
    $cmd = @('build','--project','lite.toml','--all-targets','--jobs',"$Jobs") + $flags
    $text = Invoke-StageCommand 'client-sdk' $compiler $cmd $dir ($programs + $inputs) 3 @($inputs.Keys) -Workers $Jobs
    $products = Get-BootProducts ($text | ConvertFrom-Json -AsHashtable -Depth 80) $spec.downstream $dir
    foreach ($name in $spec.downstream) {
        $receipt.clients[$name] = $products[$name]
        $exe = $products[$name].exe
        $app = "$out/install/$name.exe"
        Copy-BootFile $exe.file $app $exe.sha256
        $Install["$name.exe"] = $exe.sha256
        if ($name -in 'runner','bench') {
            $binding = @("version=$($spec.version)","lite=$($pair.lite)","$name=$($exe.sha256)")
            [IO.File]::WriteAllText("$out/install/$name.txt", ($binding -join [char]10) + [char]10)
            $Install["$name.txt"] = Get-Lite07Hash "$out/install/$name.txt"
        }
        $text = Invoke-StageCommand "probe-$name" $app @('--version') $dir @{$app=$exe.sha256}
        if ($text -cne "$name $($spec.version)$([char]10)") { throw "Wrong downstream version $name" }
    }
}
