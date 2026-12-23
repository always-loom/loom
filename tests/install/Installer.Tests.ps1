Describe 'Windows installer' {
    BeforeAll {
        $installer = Join-Path $PSScriptRoot '../../install.ps1'
        $triple = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64' -or $env:PROCESSOR_ARCHITEW6432 -eq 'ARM64') {
            'aarch64-pc-windows-msvc'
        } else { 'x86_64-pc-windows-msvc' }
        $savedHome = $env:NONIUS_HOME
        $savedFixture = $env:NONIUS_FIXTURE_LOCAL
        $env:NONIUS_FIXTURE_LOCAL = '1'
        $fixture = Join-Path $PSScriptRoot 'fixture.py'
        $release = Join-Path $TestDrive 'release'
        $bad = Join-Path $TestDrive 'bad'
        python $fixture $release $triple 9.1.2 good
        if ($LASTEXITCODE -ne 0) { throw 'Fixture build failed.' }
        python $fixture $bad $triple 9.1.2 checksum
        if ($LASTEXITCODE -ne 0) { throw 'Fixture build failed.' }
    }

    AfterAll {
        $env:NONIUS_HOME = $savedHome
        $env:NONIUS_FIXTURE_LOCAL = $savedFixture
    }

    BeforeEach {
        $env:NONIUS_HOME = Join-Path $TestDrive ([guid]::NewGuid().ToString())
        $bin = Join-Path $env:NONIUS_HOME 'bin with spaces'
    }

    It 'supports dry-run JSON and never creates the installation directory' {
        $result = & $installer -DryRun -Version 9.1.2 -InstallDir $bin -Plain -Json | ConvertFrom-Json
        $result.outcome | Should -Be 'dry-run'
        $result.target | Should -Be $triple
        Test-Path -LiteralPath $bin | Should -BeFalse
    }

    It 'installs a verified ZIP, repeats safely and uninstalls' {
        $flags = @{ ReleaseDirectory = $release; InstallDir = $bin; NoModifyPath = $true; SkipSetup = $true; Json = $true }
        (& $installer @flags | ConvertFrom-Json).outcome | Should -Be 'installed'
        $app = Join-Path $bin 'nonius.exe'
        (& $app --version) | Should -Be 'nonius 9.1.2'
        (& $installer @flags -Version '9.1.2' | ConvertFrom-Json).outcome | Should -Be 'installed'
        (& $installer @flags -Force | ConvertFrom-Json).outcome | Should -Be 'installed'
        (& $installer @flags -Uninstall | ConvertFrom-Json).outcome | Should -Be 'uninstalled'
        Test-Path -LiteralPath $app | Should -BeFalse
        Test-Path -LiteralPath $env:NONIUS_HOME | Should -BeTrue
    }

    It 'rejects a checksum mismatch before creating the binary' {
        { & $installer -ReleaseDirectory $bad -InstallDir $bin -NonInteractive -NoModifyPath } |
            Should -Throw
        Test-Path -LiteralPath (Join-Path $bin 'nonius.exe') | Should -BeFalse
    }

    It 'requires confirmation to purge and permits explicit Yes' {
        New-Item -ItemType Directory -Path $env:NONIUS_HOME | Out-Null
        { & $installer -Uninstall -Purge -NonInteractive -NoModifyPath } | Should -Throw
        Test-Path -LiteralPath $env:NONIUS_HOME | Should -BeTrue
        & $installer -Uninstall -Purge -Yes -NonInteractive -NoModifyPath
        Test-Path -LiteralPath $env:NONIUS_HOME | Should -BeFalse
    }
}
