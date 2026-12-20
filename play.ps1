param([switch]$CheckOnly, [switch]$TourSmoke)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    python -I tools/make_vox_assets.py
    if ($LASTEXITCODE) { throw 'Fixture generation failed' }
    cargo build --locked --release --target-dir target -j 8 --features voxel_sim/paris50 --bin map_fixture --bin voxel_client
    if ($LASTEXITCODE) { throw 'Build failed' }
    $maps = 'assets/mods/paris/maps'
    New-Item -ItemType Directory -Force -Path $maps | Out-Null
    $tempMap = Join-Path $maps ("generated-{0}.vmap" -f [guid]::NewGuid())
    & ./target/release/map_fixture.exe assets $tempMap 8 --mod paris --paris
    if ($LASTEXITCODE) { throw 'Map generation failed' }
    Move-Item -LiteralPath $tempMap -Destination "$maps/training.vmap" -Force
    $mode = if ($TourSmoke) { '--world' } else { '--battle' }
    $options = @('--assets','assets',$mode,'--mod','paris','--workers','8','--fps','30')
    if ($CheckOnly) { $options += '--check-assets' }
    elseif ($TourSmoke) { $options += @('--smoke', "target/smoke-$([guid]::NewGuid())") }
    & ./target/release/voxel_client.exe @options
    if ($LASTEXITCODE) { throw 'Client failed' }
} finally { Pop-Location }
