# Installs (or updates) Noir Receiver from the latest GitHub release:
#
#   irm https://raw.githubusercontent.com/arsentsn/noir-receiver/main/windows/install.ps1 | iex
#
# Why a script as well as a download: the app is not signed with a paid certificate, and
# SmartScreen warns about an unsigned app that a browser downloaded. The warning keys on a mark
# browsers attach to the file; a file fetched here carries none. Nothing is switched off.
#
# Installs for this user only, so it never asks for an administrator. $env:NOIR_RECEIVER_URL
# points it at another .exe (a test build).

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'  # its progress bar slows the download many times over

    $url = $env:NOIR_RECEIVER_URL
    if (-not $url) {
        $url = 'https://github.com/arsentsn/noir-receiver/releases/latest/download/Noir-Receiver.exe'
    }
    if ([Environment]::OSVersion.Version.Build -lt 17763) {
        throw 'Noir Receiver needs Windows 10 version 1809 or later.'
    }

    $folder = Join-Path $env:LOCALAPPDATA 'Programs\Noir Receiver'
    $exe = Join-Path $folder 'Noir Receiver.exe'
    New-Item -ItemType Directory -Force $folder | Out-Null

    Write-Host 'Downloading Noir Receiver...'
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $new = "$exe.new"
    Invoke-WebRequest -UseBasicParsing $url -OutFile $new
    $head = [IO.File]::ReadAllBytes($new)[0..1]
    if ($head[0] -ne 0x4D -or $head[1] -ne 0x5A) {
        Remove-Item $new
        throw "The download is not a Windows app ($url)."
    }

    # A running app cannot be replaced. Only the installed copy is stopped.
    Get-Process 'Noir Receiver' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $exe } |
        ForEach-Object { $_ | Stop-Process -Force; $_.WaitForExit(5000) | Out-Null }
    Move-Item -Force $new $exe

    # Also what gives the app its name on Windows' media card.
    $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Noir Receiver.lnk'
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    $link.TargetPath = $exe
    $link.WorkingDirectory = $folder
    $link.Save()

    Start-Process $exe
    $version = (Get-Item $exe).VersionInfo.ProductVersion
    Write-Host "Installed Noir Receiver $version. It lives by the clock; Windows may tuck it behind the ^ arrow."
    Write-Host 'If Windows asks about the firewall, tick Private networks and click Allow.'
}
