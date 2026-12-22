# Audio sessions of one process tree and the package identity, as the volume mixer and Task Manager see them.
# usage: sessions.ps1 -Root <pid of vervalivo.exe> [-SetVolume 0.37]
param([int]$Root, [double]$SetVolume = -1)
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Text; using System.Collections.Generic;
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class Enumerator {}
[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface IEnum { int A(); int GetDefault(int flow, int role, out IDev d); }
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface IDev { int Activate(ref Guid id, int ctx, IntPtr p, [MarshalAs(UnmanagedType.IUnknown)] out object o); }
[Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface IMgr { int A(); int B(); int GetEnum(out ISess e); }
[Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface ISess { int Count(out int n); int Get(int i, out ICtl c); }
[Guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface ICtl { int State(out int s); int Name([MarshalAs(UnmanagedType.LPWStr)] out string n); int SetName(string n, IntPtr c); int Icon([MarshalAs(UnmanagedType.LPWStr)] out string n); int SetIcon(string n, IntPtr c); int Group(out Guid g); int SetGroup(ref Guid g, IntPtr c); int Reg(IntPtr p); int Unreg(IntPtr p); int Id1(out IntPtr p); int Id2(out IntPtr p); int Pid(out int pid); }
[Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface IVol { int Set(float v, IntPtr c); int Get(out float v); }
public static class Audio {
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(int a, bool b, int pid);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern int GetPackageFullName(IntPtr h, ref int len, StringBuilder s);
  public static string Package(int pid) { int n = 256; var s = new StringBuilder(256); return GetPackageFullName(OpenProcess(0x1000, false, pid), ref n, s) == 0 ? s.ToString() : ""; }
  public static List<string> List(HashSet<int> pids, int root, double set) {
    var r = new List<string>(); IDev d; ((IEnum)(object)new Enumerator()).GetDefault(0, 0, out d); var g = new Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"); object o; d.Activate(ref g, 23, IntPtr.Zero, out o);
    ISess e; ((IMgr)o).GetEnum(out e); int n; e.Count(out n);
    for (int i = 0; i < n; i++) { ICtl c; e.Get(i, out c); int pid; c.Pid(out pid); if (!pids.Contains(pid)) continue; string name, icon; Guid grp; int st; float v; c.Name(out name); c.Icon(out icon); c.Group(out grp); c.State(out st);
      if (set >= 0 && pid == root) ((IVol)c).Set((float)set, IntPtr.Zero); ((IVol)c).Get(out v);
      r.Add("{\"own\":" + (pid == root ? "true" : "false") + ",\"name\":\"" + name + "\",\"icon\":" + (icon.ToLower().Contains("vervalivo") ? "true" : "false") + ",\"group\":\"" + grp + "\",\"state\":" + st + ",\"volume\":" + v.ToString("0.00", System.Globalization.CultureInfo.InvariantCulture) + "}"); }
    return r; }
}
'@
$all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
$set = New-Object 'System.Collections.Generic.HashSet[int]'; [void]$set.Add($Root)
do { $n = $set.Count; $all | Where-Object { $set.Contains([int]$_.ParentProcessId) } | ForEach-Object { [void]$set.Add([int]$_.ProcessId) } } while ($set.Count -gt $n)
'{"package":"' + [Audio]::Package($Root) + '","sessions":[' + ([Audio]::List($set, $Root, $SetVolume) -join ',') + ']}'
