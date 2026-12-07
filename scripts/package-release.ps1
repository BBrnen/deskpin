param(
    [string]$Version,
    [string]$Tag,
    [string]$GitRef = 'HEAD',
    [string]$Target = 'x86_64-pc-windows-msvc',
    [string]$OutDir = 'dist'
)

$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Push-Location $repoRoot
try {
    if (-not $Version) {
        $cargoToml = Get-Content -Raw (Join-Path $repoRoot 'Cargo.toml')
        $m = [regex]::Match($cargoToml, '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"')
        if (-not $m.Success) {
            throw 'Could not determine [workspace.package] version from Cargo.toml'
        }
        $Version = $m.Groups[1].Value
    }

    if (-not $Tag) {
        $Tag = "v$Version"
    }

    $binDir = Join-Path $repoRoot 'target\release'
    $bins = @('deskpin-service.exe', 'deskpin-ui.exe')
    foreach ($bin in $bins) {
        $p = Join-Path $binDir $bin
        if (-not (Test-Path -LiteralPath $p)) {
            throw "Missing release binary: $p (run 'cargo build --locked --release --workspace' first)"
        }
    }

    $outPath = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repoRoot $OutDir }
    New-Item -ItemType Directory -Force -Path $outPath | Out-Null

    $binBaseName = "deskpin-$Tag-$Target"
    $binZipName  = "$binBaseName.zip"
    $binZipPath  = Join-Path $outPath $binZipName

    $srcBaseName = "deskpin-$Tag"
    $srcZipName  = "$srcBaseName-src.zip"
    $srcZipPath  = Join-Path $outPath $srcZipName

    $sumsPath    = Join-Path $outPath 'SHA256SUMS.txt'

    foreach ($f in @($binZipPath, $srcZipPath, $sumsPath)) {
        if (Test-Path -LiteralPath $f) {
            Remove-Item -Force -LiteralPath $f
        }
    }

    $stageRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("deskpin-release-" + [guid]::NewGuid().ToString('N'))
    $stageDir  = Join-Path $stageRoot $binBaseName
    New-Item -ItemType Directory -Force -Path $stageDir | Out-Null

    try {
        foreach ($bin in $bins) {
            Copy-Item -Force (Join-Path $binDir $bin) (Join-Path $stageDir $bin)
        }
        foreach ($doc in @('README.md', 'CHANGELOG.md', 'LICENSE')) {
            $docPath = Join-Path $repoRoot $doc
            if (Test-Path -LiteralPath $docPath) {
                Copy-Item -Force $docPath (Join-Path $stageDir $doc)
            }
        }

        Compress-Archive -Path $stageDir -DestinationPath $binZipPath -CompressionLevel Optimal
    } finally {
        Remove-Item -Recurse -Force $stageRoot -ErrorAction SilentlyContinue
    }

    & git archive --format=zip --prefix="$srcBaseName/" -o $srcZipPath $GitRef
    if ($LASTEXITCODE -ne 0) {
        throw "git archive failed for ref '$GitRef' (exit code $LASTEXITCODE)"
    }

    $assets = @($binZipName, $srcZipName)
    $sumLines = foreach ($name in $assets) {
        $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $outPath $name)).Hash.ToLowerInvariant()
        "$hash  $name"
    }
    [System.IO.File]::WriteAllText(
        $sumsPath,
        ($sumLines -join "`n") + "`n",
        [System.Text.UTF8Encoding]::new($false)
    )

    Write-Host "Packaged release $Tag in ${outPath}:"
    foreach ($name in ($assets + 'SHA256SUMS.txt')) {
        $fi = Get-Item -LiteralPath (Join-Path $outPath $name)
        Write-Host ("  {0,-48} {1,12:N0} bytes" -f $name, $fi.Length)
    }
    Write-Host ''
    Write-Host 'SHA256SUMS.txt:'
    $sumLines | ForEach-Object { Write-Host "  $_" }
    Write-Host ''
    Write-Host 'Binary SHA-256 digests:'
    foreach ($bin in $bins) {
        $fi = Get-Item -LiteralPath (Join-Path $binDir $bin)
        $h  = (Get-FileHash -Algorithm SHA256 -LiteralPath $fi.FullName).Hash.ToLowerInvariant()
        Write-Host ("  {0}  {1} ({2:N0} bytes)" -f $h, $bin, $fi.Length)
    }
} finally {
    Pop-Location
}
