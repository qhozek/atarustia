# Import a supplied logo without redrawing it. Rotate portrait artwork if requested.
param(
    [Parameter(Mandatory = $true)]
    [string]$Source,
    [switch]$RotateClockwise
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$path = (Resolve-Path -LiteralPath $Source).Path
$destination = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\assets\atarustia.png'))
if ($path -eq $destination) { throw 'Choose a source file outside the destination.' }

$bitmap = [Drawing.Bitmap]::new($path)
try {
    if ($RotateClockwise) {
        $bitmap.RotateFlip([Drawing.RotateFlipType]::Rotate90FlipNone)
    }
    $bitmap.Save($destination, [Drawing.Imaging.ImageFormat]::Png)
} finally {
    $bitmap.Dispose()
}
