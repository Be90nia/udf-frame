# G46 (#333) 配对采集驱动 — AB/BA 平衡 12 轮 × 6 config × 4 臂
# 亲和实现：Start-Process 后立即 Get-Process 赋 ProcessorAffinity（5.1/7 均无 -ProcessorAffinity
# 参数）；钉扎生效于进程创建后毫秒级，恒在 criterion 首个 warmup 之前 ⇒ 计时区间全程钉住。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File run_pairs.ps1 [-Rounds 12]
param([int]$Rounds = 12)
$ErrorActionPreference = "Stop"
$gh  = $PSScriptRoot
$cb  = Join-Path $gh "consumer-bench"
$exe = Join-Path $cb "target\release\g46bench.exe"
$crit = Join-Path $cb "target\criterion"
$raw  = Join-Path $gh "raw"
$logs = Join-Path $gh "logs"
New-Item -ItemType Directory -Force -Path $raw, $logs | Out-Null
$manifest = Join-Path $gh "manifest.csv"
Set-Content -Path $manifest -Value "run_ts,round,threads,mode,arm,order,rc,log,rawdir" -Encoding utf8

$configs = @(
    @{ t = 1;  mask = 0x1 },
    @{ t = 4;  mask = 0xF },
    @{ t = 16; mask = 0xFFFF }
)
$modes = @("shared", "iso")
$armsEven = @("on", "soff", "goff", "rmw")   # 奇数轮序（轮号 1,3,5...）：On 先行
$armsOdd  = @("rmw", "goff", "soff", "on")   # 偶数轮序：On 收尾（AB/BA 平衡）

for ($r = 1; $r -le $Rounds; $r++) {
    $arms = if ($r % 2 -eq 1) { $armsEven } else { $armsOdd }
    foreach ($cfg in $configs) {
        foreach ($mode in $modes) {
            $oi = 0
            foreach ($arm in $arms) {
                $oi++
                $id = "{0}_t{1}_{2}" -f $arm, $cfg.t, $mode
                $tag = "r{0:d2}_{1}" -f $r, $id
                $outLog = Join-Path $logs "$tag.out.log"
                $errLog = Join-Path $logs "$tag.err.log"
                $runTs = (Get-Date).ToString("yyyy-MM-dd HH:mm:ss")
                $p = Start-Process -FilePath $exe -ArgumentList @("--bench", $id, "--noplot") `
                     -WorkingDirectory $cb -NoNewWindow `
                     -PassThru -RedirectStandardOutput $outLog -RedirectStandardError $errLog
                try { (Get-Process -Id $p.Id).ProcessorAffinity = [IntPtr]$cfg.mask }
                catch { Write-Warning "$tag affinity set failed: $_" }
                $p.WaitForExit()
                $rc = $p.ExitCode
                $src = Join-Path $crit "$id\new"
                $sj = Join-Path $src "sample.json"
                $rawdir = ""
                if ($null -eq $rc) { $rc = "null" }
                # 成功权威=本轮 sample.json 存在且新鲜（criterion new/ 每轮被覆盖，必须立即拷走）
                if ((Test-Path $sj) -and ((Get-Item $sj).LastWriteTime -gt (Get-Date).AddSeconds(-30))) {
                    $dst = Join-Path $raw ("round{0:d2}\{1}" -f $r, $id)
                    New-Item -ItemType Directory -Force -Path $dst | Out-Null
                    Copy-Item -Path (Join-Path $src "*") -Destination $dst -Force
                    $rawdir = $dst
                    if ($rc -ne 0) { $rc = 0 }  # 工件在即为成功（rc 仅参考）
                } elseif ($rc -eq 0) {
                    $rc = 99  # 声称成功但无工件
                }
                $line = "{0},{1},t{2},{3},{4},{5},{6},{7},{8}" -f $runTs, $r, $cfg.t, $mode, $arm, $oi, $rc, $outLog, $rawdir
                Add-Content -Path $manifest -Value $line
                Write-Host "$tag rc=$rc"
            }
        }
    }
}
Write-Host "ALL_ROUNDS_DONE"
