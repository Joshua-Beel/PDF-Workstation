param([Parameter(Mandatory = $true)][string]$Path)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$markers = 'PDF_WORKSTATION_TEST_DATA_DIR', 'PDF_WORKSTATION_PDF_ENGINE_HELPER'

if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { throw "Release executable is missing: $Path" }
$bytes = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $Path).ProviderPath)
if ($bytes.Length -lt 2 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) { throw "Not a Windows executable: $Path" }
$latin1 = [Text.Encoding]::GetEncoding(28591)
$text = $latin1.GetString($bytes)
foreach ($marker in $markers) {
    foreach ($encoding in [Text.Encoding]::ASCII, [Text.Encoding]::Unicode) {
        if ($text.Contains($latin1.GetString($encoding.GetBytes($marker)))) {
            throw "Release executable contains the debug-only setting name $marker."
        }
    }
}
Write-Output ('RELEASE_EXE_CLEAN bytes={0} markers={1}' -f $bytes.Length, $markers.Count)
