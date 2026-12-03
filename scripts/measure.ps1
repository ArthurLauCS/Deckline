# 量 Deckline 自身的占用，输出结果表（Markdown）：
#   - 静置 1 分钟里的重画次数、CPU、私有内存（私有工作集为主，私有字节作参考），窗口显示着、藏在托盘里各一次；
#   - 每帧的耗时：启动后的第一帧单列；启动那一段（不含第一帧）、连续滚动那一段、可见静置那一段各自的帧数，
#     界面线程的耗时（一帧的耗时减去等光栅化的时间）的平均、第 95 百分位和最长为主，含光栅化的耗时作参考；
#   - 连续滚动那一段相邻两帧的间隔：平均、第 95 百分位、最长；
#   - 滚动停下以后的一段：重画次数和 CPU（应当不再重画），以及滚动之前、停下后 5 秒、停下后 60 秒的私有内存。
#     带 --trace 时每帧都等光栅化画完，平时不等，内存和 CPU 可能因此不同；所以另开一个不带 --trace 的进程照同样的滚法再量一次，以它为准；
#   - 冷启动到列表出现的时间；
#   - 量的时候全机 CPU 多忙。
# 每一项都新开一个 Deckline：deckline.exe --trace <文件> --data <临时目录>（设置是空的，窗口是首次启动的默认位置和尺寸）；
# 不带 --trace 的那一次只有 --data，没有逐帧记录。
# 滚动用发给窗口的滚轮消息，藏到托盘用 WM_CLOSE（和点 × 一样），结束用 Deckline 的退出消息（和托盘菜单的「退出」一样）。
# Deckline 退出时写出的记录里有每一帧开始的时刻、耗时和其中等光栅化的时间；脚本记下每一段的起止时刻，只算开始于这一段之内的帧。
# 一帧的耗时：Deckline 从开始重画，到 WARP 在它自己的线程上把这一帧光栅化完、交给系统、摆好动效图层为止，
# 含呈现（呈现不等垂直同步）。带 --trace 时 Deckline 每帧都等光栅化画完再记；不带时不记，每帧也不等（只在滚动停下、交回绘图设备的缓冲之前等一次）。
# 鼠标停在窗口上时悬停也会重画，每一段都写明鼠标在不在窗口上。
# 不向列表行发单击，不改 Orca 的状态。有没有呼吸、旋转取决于当时 Orca 里有没有待确认、运行中的行：每一项开始前用 --dump 数一次，如实写进结果。
# 临时文件放在系统临时目录下，用完删掉。
#
# 用法：先 cargo build --release，再在仓库根目录运行
#   powershell -ExecutionPolicy Bypass -File scripts\measure.ps1 [-Settle 10] [-Idle 60] [-ScrollSecs 15] [-After 5] [-AfterLong 60]
# 已经有 Deckline 在运行时不量（再开一个只会把已开的窗口切到前台），直接退出。
param(
    [string]$Exe = '',
    # 启动后等多久再开始量（秒）：等第一次同步、列表画出来；这一段就是结果里的启动段
    [int]$Settle = 10,
    # 静置量多久（秒）
    [int]$Idle = 60,
    # 连续滚动多久（秒）
    [int]$ScrollSecs = 15,
    # 滚动停下以后再量多久（秒）：这一段的重画次数、CPU 和这时的私有内存
    [int]$After = 5,
    # 滚动停下以后隔多久再量一次私有内存（秒，从停下算起）
    [int]$AfterLong = 60
)

$ErrorActionPreference = 'Stop'
if (-not $Exe) { $Exe = Join-Path $PSScriptRoot '..\target\release\deckline.exe' }
if (-not (Test-Path $Exe)) { Write-Error "找不到 $Exe，先 cargo build --release"; exit 1 }
$Exe = (Resolve-Path $Exe).Path

Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class DecklineMeasure {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetDpiForSystem();
    [DllImport("kernel32.dll")] public static extern bool QueryProcessCycleTime(IntPtr process, out ulong cycles);
    // 全机所有核合计的空闲、内核态（含空闲）、用户态计时（100 纳秒）
    [DllImport("kernel32.dll")] public static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr h);

    // 进程 pid 的 Deckline 主窗口（按窗口类名认）；还没建好时为 0
    public static IntPtr Find(uint pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            var cls = new StringBuilder(64);
            GetClassNameW(h, cls, cls.Capacity);
            if (p == pid && cls.ToString() == "DecklineMain") { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    // 鼠标此刻在不在窗口 h 上（鼠标停在行上会让 Deckline 重画悬停）
    public static bool CursorOn(IntPtr h) {
        RECT r; POINT p;
        return GetWindowRect(h, out r) && GetCursorPos(out p) && p.X >= r.L && p.X < r.R && p.Y >= r.T && p.Y < r.B;
    }

    // 屏幕锁着时输入桌面是登录桌面，普通进程打不开它
    public static bool Locked() {
        IntPtr d = OpenInputDesktop(0, false, 0x0100);
        if (d == IntPtr.Zero) return true;
        CloseDesktop(d);
        return false;
    }
}
"@
# 按物理像素读窗口和屏幕的尺寸
[void][DecklineMeasure]::SetThreadDpiAwarenessContext([IntPtr](-4))

$WM_CLOSE = 0x0010
# Deckline 的退出消息：WM_APP + 9
$WM_APP_QUIT = 0x8009
$WM_MOUSEWHEEL = 0x020A

if (Get-Process deckline -ErrorAction SilentlyContinue) {
    Write-Error '已经有 Deckline 在运行：先关掉它再量（脚本不碰已开的那个）'
    exit 1
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ('deckline-measure-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
[void](New-Item -ItemType Directory -Path $tmp)
$mhz = (Get-ItemProperty 'HKLM:\HARDWARE\DESCRIPTION\System\CentralProcessor\0').'~MHz'
$started = @()

# 给命令行参数加引号（Windows PowerShell 的 Start-Process 不替带空格的路径加）
function Quote([string]$s) { '"' + $s + '"' }

# 现在的 Unix 毫秒数，和 Deckline 记录里的时刻同一个口径
function Now-Ms { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() }

# 用 --dump 数一次 Orca 里待确认、运行中的行（只读同步一次，和 Deckline 平时做的一样）
function Count-Motion([string]$name) {
    $out = Join-Path $tmp "dump-$name.txt"
    $p = Start-Process -FilePath $Exe -ArgumentList @('--dump', (Quote $out)) -PassThru -WindowStyle Hidden
    # 先取一次句柄，否则 Windows PowerShell 在进程退出后读不到退出码
    [void]$p.Handle
    if (-not $p.WaitForExit(15000)) { Stop-Process -Id $p.Id -Force; return 'dump 超时' }
    if ($p.ExitCode -ne 0) { return 'Orca 未运行，没有呼吸和旋转' }
    $lines = Get-Content -Encoding UTF8 $out
    $confirm = @($lines | Where-Object { $_ -match '^\s+\[Confirm\]' }).Count
    $running = @($lines | Where-Object { $_ -match '^\s+\[Running\]' }).Count
    $rows = @($lines | Where-Object { $_ -match '^\s+\[\w+\]' }).Count
    "待确认 $confirm 行（呼吸）、运行中 $running 行（旋转），共 $rows 行"
}

# 新开一个 Deckline，等到它的窗口出现；带 -Plain 时不带 --trace（平时的用法：不记帧，每帧不等光栅化）
function Start-Deckline([string]$name, [switch]$Plain) {
    $trace = Join-Path $tmp "trace-$name.txt"
    $data = Join-Path $tmp "data-$name"
    $launch = Now-Ms
    $argv = if ($Plain) { @('--data', (Quote $data)) } else { @('--trace', (Quote $trace), '--data', (Quote $data)) }
    $p = Start-Process -FilePath $Exe -ArgumentList $argv -PassThru
    $script:started += $p
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 100 -and $hwnd -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 50
        if ($p.HasExited) { throw "Deckline 启动后退出了（$name）" }
        $hwnd = [DecklineMeasure]::Find([uint32]$p.Id)
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw "5 秒内没等到 Deckline 的窗口（$name）" }
    [pscustomobject]@{ Name = $name; P = $p; Hwnd = $hwnd; Trace = $trace; Launch = $launch }
}

# 一段量测里看鼠标在不在窗口上的取样数和其中在窗口上的次数
function New-Watch { [pscustomobject]@{ Samples = 0; CursorOn = 0 } }

# 看一次鼠标在不在 Deckline $d 的窗口上，记进这一段的取样 $w
function Look-Cursor($d, $w) {
    $w.Samples++
    if ([DecklineMeasure]::CursorOn($d.Hwnd)) { $w.CursorOn++ }
}

# 等 $secs 秒，期间每 200 毫秒看一次鼠标在不在窗口上，记进 $w（结果表里写明，鼠标进过窗口时重画次数会多）
function Wait-Watch($d, $w, [double]$secs) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $secs) {
        Look-Cursor $d $w
        Start-Sleep -Milliseconds 200
    }
}

# 这一段鼠标在窗口上的取样数
function Cursor-Note($w) { "鼠标在窗口上 $($w.CursorOn)/$($w.Samples) 次取样" }

# 发退出消息让它自己退出，等它退出
function Close-Deckline($d) {
    [void][DecklineMeasure]::PostMessageW($d.Hwnd, $WM_APP_QUIT, [IntPtr]::Zero, [IntPtr]::Zero)
    if (-not $d.P.WaitForExit(10000)) { throw "退出消息之后 10 秒没退出（$($d.Name)）" }
}

# 关掉它，读回它写的记录：汇总的几项（名字和值）和逐帧的开始时刻、耗时、其中等光栅化的时间（each）
function Stop-Deckline($d) {
    Close-Deckline $d
    $r = @{ each = [System.Collections.ArrayList]::new() }
    if (Test-Path $d.Trace) {
        foreach ($line in Get-Content $d.Trace) {
            $f = $line.Split(' ')
            if ($f[0] -eq 'frame' -and $f.Count -eq 4) { [void]$r.each.Add([pscustomobject]@{ At = [double]$f[1]; Ms = [double]$f[2]; Raster = [double]$f[3] }) }
            elseif ($f.Count -eq 2) { $r[$f[0]] = [double]$f[1] }
        }
    }
    if (-not $r.ContainsKey('frames')) { throw "没有读到记录（$($d.Name)）" }
    $r['launch'] = $d.Launch
    $r
}

# 记录 $r 里开始于 $from 到 $to 之间（Unix 毫秒，含头不含尾）的帧；记录本来就按开始的时刻排着，取出来的也是
function Frames-In($r, [double]$from, [double]$to) {
    @($r.each | Where-Object { $_.At -ge $from -and $_.At -lt $to })
}

# 一组数的平均、第 95 百分位（最近秩）和最长，保留两位小数；没有数时都是 —
function Spread($values) {
    $v = @($values | Sort-Object)
    $n = $v.Count
    if ($n -eq 0) { return [pscustomobject]@{ Avg = '—'; P95 = '—'; Max = '—' } }
    [pscustomobject]@{
        Avg = '{0:N2}' -f (($v | Measure-Object -Sum).Sum / $n)
        P95 = '{0:N2}' -f $v[[int][Math]::Ceiling(0.95 * $n) - 1]
        Max = '{0:N2}' -f $v[$n - 1]
    }
}

# 一组帧的帧数，界面线程的耗时（一帧的耗时减去等光栅化的时间）、含光栅化的耗时、等光栅化的时间各自的平均、第 95 百分位和最长（毫秒）
function Frame-Stats($frames) {
    # 一帧都没有时传进来的是空值，不能数成 1 帧
    $frames = @($frames | Where-Object { $null -ne $_ })
    [pscustomobject]@{
        N = @($frames).Count
        Ui = Spread ($frames | ForEach-Object { $_.Ms - $_.Raster })
        Total = Spread ($frames | ForEach-Object { $_.Ms })
        Raster = Spread ($frames | ForEach-Object { $_.Raster })
    }
}

# 一组帧里相邻两帧开始的时刻之差（毫秒）：不超过 100 毫秒的算帧间隔，统计平均、第 95 百分位和最长；
# 超过的算停顿（动画停了：列表滚到了头，或换方向时画面不到一个像素），只数次数
function Gap-Stats($frames) {
    $gaps = @(for ($i = 1; $i -lt $frames.Count; $i++) { $frames[$i].At - $frames[$i - 1].At })
    $short = @($gaps | Where-Object { $_ -le 100 })
    $s = Spread $short
    [pscustomobject]@{ N = $short.Count; Avg = $s.Avg; P95 = $s.P95; Max = $s.Max; Pauses = $gaps.Count - $short.Count }
}

# 一行帧耗时的各列：帧数、界面线程（平均、第 95 百分位、最长）、含光栅化（参考）、其中等光栅化
function Frame-Cells($s, [string]$note = '') {
    "$($s.N)$note | $($s.Ui.Avg) | $($s.Ui.P95) | $($s.Ui.Max) | $($s.Total.Avg) / $($s.Total.P95) / $($s.Total.Max) | $($s.Raster.Avg) / $($s.Raster.Max)"
}

# 逐帧记录装满、后面的帧没有逐帧记下时的说明
function Kept-Note($r) {
    if ($r.frames -gt $r.each.Count) { "（逐帧只记下了前 $($r.each.Count) 帧，全程 $($r.frames) 帧，后面的帧不在统计里）" } else { '' }
}

# 进程到现在为止用掉的 CPU：周期数和计时
function Cpu-Now($d) {
    [uint64]$c = 0
    [void][DecklineMeasure]::QueryProcessCycleTime($d.P.Handle, [ref]$c)
    $d.P.Refresh()
    [pscustomobject]@{ Cycles = $c; Secs = $d.P.TotalProcessorTime.TotalSeconds; At = [Diagnostics.Stopwatch]::GetTimestamp() }
}

# 两次取样之间的 CPU，占一个核的百分比：按周期数折算（处理器标称频率），和系统计时
function Cpu-Between($a, $b) {
    $secs = ($b.At - $a.At) / [Diagnostics.Stopwatch]::Frequency
    '{0:N3}%（计时 {1:N3}%）' -f (($b.Cycles - $a.Cycles) / ($mhz * 1e6) / $secs * 100), (($b.Secs - $a.Secs) / $secs * 100)
}

# 全机 CPU 的一次取样
function Machine-Now {
    [int64]$idle = 0; [int64]$kernel = 0; [int64]$user = 0
    [void][DecklineMeasure]::GetSystemTimes([ref]$idle, [ref]$kernel, [ref]$user)
    [pscustomobject]@{ Idle = $idle; Total = $kernel + $user }
}

# 两次取样之间全机 CPU 忙的百分比（所有核平均）
function Machine-Between($a, $b) {
    '{0:N0}%' -f (100 * (1 - ($b.Idle - $a.Idle) / ($b.Total - $a.Total)))
}

# 显示器的刷新率（显卡报告的，Hz；多块时都列出）
function Refresh-Rates {
    $hz = @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | ForEach-Object { $_.CurrentRefreshRate } | Where-Object { $_ })
    if ($hz.Count -eq 0) { '读不到' } else { ($hz | ForEach-Object { "$_ Hz" }) -join '、' }
}

# 私有工作集（主口径）和私有字节（参考），MB
function Memory-Now($d) {
    $d.P.Refresh()
    $perf = Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$($d.P.Id)" -ErrorAction SilentlyContinue
    $ws = if ($perf) { '{0:N1} MB' -f ($perf.WorkingSetPrivate / 1MB) } else { '读不到' }
    [pscustomobject]@{ WsPrivate = $ws; Private = '{0:N1} MB' -f ($d.P.PrivateMemorySize64 / 1MB) }
}

# 连续滚动 Deckline $d：每 40 毫秒一格（比一格滚到位的时间短，动画不停），每 20 格换一次方向，滚 $ScrollSecs 秒，
# 最后等 1 秒让动画走完；期间看鼠标在不在窗口上，记进 $w。返回滚了几格
function Scroll-Steadily($d, $w) {
    $r = New-Object DecklineMeasure+RECT
    [void][DecklineMeasure]::GetWindowRect($d.Hwnd, [ref]$r)
    $center = [IntPtr]((([int](($r.L + $r.R) / 2)) -band 0xFFFF) -bor (([int](($r.T + $r.B) / 2)) -shl 16))
    $n = 0
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $ScrollSecs) {
        $delta = if (([Math]::Floor($n / 20) % 2) -eq 0) { -120 } else { 120 }
        [void][DecklineMeasure]::PostMessageW($d.Hwnd, $WM_MOUSEWHEEL, [IntPtr]([int64]$delta -shl 16), $center)
        $n++
        Look-Cursor $d $w
        Start-Sleep -Milliseconds 40
    }
    Wait-Watch $d $w 1
    $n
}

# 从启动到第一次画出列表的毫秒数
function Cold-Ms($r) {
    if ($r.ContainsKey('list_at')) { '{0:N0}' -f ($r['list_at'] - $r['launch']) } else { '列表没有出现' }
}

try {
    $lockedAtStart = [DecklineMeasure]::Locked()
    $wa = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    $yesNo = { param($b) if ($b) { '是' } else { '否' } }

    # 1. 冷启动：启动后只等着，不做别的；启动段的帧耗时取这一次
    $motionA = Count-Motion 'cold'
    $dA = Start-Deckline 'cold'
    $rect = New-Object DecklineMeasure+RECT
    [void][DecklineMeasure]::GetWindowRect($dA.Hwnd, [ref]$rect)
    $lookA = New-Watch
    Wait-Watch $dA $lookA $Settle
    $settledA = Now-Ms
    $a = Stop-Deckline $dA

    # 2. 窗口可见，静置
    $motionB = Count-Motion 'visible'
    $dB = Start-Deckline 'visible'
    Wait-Watch $dB (New-Watch) $Settle
    $settledB = Now-Ms
    $lookB = New-Watch
    $c0 = Cpu-Now $dB
    $m0 = Machine-Now
    $fromB = Now-Ms
    Wait-Watch $dB $lookB $Idle
    $toB = Now-Ms
    $cpuB = Cpu-Between $c0 (Cpu-Now $dB)
    $machineB = Machine-Between $m0 (Machine-Now)
    $memB = Memory-Now $dB
    $hiddenB = -not [DecklineMeasure]::IsWindowVisible($dB.Hwnd)
    $b = Stop-Deckline $dB

    # 3. 藏到托盘，静置
    $motionC = Count-Motion 'hidden'
    $dC = Start-Deckline 'hidden'
    $lookC = New-Watch
    Wait-Watch $dC $lookC $Settle
    $settledC = Now-Ms
    [void][DecklineMeasure]::PostMessageW($dC.Hwnd, $WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Seconds 2
    $hiddenC = -not [DecklineMeasure]::IsWindowVisible($dC.Hwnd)
    $c0 = Cpu-Now $dC
    $m0 = Machine-Now
    $fromC = Now-Ms
    Start-Sleep -Seconds $Idle
    $toC = Now-Ms
    # 结束时再看一次：中途被叫出来过的话，这一段的数不算藏着的
    $hiddenEndC = -not [DecklineMeasure]::IsWindowVisible($dC.Hwnd)
    $cpuC = Cpu-Between $c0 (Cpu-Now $dC)
    $machineC = Machine-Between $m0 (Machine-Now)
    $memC = Memory-Now $dC
    $c = Stop-Deckline $dC

    # 4. 连续滚动（带 --trace，量每帧耗时和帧间隔）
    $motionD = Count-Motion 'scroll'
    $dD = Start-Deckline 'scroll'
    Wait-Watch $dD (New-Watch) $Settle
    $settledD = Now-Ms
    [void][DecklineMeasure]::GetWindowRect($dD.Hwnd, [ref]$rect)
    $memD0 = Memory-Now $dD
    $lookD = New-Watch
    $c0 = Cpu-Now $dD
    $m0 = Machine-Now
    $fromD = Now-Ms
    $notches = Scroll-Steadily $dD $lookD
    $toD = Now-Ms
    $c1 = Cpu-Now $dD
    $m1 = Machine-Now
    $cpuD = Cpu-Between $c0 $c1
    $machineD = Machine-Between $m0 $m1
    # 5. 滚动停下以后，同一个进程接着静置：这一段的重画次数和 CPU，停下后 $After 秒、$AfterLong 秒各量一次私有内存
    $lookQ = New-Watch
    $fromQ = Now-Ms
    Wait-Watch $dD $lookQ $After
    $memD5 = Memory-Now $dD
    Wait-Watch $dD $lookQ ($AfterLong - $After)
    $toQ = Now-Ms
    $cpuQ = Cpu-Between $c1 (Cpu-Now $dD)
    $machineQ = Machine-Between $m1 (Machine-Now)
    $memD60 = Memory-Now $dD
    $e = Stop-Deckline $dD

    # 6. 平时的用法：不带 --trace（不记帧，每帧不等光栅化），另开一个进程同样地滚，量滚动之前、停下后的私有内存和 CPU
    $motionP = Count-Motion 'plain'
    $dP = Start-Deckline 'plain' -Plain
    Wait-Watch $dP (New-Watch) $Settle
    $memP0 = Memory-Now $dP
    $lookP = New-Watch
    $c0 = Cpu-Now $dP
    $m0 = Machine-Now
    $notchesP = Scroll-Steadily $dP $lookP
    $c1 = Cpu-Now $dP
    $m1 = Machine-Now
    $cpuPD = Cpu-Between $c0 $c1
    $machinePD = Machine-Between $m0 $m1
    $lookPQ = New-Watch
    Wait-Watch $dP $lookPQ $After
    $memP5 = Memory-Now $dP
    Wait-Watch $dP $lookPQ ($AfterLong - $After)
    $cpuPQ = Cpu-Between $c1 (Cpu-Now $dP)
    $machinePQ = Machine-Between $m1 (Machine-Now)
    $memP60 = Memory-Now $dP
    Close-Deckline $dP
    $lockedAtEnd = [DecklineMeasure]::Locked()

    # 各段的帧。每次启动的第一帧单列（建交换链、排第一遍文字都在这一帧里），不算进启动段
    $runs = @(@($a, $settledA), @($b, $settledB), @($c, $settledC), @($e, $settledD))
    $firsts = $runs | ForEach-Object { @(Frames-In $_[0] $_[0]['launch'] $_[1]) | Select-Object -First 1 }
    $starts = $runs | ForEach-Object { Frame-Stats @(Frames-In $_[0] $_[0]['launch'] $_[1] | Select-Object -Skip 1) }
    $firstA = Frame-Stats @($firsts[0])
    $startA = $starts[0]
    $idleB = Frame-Stats (Frames-In $b $fromB $toB)
    $idleC = Frame-Stats (Frames-In $c $fromC $toC)
    $scrollFrames = @(Frames-In $e $fromD $toD)
    $scrollE = Frame-Stats $scrollFrames
    $gapE = Gap-Stats $scrollFrames
    $quietE = Frame-Stats (Frames-In $e $fromQ $toQ)

    # 结果表
    $screen = if ($lockedAtStart -and $lockedAtEnd) { '锁着（合成器不播放，窗口可能不重画，数字不代表解锁时）' }
              elseif (-not $lockedAtStart -and -not $lockedAtEnd) { '没锁' }
              else { "中途变了（开始时锁着：$(& $yesNo $lockedAtStart)，结束时锁着：$(& $yesNo $lockedAtEnd)）" }

    ''
    "Deckline 占用，$(Get-Date -Format 'yyyy-MM-dd HH:mm')"
    ''
    "- 屏幕：$screen"
    "- 系统缩放 $([DecklineMeasure]::GetDpiForSystem() * 100 / 96)%，主显示器工作区 $($wa.Width)×$($wa.Height)，Deckline 窗口 $($rect.R - $rect.L)×$($rect.B - $rect.T)（像素）"
    "- 每项都是新开的进程，启动后先等 $Settle 秒再量；每一段只算开始于这一段之内的帧。一帧的耗时：从开始重画到这一帧光栅化完、交给系统、动效图层摆好，含呈现（呈现不等垂直同步）；界面线程的耗时是其中减去等 WARP 光栅化的那一段"
    ''
    '| 静置 | 这一段的重画次数 | CPU（占一个核） | 私有工作集 | 私有字节（参考） | 当时 Orca 里 | 鼠标 |'
    '|---|---|---|---|---|---|---|'
    "| 显示着，静置 $Idle 秒（藏着：$(& $yesNo $hiddenB)） | $($idleB.N)$(Kept-Note $b) | $cpuB | $($memB.WsPrivate) | $($memB.Private) | $motionB | $(Cursor-Note $lookB) |"
    "| 藏到托盘，静置 $Idle 秒（藏着：开始 $(& $yesNo $hiddenC)、结束 $(& $yesNo $hiddenEndC)） | $($idleC.N)$(Kept-Note $c) | $cpuC | $($memC.WsPrivate) | $($memC.Private) | $motionC | 藏起前 $(Cursor-Note $lookC) |"
    ''
    '| 每帧耗时 | 帧数 | 界面线程 平均 ms | 界面线程 第 95 百分位 ms | 界面线程 最长 ms | 含光栅化（参考）平均 / 第 95 百分位 / 最长 ms | 其中等光栅化 ms（平均 / 最长） | 当时 Orca 里 | 鼠标 |'
    '|---|---|---|---|---|---|---|---|---|'
    "| 启动后的第一帧（单列，不算进下面各段） | $(Frame-Cells $firstA) | $motionA | $(Cursor-Note $lookA) |"
    "| 启动段：第一帧之后到第 $Settle 秒（只启动那次） | $(Frame-Cells $startA) | $motionA | $(Cursor-Note $lookA) |"
    "| 连续滚动 $ScrollSecs 秒（$notches 格）和之后的 1 秒 | $(Frame-Cells $scrollE (Kept-Note $e)) | $motionD | $(Cursor-Note $lookD) |"
    "| 可见静置那 $Idle 秒里画的帧 | $(Frame-Cells $idleB) | $motionB | $(Cursor-Note $lookB) |"
    ''
    '| 连续滚动那一段的帧间隔 | 间隔数 | 平均 ms | 第 95 百分位 ms | 最长 ms | 超过 100 ms 的停顿 | 显示器刷新率 |'
    '|---|---|---|---|---|---|---|'
    "| 相邻两帧开始的时刻之差 | $($gapE.N) | $($gapE.Avg) | $($gapE.P95) | $($gapE.Max) | $($gapE.Pauses) 次 | $(Refresh-Rates) |"
    ''
    "| 滚动停下以后（从最后一格滚轮之后 1 秒算起，动画早已走完） | 这一段的重画次数 | CPU（占一个核） | 私有工作集：滚动之前 / 停下后 $After 秒 / 停下后 $AfterLong 秒 | 私有字节（参考）：同上 | 当时 Orca 里 | 鼠标 |"
    '|---|---|---|---|---|---|---|'
    "| 带 --trace（每帧等光栅化画完）：连续滚动那一段之后接着静置 $AfterLong 秒，同一个进程 | $($quietE.N) | $cpuQ | $($memD0.WsPrivate) / $($memD5.WsPrivate) / $($memD60.WsPrivate) | $($memD0.Private) / $($memD5.Private) / $($memD60.Private) | $motionD | $(Cursor-Note $lookQ) |"
    "| 不带 --trace（平时的用法）：另开一个进程同样滚 $ScrollSecs 秒（$notchesP 格），停下后静置 $AfterLong 秒 | —（不带 --trace 不记帧） | $cpuPQ | $($memP0.WsPrivate) / $($memP5.WsPrivate) / $($memP60.WsPrivate) | $($memP0.Private) / $($memP5.Private) / $($memP60.Private) | $motionP | $(Cursor-Note $lookPQ) |"
    ''
    "- 启动后的第一帧，四次启动依次：界面线程 $(($firsts | ForEach-Object { '{0:N2}' -f ($_.Ms - $_.Raster) }) -join '、') ms，含光栅化 $(($firsts | ForEach-Object { '{0:N2}' -f $_.Ms }) -join '、') ms"
    "- 启动段（不含第一帧），四次启动依次：帧数 $(($starts | ForEach-Object { $_.N }) -join '、')；界面线程最长 $(($starts | ForEach-Object { $_.Ui.Max }) -join '、') ms"
    "- 连续滚动期间 CPU：带 --trace $cpuD，不带 $cpuPD（鼠标在窗口上 $($lookP.CursorOn)/$($lookP.Samples) 次取样）"
    "- 全机 CPU（所有核平均）：显示着静置 $machineB，藏着静置 $machineC，连续滚动 $machineD，滚动停下以后 $machineQ；不带 --trace 那次连续滚动 $machinePD，停下以后 $machinePQ"
    "- 冷启动到列表出现：$(Cold-Ms $a) ms（四次启动依次：$(Cold-Ms $a)、$(Cold-Ms $b)、$(Cold-Ms $c)、$(Cold-Ms $e) ms）；当时 Orca 里 $motionA"
}
finally {
    foreach ($p in $started) {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
    }
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
