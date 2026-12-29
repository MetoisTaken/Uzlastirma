# Pencereyi fareyi ve klavyeyi ele geçirmeden süren ortak işlevler (Windows PowerShell 5.1).
# Değerler UI Automation ile yazılır, tıklamalar pencere iletisiyle gönderilir, görüntü
# PrintWindow ile alınır. Bilgisayar başında çalışırken de çalıştırılabilir.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
# Aynı anda iki sınama pencere açarsa tıklamalar kaybolabiliyor; bütün klasörlerdeki sınamalar sıraya girer.
if ($env:UZ_QA_KILIT -ne '1') {
    $script:QaLock = New-Object Threading.Mutex $false, 'Local\UzlastirmaPencereSinamasi'
    try { if (-not $script:QaLock.WaitOne([TimeSpan]::FromMinutes(15))) { throw 'Başka bir pencere sınaması 15 dakikadır bitmedi.' } }
    catch [Threading.AbandonedMutexException] { }
}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type -ReferencedAssemblies System.Drawing @'
using System; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices; using System.Text;
public static class QaWin {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] struct MONITORINFO { public int cbSize; public RECT Monitor, Work; public int Flags; }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr h, uint flags);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern bool GetMonitorInfo(IntPtr monitor, ref MONITORINFO info);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int size);
  [DllImport("dwmapi.dll", EntryPoint="DwmGetWindowAttribute")] static extern int DwmGetWindowInt(IntPtr h, int a, out int value, int size);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  public static void Dpi() { SetProcessDpiAwarenessContext((IntPtr)(-4)); }
  public static IntPtr[] Windows(int pid) {
    var list = new System.Collections.Generic.List<IntPtr>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) list.Add(h); return true; }, IntPtr.Zero);
    return list.ToArray();
  }
  public static string Class(IntPtr h) { var s = new StringBuilder(200); GetClassName(h, s, 200); return s.ToString(); }
  public static int[] Origin(IntPtr h) { var p = new POINT(); ClientToScreen(h, ref p); return new[] { p.X, p.Y }; }
  public static int[] Client(IntPtr h) { RECT r; GetClientRect(h, out r); return new[] { r.R, r.B }; }
  public static RECT Bounds(IntPtr h) { RECT r; if (DwmGetWindowAttribute(h, 9, out r, Marshal.SizeOf(typeof(RECT))) != 0) GetWindowRect(h, out r); return r; }
  public static RECT WorkArea(IntPtr h) {
    var info = new MONITORINFO { cbSize = Marshal.SizeOf(typeof(MONITORINFO)) };
    if (!GetMonitorInfo(MonitorFromWindow(h, 2), ref info)) throw new InvalidOperationException("Window work area not found.");
    return info.Work;
  }
  public static int ImmersiveDarkMode(IntPtr h) {
    int value; int result = DwmGetWindowInt(h, 20, out value, sizeof(int));
    if (result != 0) result = DwmGetWindowInt(h, 19, out value, sizeof(int));
    return result == 0 ? value : -1;
  }
  public static void Maximize(IntPtr h) { PostMessage(h, 0x112, (IntPtr)0xF030, IntPtr.Zero); }
  public static void Restore(IntPtr h) { PostMessage(h, 0x112, (IntPtr)0xF120, IntPtr.Zero); }
  public static void Move(IntPtr h, int x, int y) { SetWindowPos(h, IntPtr.Zero, x, y, 0, 0, 0x0015); }
  public static void Size(IntPtr h, int w, int t) { RECT o, c; GetWindowRect(h, out o); GetClientRect(h, out c); SetWindowPos(h, IntPtr.Zero, 0, 0, w + (o.R-o.L-c.R), t + (o.B-o.T-c.B), 0x0016); }
  static IntPtr LP(int x, int y) { return (IntPtr)((y << 16) | (x & 0xFFFF)); }
  public static void Hover(IntPtr h, int x, int y) { PostMessage(h, 0x200, IntPtr.Zero, LP(x, y)); }
  public static void Down(IntPtr h, int x, int y) { PostMessage(h, 0x201, (IntPtr)1, LP(x, y)); }
  public static void Up(IntPtr h, int x, int y) { PostMessage(h, 0x202, IntPtr.Zero, LP(x, y)); }
  [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr m);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetMenuString(IntPtr m, uint i, StringBuilder s, int n, uint f);
  public static string[] MenuItems(int pid) {
    foreach (var h in Windows(pid)) if (Class(h) == "#32768") {
      var menu = SendMessage(h, 0x1E1, IntPtr.Zero, IntPtr.Zero); var list = new System.Collections.Generic.List<string>();
      for (uint i = 0; i < GetMenuItemCount(menu); i++) { var s = new StringBuilder(200); GetMenuString(menu, i, s, 200, 0x400); if (s.Length > 0) list.Add(s.ToString()); }
      return list.ToArray();
    }
    return new string[0];
  }
  public static void RightClick(IntPtr h, int x, int y) { Hover(h, x, y); PostMessage(h, 0x204, (IntPtr)2, LP(x, y)); PostMessage(h, 0x205, IntPtr.Zero, LP(x, y)); }
  public static void Key(IntPtr h, int vk, int scan) { PostMessage(h, 0x100, (IntPtr)vk, (IntPtr)(1 | (scan << 16))); PostMessage(h, 0x101, (IntPtr)vk, (IntPtr)unchecked((int)(0xC0000001 | (uint)(scan << 16)))); }
  public static void CtrlKey(IntPtr h, int vk, int scan) {
    PostMessage(h, 0x100, (IntPtr)0x11, (IntPtr)(1 | (0x1D << 16)));
    PostMessage(h, 0x100, (IntPtr)vk, (IntPtr)(1 | (scan << 16)));
    PostMessage(h, 0x101, (IntPtr)vk, (IntPtr)unchecked((int)(0xC0000001 | (uint)(scan << 16))));
    PostMessage(h, 0x101, (IntPtr)0x11, (IntPtr)unchecked((int)(0xC0000001 | (uint)(0x1D << 16))));
  }
  public static void Wheel(IntPtr h, int x, int y, int d) { var o = Origin(h); Hover(h, x, y); PostMessage(h, 0x20A, (IntPtr)(d << 16), LP(o[0] + x, o[1] + y)); }
  public static void Close(IntPtr h) { PostMessage(h, 0x10, IntPtr.Zero, IntPtr.Zero); }
  public static void Shot(IntPtr h, string path) {
    RECT r; GetWindowRect(h, out r); var o = Origin(h); var c = Client(h);
    int fw = Math.Max(1, r.R - r.L), fh = Math.Max(1, r.B - r.T);
    using (var full = new Bitmap(fw, fh)) {
      using (var g = Graphics.FromImage(full)) { var dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); }
      int ox = Math.Max(0, Math.Min(o[0] - r.L, fw - 1));
      int oy = Math.Max(0, Math.Min(o[1] - r.T, fh - 1));
      int cw = Math.Max(1, Math.Min(c[0], fw - ox));
      int ch = Math.Max(1, Math.Min(c[1], fh - oy));
      using (var client = full.Clone(new Rectangle(ox, oy, cw, ch), PixelFormat.Format24bppRgb)) client.Save(path, ImageFormat.Png);
    }
  }
}
'@
[QaWin]::Dpi()
$script:Off = @(-32000, -32000)
$UiaElement = [System.Windows.Automation.AutomationElement]
$CT = [System.Windows.Automation.ControlType]
$Scope = [System.Windows.Automation.TreeScope]

function Start-App {
    param([string]$Exe, [string]$Data, [hashtable]$Env = @{}, [string]$Theme = 'light', [string]$Size = '1366,860', [int]$X = 40, [int]$Y = 20, [switch]$PreservePreferences)
    if (-not $PreservePreferences) {
        $dir = Join-Path $Data 'Veriler'
        New-Item -ItemType Directory -Force $dir | Out-Null
        # Program bu dosyaları gizler; .NET gizli dosyanın üzerine yazamaz.
        Get-ChildItem -LiteralPath $dir -Force -Filter '.uzlastirma-*' | ForEach-Object { $_.Attributes = 'Normal' }
        [IO.File]::WriteAllText((Join-Path $dir '.uzlastirma-theme'), $Theme)
        [IO.File]::WriteAllText((Join-Path $dir '.uzlastirma-window'), $Size)
    }
    $info = New-Object Diagnostics.ProcessStartInfo $Exe, ('--data-dir "' + $Data + '"')
    $info.UseShellExecute = $false; $info.CreateNoWindow = $true
    $info.EnvironmentVariables['UZ_REDUCED_MOTION'] = '1'
    $info.EnvironmentVariables['UZ_DISABLE_UPDATE_CHECK'] = '1'
    foreach ($k in $Env.Keys) { $info.EnvironmentVariables[$k] = [string]$Env[$k] }
    $p = [Diagnostics.Process]::Start($info)
    $app = [pscustomobject]@{ Process = $p; Id = $p.Id; Handle = [IntPtr]::Zero; Root = $null }
    for ($i = 0; $i -lt 200 -and $app.Handle -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 50
        foreach ($h in [QaWin]::Windows($p.Id)) { if ([QaWin]::Class($h) -eq 'Window Class') { $app.Handle = $h } }
        if ($p.HasExited) { throw "Program açılırken kapandı (kod $($p.ExitCode))" }
    }
    if ($app.Handle -eq [IntPtr]::Zero) { throw 'Pencere bulunamadı' }
    Start-Sleep -Milliseconds 350
    $app.Root = $UiaElement::FromHandle($app.Handle)
    return $app
}
function Stop-App($app) { if (-not $app.Process.HasExited) { $app.Process.Kill(); $app.Process.WaitForExit(3000) | Out-Null } }
function Find-All($app, [string]$Name, $Type = $null) {
    $cond = New-Object System.Windows.Automation.PropertyCondition $UiaElement::NameProperty, $Name
    if ($Type) { $cond = New-Object System.Windows.Automation.AndCondition $cond, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $Type) }
    @($app.Root.FindAll($Scope::Descendants, $cond))
}
function Find-One($app, [string]$Name, $Type = $null, [int]$Index = 0, [int]$Wait = 1500) {
    $until = (Get-Date).AddMilliseconds($Wait)
    do { $all = @(Find-All $app $Name $Type); if ($all.Count -gt $Index) { return $all[$Index] }; Start-Sleep -Milliseconds 60 } while ((Get-Date) -lt $until)
    throw "Ekranda bulunamadı: $Name"
}
function Get-Edits($app) { @($app.Root.FindAll($Scope::Descendants, (New-Object System.Windows.Automation.PropertyCondition $UiaElement::ControlTypeProperty, $CT::Edit))) }
function Center($app, $el) {
    $r = $el.Current.BoundingRectangle; $o = [QaWin]::Origin($app.Handle)
    @([int]($r.X + $r.Width / 2 - $o[0]), [int]($r.Y + $r.Height / 2 - $o[1]))
}
function Click-At($app, [int]$X, [int]$Y, [int]$Pause = 180) {
    [QaWin]::Hover($app.Handle, $X, $Y); Start-Sleep -Milliseconds 30
    # Beklerken gerçek farenin konumu gelmiş olabilir; konum tıklamayla aynı anda yeniden gönderilir.
    [QaWin]::Hover($app.Handle, $X, $Y); [QaWin]::Down($app.Handle, $X, $Y); [QaWin]::Up($app.Handle, $X, $Y); Start-Sleep -Milliseconds $Pause
}
function Click-Name($app, [string]$Name, $Type = $null, [int]$Index = 0, [int]$Pause = 180) {
    $c = Center $app (Find-One $app $Name $Type $Index); Click-At $app $c[0] $c[1] $Pause
}
function Get-Text($el) { $el.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value }
function Set-Text($el, [string]$Value) { $el.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Value); Start-Sleep -Milliseconds 60 }
function Test-Name($app, [string]$Name) { (@(Find-All $app $Name)).Count -gt 0 }
function Save-Shot($app, [string]$Path) { Start-Sleep -Milliseconds 120; [QaWin]::Shot($app.Handle, $Path) }
