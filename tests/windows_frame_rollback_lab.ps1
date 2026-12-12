# Isolated interactive Windows lab. Never point at an installed Console or a real config.
param([Parameter(Mandatory=$true)][string]$ProbeRoot)
$ErrorActionPreference='Stop'
$probeRoot=(Resolve-Path -LiteralPath $ProbeRoot).Path
$exe=Join-Path $probeRoot 'root_frame_receipt.exe'
$src=Join-Path $probeRoot 'updater.rs'
$build=(Get-Content -LiteralPath (Join-Path $probeRoot 'BUILD_COMMIT.txt') -Raw).Trim()
if($build -notmatch '^[a-f0-9]{40}$'){throw 'Invalid build manifest'}
$code=(Get-Content -LiteralPath $src -Raw).Replace([string][char]13,'')
$m=[regex]::Match($code,'(?s)const CONSOLE_INSTALL_SCRIPT: &str = r#"\n(.*?)\n"#;')
if(!$m.Success){throw 'Exact updater script extraction failed'}
$stock=$m.Groups[1].Value
$oldLaunch=@'
function Restart-Console {
  if ([string]::IsNullOrEmpty($env:AH_ARG_LINE)) {
'@
$newLaunch=@'
function Restart-Console {
  param([switch]$ForProof)
  if ($ForProof) {
    Start-Process -FilePath $target -WorkingDirectory $env:AH_CWD -ArgumentList $env:AH_TEST_PROOF_ARGS -PassThru
    return
  }
  if ([string]::IsNullOrEmpty($env:AH_ARG_LINE)) {
'@
$oldGate=@'
  $child=Restart-Console
  if($child.WaitForExit(5000)){throw 'Updated Console exited during startup'}
  Add-Content -LiteralPath $log -Value 'Update installed; startup process alive' -ErrorAction SilentlyContinue
'@
$newGate=@'
  $clock=[Diagnostics.Stopwatch]::StartNew()
  $child=Restart-Console -ForProof
  $expected='harbor-frame-v1 '+$env:AH_TEST_NONCE+' '+$child.Id+' '+$env:AH_TEST_BUILD
  while ($true) {
    if($child.HasExited){throw 'Updated Console exited without a verified live frame'}
    if($clock.ElapsedMilliseconds -ge [int]$env:AH_TEST_TIMEOUT){throw 'Updated Console frame receipt timed out'}
    if($env:AH_TEST_READY -and (Test-Path -LiteralPath $env:AH_TEST_READY -PathType Leaf)){
      $record=Get-Item -LiteralPath $env:AH_TEST_READY
      if($record.Length -gt 128){throw 'Oversized frame receipt'}
      $line=(Get-Content -LiteralPath $env:AH_TEST_READY -Raw).TrimEnd([char]10,[char]13)
      if($line -cne $expected){throw 'Frame receipt identity mismatch'}
      if($child.HasExited){throw 'Frame producer is no longer running'}
      break
    }
    Start-Sleep -Milliseconds 35
  }
  Add-Content -LiteralPath $log -Value 'Update installed; root-frame receipt matched' -ErrorAction SilentlyContinue
'@
# Match literal sections against the LF-normalized Rust source.
$oldLaunch,$newLaunch,$oldGate,$newGate=@($oldLaunch,$newLaunch,$oldGate,$newGate | ForEach-Object {$_.Replace([string][char]13,'')})
if(!$stock.Contains($oldLaunch) -or !$stock.Contains($oldGate)){throw 'Pinned updater structure changed'}
$lab=$stock.Replace($oldLaunch,$newLaunch).Replace($oldGate,$newGate)
$root=Join-Path $env:LOCALAPPDATA ('Temp\harbor-rollback-lab-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
$installer=Join-Path $root 'isolated-installer.ps1'
Set-Content -LiteralPath $installer -Value $lab -Encoding utf8
foreach($mode in @('success','missing','late','wrong')){
 $case=Join-Path $root $mode
 New-Item -ItemType Directory -Path $case | Out-Null
 $target=Join-Path $case 'fixture.exe'
 $staged=Join-Path $case 'staged.exe'
 Copy-Item -LiteralPath $exe -Destination $target
 Copy-Item -LiteralPath $exe -Destination $staged
 $fs=[IO.File]::Open($target,[IO.FileMode]::Append,[IO.FileAccess]::Write,[IO.FileShare]::None)
 try {$arr=[Text.Encoding]::ASCII.GetBytes('lab-before');$fs.Write($arr,0,$arr.Length)} finally {$fs.Dispose()}
 $before=(Get-FileHash -LiteralPath $target).Hash
 $after=(Get-FileHash -LiteralPath $staged).Hash
 if($before -eq $after){throw 'Fixture hashes must differ'}
 foreach($name in @('config.yaml','keys.yaml','state.db','settings.json')){
  Set-Content -LiteralPath (Join-Path $case $name) -Value "synthetic-$name"
 }
 $side=@{}
 foreach($name in @('config.yaml','keys.yaml','state.db','settings.json')){$side[$name]=(Get-FileHash -LiteralPath (Join-Path $case $name)).Hash}
 # This run has already exited before the fixture is handed to the installer.
 $pre=Start-Process -FilePath $exe -ArgumentList '0' -WorkingDirectory $case -PassThru
 if(!$pre.WaitForExit(13000) -or $pre.ExitCode -ne 0){throw 'Safe startup fixture failed'}
 $env:AH_TARGET=$target
 $env:AH_SOURCE=$staged
 $env:AH_PID=[string]$pre.Id
 $env:AH_STARTED='0' # PID reuse is still rejected by the unchanged installer guard.
 $env:AH_SHA=$after.ToLowerInvariant()
 $env:AH_CWD=$case
 $env:AH_ARG_LINE='0'
 $env:AH_TEST_BUILD=$build
 $env:AH_TEST_NONCE=[guid]::NewGuid().ToString('N')
 $env:AH_TEST_READY=Join-Path $case 'fresh.ready'
 $env:AH_TEST_TIMEOUT=if($mode -eq 'late'){'1400'}else{'9500'}
 $delay=if($mode -eq 'late'){'4500'}else{'750'}
 $nonce=if($mode -eq 'wrong'){[guid]::NewGuid().ToString('N')}else{$env:AH_TEST_NONCE}
 $env:AH_TEST_PROOF_ARGS=if($mode -eq 'missing'){'0'}else{($delay+' "'+$env:AH_TEST_READY+'" '+$nonce)}
 $runner=(Get-Process -Id $PID).Path
 & $runner -NoProfile -NonInteractive -File $installer
 $code=$LASTEXITCODE
 $log=Get-Content -LiteralPath ($target+'.update.log') -Raw
 $expected=if($mode -eq 'success'){$after}else{$before}
 if((Get-FileHash -LiteralPath $target).Hash -ne $expected){throw "$mode installed wrong bytes"}
 $need=(@{success='root-frame receipt matched';missing='without a verified live frame';late='timed out';wrong='identity mismatch'})[$mode]
 if($log -notlike ('*'+$need+'*')){throw "$mode wrong result: $log"}
 if(($mode -eq 'success' -and $code -ne 0) -or ($mode -ne 'success' -and $code -eq 0)){throw "$mode wrong exit: $code"}
 if($mode -ne 'success' -and $log -notlike '*previous executable restored*'){throw "$mode did not restore"}
 foreach($name in $side.Keys){if((Get-FileHash -LiteralPath (Join-Path $case $name)).Hash -ne $side[$name]){throw "$mode altered $name"}}
 "$mode passed; target SHA and four synthetic sidecars intact"
}
