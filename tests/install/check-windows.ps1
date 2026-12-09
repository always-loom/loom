$ErrorActionPreference = 'Stop'
Install-Module Pester -MinimumVersion 5.7 -Scope CurrentUser -Force
Install-Module PSScriptAnalyzer -Scope CurrentUser -Force
$diagnostics = Invoke-ScriptAnalyzer -Path ./install.ps1 -Severity Error,Warning
if ($diagnostics) {
    $diagnostics | Format-Table
    throw 'PSScriptAnalyzer diagnostics'
}
Invoke-Pester -Path tests/install/Installer.Tests.ps1 -CI
