param(
    [Parameter(Mandatory = $true)][string]$InstallRoot,
    [Parameter(Mandatory = $true)][string]$ProductId,
    [Parameter(Mandatory = $true)][string]$StartMenuRoot,
    [Parameter(Mandatory = $true)][string]$UninstallKeyName,
    [switch]$SkipRegistryForTest
)

$ErrorActionPreference = 'Stop'
$knownProducts = @{'FilesMate.TestBeta.StartupP0'='FilesMate Startup P0';'FilesMate.TestBeta.Latest'='FilesMate Test Beta'}
$markerName = '.filesmate-test-beta-owner.json'
$registryPath = 'Registry::HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Uninstall\' + $UninstallKeyName
$moved = New-Object 'System.Collections.Generic.List[object]'
$appLinkBackup = $null
$uninstallLinkBackup = $null
$registryExisted = $false
$registrySnapshot = @{}
$registryKinds = @{}
$integrationChanged = $false

function Get-FullPath([string]$Path) {
    $full = [IO.Path]::GetFullPath($Path)
    $root = [IO.Path]::GetPathRoot($full)
    if ($full.Length -gt $root.Length) { return $full.TrimEnd([char[]]@([char]92, [char]47)) }
    return $full
}

function Test-SameOrChild([string]$Candidate, [string]$Root) {
    $candidateFull = Get-FullPath $Candidate
    $rootFull = Get-FullPath $Root
    return $candidateFull.Equals($rootFull, [StringComparison]::OrdinalIgnoreCase) -or
        $candidateFull.StartsWith(($rootFull.TrimEnd([char]92) + [char]92), [StringComparison]::OrdinalIgnoreCase)
}

function Assert-NoReparse([string]$Path) {
    $full = [IO.Path]::GetFullPath($Path)
    $root = [IO.Path]::GetPathRoot($full)
    $current = $root
    $parts = $full.Substring($root.Length).Split([char[]]@([char]92, [char]47), [StringSplitOptions]::RemoveEmptyEntries)
    foreach ($part in $parts) {
        $current = Join-Path $current $part
        if (Test-Path -LiteralPath $current) {
            $item = Get-Item -LiteralPath $current -Force
            if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw ('Reparse point in uninstall path: ' + $current) }
        }
    }
}

function Assert-SafeRelativePath([string]$Relative) {
    if ([string]::IsNullOrWhiteSpace($Relative) -or $Relative.Length -gt 240 -or
        [IO.Path]::IsPathRooted($Relative) -or $Relative.Contains('\') -or $Relative.Contains(':') -or $Relative.StartsWith('/')) {
        throw ('Unsafe owner-marker path: ' + $Relative)
    }
    $parts = $Relative.Split('/')
    foreach ($part in $parts) {
        if (!$part -or $part -eq '.' -or $part -eq '..' -or $part.EndsWith('.') -or $part.EndsWith(' ')) {
            throw ('Unsafe owner-marker path segment: ' + $Relative)
        }
        if ($part -match '[<>"|?*\x00-\x1f]') { throw ('Invalid owner-marker path: ' + $Relative) }
        $baseName = ($part.Split('.')[0]).TrimEnd([char[]]@(' ', '.')).ToUpperInvariant()
        if ($baseName -in @('CON', 'PRN', 'AUX', 'NUL', 'CLOCK$', 'COM1', 'COM2', 'COM3', 'COM4', 'COM5', 'COM6', 'COM7', 'COM8', 'COM9', 'LPT1', 'LPT2', 'LPT3', 'LPT4', 'LPT5', 'LPT6', 'LPT7', 'LPT8', 'LPT9')) {
            throw ('Reserved Windows name in owner marker: ' + $Relative)
        }
    }
    if ($Relative.Equals($markerName, [StringComparison]::OrdinalIgnoreCase) -or
        $Relative.StartsWith(($markerName + '/'), [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Owner marker cannot own itself.'
    }
}

function Get-Sha256([string]$Path) {
    $algorithm = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($Path)
    try { return ([BitConverter]::ToString($algorithm.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() }
    finally { $stream.Dispose(); $algorithm.Dispose() }
}

function Get-ShortcutData([string]$Path) {
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $null
    try {
        $shortcut = $shell.CreateShortcut($Path)
        return @{ TargetPath = [string]$shortcut.TargetPath; Arguments = [string]$shortcut.Arguments }
    }
    finally {
        if ($shortcut -and [Runtime.InteropServices.Marshal]::IsComObject($shortcut)) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($shortcut) }
        if ($shell -and [Runtime.InteropServices.Marshal]::IsComObject($shell)) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($shell) }
    }
}

function Restore-Registry {
    if ($SkipRegistryForTest) { return }
    if (!$integrationChanged) { return }
    if (!$registryExisted) {
        if (Test-Path -LiteralPath $registryPath) {
            $current = Get-ItemProperty -LiteralPath $registryPath -ErrorAction SilentlyContinue
            if ($current -and $current.InstallLocation -and (Get-FullPath ([string]$current.InstallLocation)).Equals($target, [StringComparison]::OrdinalIgnoreCase)) {
                Remove-Item -LiteralPath $registryPath -Recurse -Force
            }
        }
        return
    }
    New-Item -Path $registryPath -Force | Out-Null
    $currentKey = Get-Item -LiteralPath $registryPath
    foreach ($name in @($currentKey.GetValueNames())) { Remove-ItemProperty -LiteralPath $registryPath -Name $name -ErrorAction SilentlyContinue }
    foreach ($name in $registrySnapshot.Keys) {
        New-ItemProperty -LiteralPath $registryPath -Name $name -Value $registrySnapshot[$name] -PropertyType $registryKinds[$name] -Force | Out-Null
    }
}

try {
    if (-not $knownProducts.ContainsKey($ProductId)) { throw 'Product ID does not match this uninstall script.' }; $displayName=$knownProducts[$ProductId]
    if ($UninstallKeyName -notmatch '^[A-Za-z0-9._-]+$') { throw 'Invalid uninstall registration key.' }
    $target = Get-FullPath $InstallRoot
    $targetRoot = [IO.Path]::GetPathRoot($target)
    if ($target.Length -le 3 -or $target.Equals($targetRoot, [StringComparison]::OrdinalIgnoreCase)) { throw 'Refusing to uninstall from a volume root.' }
    if (!(Test-Path -LiteralPath $target -PathType Container)) { throw 'Install folder is missing.' }
    Assert-NoReparse $target
    $startMenu = Get-FullPath $StartMenuRoot
    Assert-NoReparse $startMenu
    if ((Test-SameOrChild $startMenu $target) -or (Test-SameOrChild $target $startMenu)) { throw 'Start Menu and install folders must be separate.' }

    $markerPath = Join-Path $target $markerName
    if (!(Test-Path -LiteralPath $markerPath -PathType Leaf)) { throw 'Install ownership marker is missing.' }
    Assert-NoReparse $markerPath
    $marker = Get-Content -LiteralPath $markerPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($marker.schema -ne 2 -or $marker.product_id -ne $ProductId -or
        !(Get-FullPath ([string]$marker.install_root)).Equals($target, [StringComparison]::OrdinalIgnoreCase) -or
        @($marker.files).Count -gt 10000) { throw 'Install ownership marker does not match this product and folder.' }
    $profile = Get-FullPath ([string]$marker.profile_root)
    if ((Test-SameOrChild $profile $target) -or (Test-SameOrChild $target $profile)) { throw 'Saved profile path overlaps the install folder.' }

    $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
    $owned = New-Object 'System.Collections.Generic.List[object]'
    foreach ($record in @($marker.files)) {
        Assert-SafeRelativePath ([string]$record.path)
        if (!$seen.Add([string]$record.path)) { throw ('Duplicate file in owner marker: ' + $record.path) }
        if ([string]$record.sha256 -notmatch '^[A-Fa-f0-9]{64}$') { throw ('Invalid file hash in owner marker: ' + $record.path) }
        $relative = ([string]$record.path).Replace('/', [string][char]92)
        $destination = [IO.Path]::GetFullPath((Join-Path $target $relative))
        if (!(Test-SameOrChild $destination $target) -or $destination.Equals($target, [StringComparison]::OrdinalIgnoreCase)) { throw ('Owner path escapes install folder: ' + $record.path) }
        Assert-NoReparse $destination
        if (!(Test-Path -LiteralPath $destination -PathType Leaf)) { throw ('Owned file is missing; refusing partial uninstall: ' + $record.path) }
        if ((Get-Sha256 $destination) -ne ([string]$record.sha256).ToLowerInvariant()) { throw ('Owned file changed; refusing to delete it: ' + $record.path) }
        $owned.Add(@{ Relative = $relative; Path = $destination })
    }
    foreach ($relative in $seen) {
        $parts = $relative.Split('/')
        $prefix = ''
        for ($i = 0; $i -lt ($parts.Length - 1); $i++) {
            if ($prefix) { $prefix += '/' }
            $prefix += $parts[$i]
            if ($seen.Contains($prefix)) { throw ('Owner marker has a file/directory conflict: ' + $prefix) }
        }
    }

    $apps = @((Join-Path $target 'filesmate_rust.exe'), (Join-Path $target 'filesmate-rust.exe'))
    foreach ($process in @(Get-Process -Name 'filesmate_rust','filesmate-rust' -ErrorAction SilentlyContinue)) {
        try {
            if (@($apps | Where-Object { [IO.Path]::GetFullPath($process.Path).Equals($_, [StringComparison]::OrdinalIgnoreCase) }).Count -ne 0) {
                throw ('Close FilesMate Startup P0 process PID ' + $process.Id + ' before uninstalling.')
            }
        }
        catch { if ($_.Exception.Message.StartsWith('Close FilesMate Startup P0 process')) { throw } }
    }

    if (!$SkipRegistryForTest -and (Test-Path -LiteralPath $registryPath)) {
        $reg = Get-ItemProperty -LiteralPath $registryPath
        if (!$reg.InstallLocation -or !(Get-FullPath ([string]$reg.InstallLocation)).Equals($target, [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Uninstall registration points to a different install folder.'
        }
        $key = Get-Item -LiteralPath $registryPath
        $registryExisted = $true
        foreach ($name in $key.GetValueNames()) {
            $registrySnapshot[$name] = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            $registryKinds[$name] = $key.GetValueKind($name).ToString()
        }
    }

    $appShortcut = Join-Path $startMenu ($displayName+'.lnk')
    $uninstallShortcut = Join-Path $startMenu ('Uninstall '+$displayName+'.lnk')
    if (Test-Path -LiteralPath $appShortcut -PathType Leaf) { $appLinkBackup = [IO.File]::ReadAllBytes($appShortcut) }
    if (Test-Path -LiteralPath $uninstallShortcut -PathType Leaf) { $uninstallLinkBackup = [IO.File]::ReadAllBytes($uninstallShortcut) }

    $launcher = Join-Path $target 'Launch-FilesMate-Test-Beta.cmd'
    $powershell = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $removeAppLink = $false
    $removeUninstallLink = $false
    if (Test-Path -LiteralPath $appShortcut -PathType Leaf) {
        $link = Get-ShortcutData $appShortcut
        $removeAppLink = $link.TargetPath -and ([IO.Path]::GetFullPath($link.TargetPath).Equals($launcher, [StringComparison]::OrdinalIgnoreCase) -or [IO.Path]::GetFullPath($link.TargetPath).Equals((Join-Path $target 'filesmate-rust.exe'), [StringComparison]::OrdinalIgnoreCase))
    }
    if (Test-Path -LiteralPath $uninstallShortcut -PathType Leaf) {
        $link = Get-ShortcutData $uninstallShortcut
        $removeUninstallLink = $link.TargetPath -and [IO.Path]::GetFullPath($link.TargetPath).Equals($powershell, [StringComparison]::OrdinalIgnoreCase) -and
            $link.Arguments.IndexOf((Join-Path $target 'Uninstall-FilesMate-Test-Beta.ps1'), [StringComparison]::OrdinalIgnoreCase) -ge 0
    }

    if (!$SkipRegistryForTest -and $seen.Contains('filesmate-rust.exe')) {
        $cleanup = Start-Process -FilePath (Join-Path $target 'filesmate-rust.exe') -ArgumentList '--restore-default-folders' -WindowStyle Hidden -Wait -PassThru
        if ($cleanup.ExitCode -ne 0) { throw 'Unable to restore the previous folder handler before uninstalling.' }
    }

    $quarantine = Join-Path $target ('.FilesMate-Uninstall-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $quarantine | Out-Null
    Assert-NoReparse $quarantine
    try {
        foreach ($record in $owned) {
            $quarantined = [IO.Path]::GetFullPath((Join-Path $quarantine $record.Relative))
            $quarantinePrefix = $quarantine.TrimEnd([char]92) + [char]92
            if (!$quarantined.StartsWith($quarantinePrefix, [StringComparison]::OrdinalIgnoreCase)) { throw 'Quarantine path escaped.' }
            [IO.Directory]::CreateDirectory((Split-Path -Parent $quarantined)) | Out-Null
            [IO.File]::Move($record.Path, $quarantined)
            $moved.Add(@{ Source = $record.Path; Quarantined = $quarantined })
        }
        $quarantinedMarker = Join-Path $quarantine $markerName
        [IO.File]::Move($markerPath, $quarantinedMarker)
        $moved.Add(@{ Source = $markerPath; Quarantined = $quarantinedMarker })

        $integrationChanged = $true
        if ($removeAppLink) { Remove-Item -LiteralPath $appShortcut -Force }
        if ($removeUninstallLink) { Remove-Item -LiteralPath $uninstallShortcut -Force }
        if (!$SkipRegistryForTest -and $registryExisted) { Remove-Item -LiteralPath $registryPath -Recurse -Force }

        Remove-Item -LiteralPath $quarantine -Recurse -Force
        $moved.Clear()
        $integrationChanged = $false

        Set-Location -LiteralPath (Split-Path -Parent $target)

        $directories = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
        foreach ($record in $owned) {
            $directory = Split-Path -Parent $record.Path
            while ($directory -and (Test-SameOrChild $directory $target) -and !$directory.Equals($target, [StringComparison]::OrdinalIgnoreCase)) {
                [void]$directories.Add($directory)
                $directory = Split-Path -Parent $directory
            }
        }
        foreach ($directory in @($directories | Sort-Object Length -Descending)) {
            if (Test-Path -LiteralPath $directory -PathType Container) {
                if (@(Get-ChildItem -LiteralPath $directory -Force).Count -eq 0) { Remove-Item -LiteralPath $directory -Force }
            }
        }
        if (Test-Path -LiteralPath $startMenu -PathType Container) {
            if (@(Get-ChildItem -LiteralPath $startMenu -Force).Count -eq 0) { Remove-Item -LiteralPath $startMenu -Force }
        }
        if (@(Get-ChildItem -LiteralPath $target -Force).Count -eq 0) { Remove-Item -LiteralPath $target -Force }
        Write-Output ('FilesMate Startup P0 uninstalled. Profile preserved at ' + $profile)
    }
    catch {
        $failure = $_
        if ($integrationChanged) {
            try {
                if ($null -ne $appLinkBackup) { [IO.File]::WriteAllBytes($appShortcut, $appLinkBackup) }
                if ($null -ne $uninstallLinkBackup) { [IO.File]::WriteAllBytes($uninstallShortcut, $uninstallLinkBackup) }
                Restore-Registry
            }
            catch { Write-Warning -WarningAction Continue ('Integration rollback failed: ' + $_.Exception.Message) }
        }
        $filesRestored = $true
        for ($i = $moved.Count - 1; $i -ge 0; $i--) {
            $item = $moved[$i]
            try {
                if (!(Test-Path -LiteralPath $item.Quarantined -PathType Leaf)) { throw ('Quarantined file is missing: ' + $item.Quarantined) }
                [IO.Directory]::CreateDirectory((Split-Path -Parent $item.Source)) | Out-Null
                if (Test-Path -LiteralPath $item.Source) { throw ('Refusing to overwrite a path during uninstall rollback: ' + $item.Source) }
                [IO.File]::Move($item.Quarantined, $item.Source)
            }
            catch {
                $filesRestored = $false
                Write-Warning -WarningAction Continue ('File rollback failed; recovery content retained at ' + $quarantine + ': ' + $_.Exception.Message)
            }
        }
        if ($filesRestored) {
            try {
                if (Test-Path -LiteralPath $quarantine) { Remove-Item -LiteralPath $quarantine -Recurse -Force -ErrorAction Stop }
            }
            catch { Write-Warning -WarningAction Continue ('Owned quarantine cleanup failed at ' + $quarantine + ': ' + $_.Exception.Message) }
        }
        throw $failure
    }
}
catch {
    Write-Error $_.Exception.Message
    exit 1
}
