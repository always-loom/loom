[CmdletBinding()]
[Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSAvoidUsingWriteHost','', Justification = 'Terminal UI must stay out of the JSON success stream.')]
param(
    [string]$Version = $env:NONIUS_VERSION,
    [string]$InstallDir = $env:NONIUS_INSTALL_DIR,
    [string]$ReleaseDirectory = $env:NONIUS_RELEASE_DIR,
    [switch]$NoModifyPath,
    [switch]$Uninstall,
    [switch]$Purge,
    [switch]$DryRun,
    [switch]$Force,
    [switch]$Yes,
    [switch]$NonInteractive,
    [switch]$Plain,
    [Alias('NoSetup')][switch]$SkipSetup,
    [switch]$Json,
    [switch]$Help
)

# Lingkup terpisah menjaga preferensi sesi pengguna saat skrip dipanggil via irm | iex.
& {
    param($Options, $Requested, $Bin, $LocalRelease, $Detailed)

    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'
    $originalTls = [Net.ServicePointManager]::SecurityProtocol
    $releaseDefault = 'https://github.com/koff1ee/nonius/releases'
    $releaseBase = if ($env:NONIUS_RELEASE_BASE) { $env:NONIUS_RELEASE_BASE.TrimEnd('/') } else { $releaseDefault }
    $locale = if ($env:LC_ALL) { $env:LC_ALL } else { $env:LANG }
    $indonesian = $locale -match '^id(?:$|[_\.-])'

    $messages = @{
        Title = @('Nonius Installer', 'Instalator Nonius')
        Tagline = @('AI coding agent for your terminal', 'Agent coding AI untuk terminal Anda')
        Platform = @('Detected', 'Terdeteksi')
        Resolve = @('Resolving release', 'Mencari rilis')
        Location = @('Install directory', 'Lokasi pemasangan')
        Path = @('Add to Windows user PATH? [Y/n]', 'Tambahkan ke PATH pengguna Windows? [Y/n]')
        Download = @('Downloading', 'Mengunduh')
        Verified = @('SHA-256 checksum verified', 'Checksum SHA-256 cocok')
        Installed = @('Installed', 'Terpasang')
        Current = @('Already installed', 'Sudah terpasang')
        Removed = @('Uninstalled', 'Dicopot')
        Dry = @('Dry run', 'Simulasi')
        PlatformError = @('Use PowerShell on Windows x64 or ARM64. On Linux or macOS use install.sh.', 'Gunakan PowerShell pada Windows x64 atau ARM64. Di Linux atau macOS, gunakan install.sh.')
        Args = @('Invalid version or argument. Run install.ps1 -Help.', 'Versi atau argumen salah. Jalankan install.ps1 -Help.')
        Network = @('The release could not be downloaded. It may not be published yet. Check Releases, version, and your HTTPS proxy.', 'Rilis gagal diunduh atau belum tersedia. Periksa Releases, versi, dan proxy HTTPS.')
        Hash = @('Release checksum is missing, ambiguous, or incorrect. Download again from GitHub Releases.', 'Checksum rilis hilang, ambigu, atau salah. Unduh ulang dari GitHub Releases.')
        Archive = @('The archive is invalid. Download again from GitHub Releases.', 'Arsip tidak valid. Unduh ulang dari GitHub Releases.')
        Binary = @('Nonius cannot report the expected version. Check the target and Windows execution policy.', 'Nonius gagal melaporkan versi yang diharapkan. Periksa target dan kebijakan eksekusi Windows.')
        Write = @('Cannot write or remove files. Check directory permissions and close running Nonius processes.', 'Berkas gagal ditulis atau dihapus. Periksa izin direktori dan tutup proses Nonius.')
        Purge = @('Permanently remove Nonius data', 'Hapus permanen data Nonius')
        Confirm = @('Use -Yes to confirm data removal without a terminal.', 'Gunakan -Yes untuk mengonfirmasi penghapusan data tanpa terminal.')
        Unsafe = @('Choose a Nonius data directory below your profile or a dedicated absolute directory.', 'Pilih direktori data Nonius di bawah profil Anda atau direktori absolut khusus.')
        Manual = @('Manage this entry in your Windows user PATH manually', 'Atur entri ini dalam PATH pengguna Windows secara manual')
        Terminal = @('Open a new terminal to use the updated PATH.', 'Buka terminal baru untuk memakai PATH yang diperbarui.')
        Setup = @('Run the setup wizard now? [Y/n]', 'Jalankan wizard konfigurasi sekarang? [Y/n]')
        SetupFailed = @('Setup ended early. Run nonius setup to try again.', 'Wizard berhenti. Jalankan nonius setup untuk mencoba lagi.')
        Next = @('Next', 'Langkah berikutnya')
    }

    function Get-Message([string]$Key) { $messages[$Key][[int]$indonesian] }

    function Write-Step([string]$Value) {
        Write-Host $Value
        if ($logPath) {
            try { Add-Content -LiteralPath $logPath -Value $Value -Encoding UTF8 } catch { Write-Verbose $_.Exception.Message }
        }
    }

    function Read-YesNo([string]$Question, [bool]$DefaultYes) {
        $answer = Read-Host $Question
        ($answer -match '^(y|yes|ya)$') -or ($DefaultYes -and [string]::IsNullOrWhiteSpace($answer))
    }

    function Get-Target {
        if ($env:OS -ne 'Windows_NT') { throw (Get-Message PlatformError) }
        $architecture = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
        if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { $architecture = 'ARM64' }
        try {
            if ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64') { $architecture = 'ARM64' }
        } catch { Write-Verbose $_.Exception.Message }
        switch ($architecture) {
            { $_ -in ('AMD64', 'X64') } { 'x86_64-pc-windows-msvc' }
            'ARM64' { 'aarch64-pc-windows-msvc' }
            default { throw (Get-Message PlatformError) }
        }
    }

    function Get-ReleaseFile([string]$Base, [string]$Name, [string]$Output, [bool]$ShowProgress) {
        if ($LocalRelease) {
            Copy-Item -LiteralPath (Join-Path $LocalRelease $Name) -Destination $Output
            return
        }

        $uri = [uri]::new("$Base/$Name")
        for ($attempt = 0; $attempt -lt 4; $attempt++) {
            try {
                for ($hop = 0; $hop -lt 10; $hop++) {
                    if ($uri.Scheme -ne 'https' -or $uri.UserInfo) { throw (Get-Message Network) }
                    $response = $client.GetAsync($uri, [Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
                    try {
                        if ([int]$response.StatusCode -in (301, 302, 303, 307, 308)) {
                            $uri = [uri]::new($uri, $response.Headers.Location)
                            continue
                        }
                        if ([int]$response.StatusCode -eq 404) { break }
                        $null = $response.EnsureSuccessStatusCode()
                        $length = $response.Content.Headers.ContentLength
                        $inputStream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
                        try {
                            $outputStream = [IO.File]::Create($Output)
                            try {
                                $buffer = [byte[]]::new(65536)
                                $received = 0L
                                while (($count = $inputStream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                                    $outputStream.Write($buffer, 0, $count)
                                    $received += $count
                                    if ($ShowProgress -and $length -gt 0) {
                                        $text = '{0:N1}/{1:N1} MB' -f ($received / 1MB), ($length / 1MB)
                                        Write-Progress -Activity (Get-Message Download) -Status $text -PercentComplete ([Math]::Min(100, [int](100 * $received / $length)))
                                    }
                                }
                                if ($null -ne $length -and $received -ne $length) { throw (Get-Message Network) }
                            } finally { $outputStream.Dispose() }
                        } finally { $inputStream.Dispose() }
                        return
                    } finally { $response.Dispose() }
                }
                break
            } catch {
                if ($Detailed) { Write-Host $_.Exception.GetType().Name }
                if ($attempt -ge 3) { break }
                Start-Sleep -Seconds ($attempt + 1)
                $uri = [uri]::new("$Base/$Name")
            } finally {
                if ($ShowProgress) { Write-Progress -Activity (Get-Message Download) -Completed }
            }
        }
        throw (Get-Message Network)
    }

    function Get-ReleaseAsset([string]$Manifest, [string]$Target, [string]$Wanted) {
        $pattern = '^(?<hash>[a-fA-F0-9]{64})\s+\*?(?<name>nonius-(?<version>' +
            $versionPattern + ')-' + [regex]::Escape($Target) + '\.zip)$'
        $matchesFound = @(
            foreach ($line in Get-Content -LiteralPath $Manifest) {
                $item = [regex]::Match($line, $pattern)
                if ($item.Success -and ($Wanted -eq 'latest' -or $item.Groups['version'].Value -ceq $Wanted)) { $item }
            }
        )
        if ($matchesFound.Count -ne 1) { throw (Get-Message Hash) }
        $selected = $matchesFound[0]
        @{
            Version = $selected.Groups['version'].Value
            Name = $selected.Groups['name'].Value
            Hash = $selected.Groups['hash'].Value
        }
    }

    function Update-UserPath {
        [CmdletBinding(SupportsShouldProcess)]
        param([string]$Entry, [bool]$Add)

        if (-not $PSCmdlet.ShouldProcess($Entry, 'Update Windows user PATH')) { return }
        $current = [Environment]::GetEnvironmentVariable('Path', 'User')
        $rest = @($current -split ';' | Where-Object {
            $_ -and [Environment]::ExpandEnvironmentVariables($_).TrimEnd('\') -ne $Entry.TrimEnd('\')
        })
        if ($Add) { $rest = @($Entry) + $rest }
        $updated = $rest -join ';'
        # .NET siarkan WM_SETTINGCHANGE untuk target User.
        if ($current -ne $updated) { [Environment]::SetEnvironmentVariable('Path', $updated, 'User') }
        $processRest = @($env:Path -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $Entry.TrimEnd('\') })
        if ($Add) { $processRest = @($Entry) + $processRest }
        $env:Path = $processRest -join ';'
    }

    function Get-InstalledVersion([string]$File, [string]$Expected) {
        if (-not (Test-Path -LiteralPath $File -PathType Leaf)) { return }
        try {
            $output = & $File --version 2>$null
            if ($LASTEXITCODE -eq 0 -and "$output" -cmatch ('^nonius ' + [regex]::Escape($Expected) + '(?: |$)')) { "$output" }
        } catch { Write-Verbose $_.Exception.Message }
    }

    function Get-Sha256([string]$File) {
        $stream = [IO.File]::OpenRead($File)
        $sha = [Security.Cryptography.SHA256]::Create()
        try { [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '').ToLowerInvariant() }
        finally {
            $sha.Dispose()
            $stream.Dispose()
        }
    }

    function Move-InstalledBinary([string]$Source, [string]$Destination) {
        if (-not (Test-Path -LiteralPath $Destination)) {
            [IO.File]::Move($Source, $Destination)
            return
        }
        $backup = Join-Path $Bin ('.nonius-old-' + [guid]::NewGuid() + '.exe')
        try {
            [IO.File]::Replace($Source, $Destination, $backup)
            Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
        } catch [IO.IOException] {
            Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
            [IO.File]::Move($Destination, $backup)
            try { [IO.File]::Move($Source, $Destination) } catch {
                if (-not (Test-Path -LiteralPath $Destination)) { [IO.File]::Move($backup, $Destination) }
                throw
            }
            Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
        }
    }

    $stage = 'arguments'
    $outcome = 'error'
    $target = $null
    $resolved = $null
    $destination = $null
    $logPath = $null
    $staged = $null
    $tempDir = $null
    $handler = $null
    $client = $null
    $versionPattern = '(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?'
    $interactive = -not ($Options.NonInteractive -or $Options.Plain -or $Options.Json -or $env:NONIUS_NONINTERACTIVE -eq '1' -or
        $null -ne [Environment]::GetEnvironmentVariable('CI') -or $env:TERM -eq 'dumb' -or [Console]::IsInputRedirected -or [Console]::IsOutputRedirected)
    $changePath = -not ($Options.NoModifyPath -or $env:NONIUS_NO_MODIFY_PATH -eq '1')
    $runSetup = -not ($Options.SkipSetup -or $env:NONIUS_SKIP_SETUP -eq '1')
    $ok = '[ok]'
    $warn = '[!]'
    if ($interactive -and $locale -match 'utf-?8') { $ok = [string][char]0x2713; $warn = '!' }

    try {
        if ($Options.Help) {
            Write-Host 'install.ps1 [-Version X.Y.Z] [-InstallDir DIR] [-NoModifyPath] [-Yes] [-NonInteractive]'
            Write-Host '            [-DryRun] [-Force] [-Uninstall [-Purge]] [-Plain] [-SkipSetup] [-Verbose] [-Json]'
            $stage = $null
            $outcome = 'help'
            return
        }
        if (-not $Requested) { $Requested = 'latest' }
        $Requested = $Requested -creplace '^v', ''
        if (($Requested -cne 'latest' -and $Requested -cnotmatch ('^' + $versionPattern + '$')) -or
            ($Options.Purge -and -not $Options.Uninstall) -or $releaseBase -notmatch '^https://[^/]+') { throw (Get-Message Args) }

        $stage = 'platform'
        $target = Get-Target
        $stage = 'location'
        if (-not $env:USERPROFILE) { throw (Get-Message Unsafe) }
        $noniusHome = if ($env:NONIUS_HOME) { [IO.Path]::GetFullPath($env:NONIUS_HOME) } else { Join-Path $env:USERPROFILE '.nonius' }
        if (-not $Bin -and $env:NONIUS_INSTALL_ROOT) { $Bin = Join-Path $env:NONIUS_INSTALL_ROOT 'bin' }
        if (-not $Bin) { $Bin = Join-Path $noniusHome 'bin' }
        $Bin = [IO.Path]::GetFullPath($Bin)
        if ($Bin -match '[;\x00-\x1f]') { throw (Get-Message Unsafe) }
        $destination = Join-Path $Bin 'nonius.exe'
        $manifestBase = if ($Requested -eq 'latest') { "$releaseBase/latest/download" } else { "$releaseBase/download/v$Requested" }

        if ($interactive -and $Host.UI.RawUI.WindowSize.Width -ge 60) {
            Write-Host ('+' + ('-' * 58) + '+')
            Write-Host ('| {0,-56} |' -f (Get-Message Title))
            Write-Host ('| {0,-56} |' -f (Get-Message Tagline))
            Write-Host ('+' + ('-' * 58) + '+')
        } else {
            Write-Step (Get-Message Title)
            Write-Step (Get-Message Tagline)
        }
        Write-Step "[1/5] $ok $(Get-Message Platform) $target"

        if ($Options.DryRun) {
            $resolved = $Requested
            Write-Step "$(Get-Message Dry) $destination"
            if (-not $Options.Uninstall) { Write-Step "$manifestBase/SHA256SUMS" }
            if ($Options.Purge) { Write-Step "$(Get-Message Purge) $noniusHome" }
            $stage = $null
            $outcome = 'dry-run'
            return
        }

        if ($Options.Uninstall) {
            if ($Options.Purge) {
                $full = $noniusHome.TrimEnd('\', '/')
                $userProfileDir = [IO.Path]::GetFullPath($env:USERPROFILE).TrimEnd('\', '/')
                if ($full -eq [IO.Path]::GetPathRoot($noniusHome).TrimEnd('\', '/') -or
                    ($userProfileDir + '\').StartsWith($full + '\', [StringComparison]::OrdinalIgnoreCase) -or
                    ((Test-Path -LiteralPath $noniusHome) -and (Get-Item -LiteralPath $noniusHome).Attributes.HasFlag([IO.FileAttributes]::ReparsePoint))) {
                    throw (Get-Message Unsafe)
                }
                if (-not $Options.Yes) {
                    if (-not $interactive) { throw (Get-Message Confirm) }
                    if (-not (Read-YesNo "$(Get-Message Purge) $noniusHome`? [y/N]" $false)) {
                        $stage = $null
                        $outcome = 'cancelled'
                        return
                    }
                }
            }
            if (Test-Path -LiteralPath $destination -PathType Leaf) { Remove-Item -LiteralPath $destination -Force }
            if ($changePath) {
                try { Update-UserPath $Bin $false } catch { Write-Step "$warn $(Get-Message Manual) $Bin" }
            }
            if ($Options.Purge -and (Test-Path -LiteralPath $noniusHome)) {
                Remove-Item -LiteralPath $noniusHome -Recurse -Force
            }
            Write-Step "$ok $(Get-Message Removed) $destination"
            $stage = $null
            $outcome = 'uninstalled'
            return
        }

        $logDir = Join-Path $noniusHome 'logs'
        [void][IO.Directory]::CreateDirectory($logDir)
        $logPath = Join-Path $logDir 'install.log'
        Add-Content -LiteralPath $logPath -Encoding UTF8 -Value "[1/5] $ok $target"
        $tempDir = Join-Path ([IO.Path]::GetTempPath()) ('nonius-install-' + [guid]::NewGuid())
        [void][IO.Directory]::CreateDirectory($tempDir)
        if (-not $LocalRelease) {
            Add-Type -AssemblyName System.Net.Http
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
            $handler = [Net.Http.HttpClientHandler]::new()
            $handler.AllowAutoRedirect = $false
            if ($PSVersionTable.PSEdition -eq 'Core') {
                $handler.SslProtocols = [Security.Authentication.SslProtocols]::Tls12 -bor [Security.Authentication.SslProtocols]::Tls13
            } elseif ($env:HTTPS_PROXY) {
                $handler.Proxy = [Net.WebProxy]::new($env:HTTPS_PROXY)
            }
            $client = [Net.Http.HttpClient]::new($handler)
            $client.Timeout = [TimeSpan]::FromMinutes(5)
        }

        $stage = 'release'
        Write-Step "[2/5] $(Get-Message Resolve) $Requested"
        $manifest = Join-Path $tempDir 'SHA256SUMS'
        Get-ReleaseFile $manifestBase 'SHA256SUMS' $manifest $false
        $asset = Get-ReleaseAsset $manifest $target $Requested
        $resolved = $asset.Version
        Write-Step "[2/5] $ok v$resolved"

        $stage = 'location'
        if ($interactive -and -not $Options.Yes) {
            $answer = Read-Host "[3/5] $(Get-Message Location) [$Bin]"
            if ($answer) {
                $Bin = [IO.Path]::GetFullPath($answer)
                if ($Bin -match '[;\x00-\x1f]') { throw (Get-Message Unsafe) }
                $destination = Join-Path $Bin 'nonius.exe'
            }
            if ($changePath) { $changePath = Read-YesNo (Get-Message Path) $true }
        }
        Write-Step "[3/5] $ok $(Get-Message Location) $Bin"

        $validatedVersion = if (-not $Options.Force) { Get-InstalledVersion $destination $resolved }
        if ($validatedVersion) {
            Write-Step "[4/5] $ok $(Get-Message Current) v$resolved"
        } else {
            $stage = 'download'
            $archive = Join-Path $tempDir $asset.Name
            Write-Step "[4/5] $(Get-Message Download) $($asset.Name)"
            if ($Detailed) { Write-Host "$releaseBase/download/v$resolved/$($asset.Name)" }
            Get-ReleaseFile "$releaseBase/download/v$resolved" $asset.Name $archive $interactive
            if ($Detailed) {
                $motw = Get-Item -LiteralPath $archive -Stream Zone.Identifier -ErrorAction SilentlyContinue
                Write-Host "Zone.Identifier: $([bool]$motw)"
            }
            $stage = 'verify'
            if ((Get-Sha256 $archive) -ne $asset.Hash.ToLowerInvariant()) { throw (Get-Message Hash) }
            Write-Step "[4/5] $ok $(Get-Message Verified)"
            $stage = 'install'
            [void][IO.Directory]::CreateDirectory($Bin)
            $staged = Join-Path $Bin ('.nonius-' + [guid]::NewGuid() + '.exe')
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $zip = [IO.Compression.ZipFile]::OpenRead($archive)
            try {
                $entries = @($zip.Entries | Where-Object FullName -CEQ 'nonius.exe')
                if ($entries.Count -ne 1) { throw (Get-Message Archive) }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entries[0], $staged)
            } finally { $zip.Dispose() }
            $validatedVersion = Get-InstalledVersion $staged $resolved
            if (-not $validatedVersion) { throw (Get-Message Binary) }
            Move-InstalledBinary $staged $destination
            $staged = $null
        }
        if ($changePath) {
            try {
                Update-UserPath $Bin $true
                Write-Step (Get-Message Terminal)
            } catch { Write-Step "$warn $(Get-Message Manual) $Bin" }
        } else { Write-Step "$warn $(Get-Message Manual) $Bin" }
        Write-Step "[5/5] $ok $(Get-Message Installed) $destination ($validatedVersion)"
        Write-Step "$(Get-Message Next) nonius"
        & $destination setup --help *> $null
        if ($LASTEXITCODE -eq 0) {
            Write-Step '  nonius setup'
            if ($runSetup -and $interactive -and -not $Options.Yes -and (Read-YesNo (Get-Message Setup) $true)) {
                & $destination setup
                if ($LASTEXITCODE -ne 0) { Write-Step "$warn $(Get-Message SetupFailed)" }
            }
        }
        $docs = if ($env:NONIUS_DOCS_URL) { $env:NONIUS_DOCS_URL } else { $releaseDefault -replace '/releases$', '/blob/main/docs/INSTALL.md' }
        Write-Step "  $docs"
        if ($interactive) {
            if ($env:NO_COLOR) { Write-Host "`n  +-+-+  Nonius`n  |-+-|`n  +-+-+" }
            else { Write-Host "`n  +-+-+  Nonius`n  |-+-|`n  +-+-+" -ForegroundColor Cyan }
        }
        $stage = $null
        $outcome = 'installed'
    } catch {
        $reason = $_.Exception.Message
        if ($_.Exception -is [IO.IOException]) { $reason = "$(Get-Message Write) $reason" }
        Write-Step "[x] $reason"
        throw
    } finally {
        if ($client) { $client.Dispose() } elseif ($handler) { $handler.Dispose() }
        [Net.ServicePointManager]::SecurityProtocol = $originalTls
        if ($staged) { Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue }
        if ($tempDir) { Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue }
        if ($Options.Json) {
            [ordered]@{ outcome = $outcome; version = $resolved; target = $target; path = $destination; failed_stage = $stage } | ConvertTo-Json -Compress
        }
    }
} @{
    NoModifyPath = $NoModifyPath; Uninstall = $Uninstall; Purge = $Purge; DryRun = $DryRun
    Force = $Force; Yes = $Yes; NonInteractive = $NonInteractive; Plain = $Plain
    SkipSetup = $SkipSetup; Json = $Json; Help = $Help
} $Version $InstallDir $ReleaseDirectory ($PSBoundParameters.ContainsKey('Verbose'))
