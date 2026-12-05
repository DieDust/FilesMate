using System;
using System.IO;
using System.Linq;
using System.Collections.Generic;
using System.Diagnostics;
using System.Security.Principal;
using System.Runtime.InteropServices;
using System.Threading;
namespace FilesMate.Setup {
 internal sealed class CloseCandidate {
  internal int Id; internal long Started; internal string Path; internal string UserSid; internal bool HasWindow; internal bool HasExitContract;
 }
 internal interface IGracefulProcessAccess {
  IList<CloseCandidate> Snapshot();
  // False means the process or its exit endpoint went away before a request.
  bool RequestWindowClose(CloseCandidate candidate);
  void WaitSlice();
  long ElapsedMilliseconds { get; }
 }
 internal static class GracefulClosePolicy {
  internal static bool ShouldLaunch(bool installCommitted,bool userOptedIn){return installCommitted&&userOptedIn;}
  internal static void CloseAndWait(IGracefulProcessAccess access,string currentUser,string root,ISet<string> ownedPaths,int timeoutMs,
    CancellationToken cancel=default(CancellationToken),Func<string> unidentifiedBlocker=null) {
   if(timeoutMs<1||timeoutMs>120000)throw new ArgumentOutOfRangeException("timeoutMs");
   long start=access.ElapsedMilliseconds;
   var requested=new Dictionary<string,bool>(StringComparer.OrdinalIgnoreCase);
   while(true){
    cancel.ThrowIfCancellationRequested();
    var remaining=access.Snapshot();
    cancel.ThrowIfCancellationRequested();
    // Validate the whole set before requesting anything. Same-binary helpers without
    // the exact tray endpoint are wait-only; a late startup endpoint is retried.
    foreach(var p in remaining) Validate(p,currentUser,root,ownedPaths);
    if(remaining.Count==0){
     string blocker=unidentifiedBlocker==null?null:unidentifiedBlocker();
     cancel.ThrowIfCancellationRequested();
     if(blocker==null)return;
     if(access.ElapsedMilliseconds-start>=timeoutMs)throw new IOException(blocker);
     access.WaitSlice();
     continue;
    }
    foreach(var p in remaining.Where(p=>(p.HasWindow||p.HasExitContract)&&IsMainApplication(p.Path))){
     string key=p.Id+"|"+p.Started+"|"+p.Path;
     if(requested.ContainsKey(key))continue;
     var now=access.Snapshot().FirstOrDefault(x=>x.Id==p.Id);
     if(now==null)continue;
     Validate(now,currentUser,root,ownedPaths);
     if(now.Started!=p.Started||!String.Equals(now.Path,p.Path,StringComparison.OrdinalIgnoreCase))throw new IOException("Process identity changed; close manually and retry.");
     cancel.ThrowIfCancellationRequested();
     if(!now.HasWindow&&!now.HasExitContract)continue;
     if (access.RequestWindowClose(now)) requested.Add(key,now.HasExitContract);
    }
    if(access.ElapsedMilliseconds-start>=timeoutMs){
     if(!remaining.Any(p=>IsMainApplication(p.Path)))
      throw new IOException("FilesMate \u4e3b\u7a0b\u5e8f\u5df2\u9000\u51fa\uff0c\u4ecd\u6709\u672c\u5b89\u88c5\u7684\u540e\u53f0\u4efb\u52a1\u5728\u6536\u5c3e\u3002\u8bf7\u7b49\u4efb\u52a1\u7ed3\u675f\u540e\u91cd\u8bd5\u3002");
     if(remaining.Any(p=>IsMainApplication(p.Path)&&p.UserSid!=currentUser))
      throw new IOException("无法向所选安装的 FilesMate 发送退出请求。请从该实例的通知区域菜单正常退出后重试。");
     if(!remaining.Any(p=>{
       bool sentExit;
       return requested.TryGetValue(p.Id+"|"+p.Started+"|"+p.Path,out sentExit)&&sentExit;
      }))
      throw new IOException("FilesMate \u4ecd\u5728\u540e\u53f0\u8fd0\u884c\u3002\u8bf7\u5728 Windows \u901a\u77e5\u533a\u57df\u7684 FilesMate \u83dc\u5355\u4e2d\u9009\u62e9\u300c\u9000\u51fa FilesMate\u300d\uff0c\u7136\u540e\u91cd\u8bd5\u3002");
     throw new IOException("已向 FilesMate 发送退出请求，程序仍在运行。请等它完全退出后重试。");
    }
    access.WaitSlice();
   }
  }
  internal static bool IsMainApplication(string path){string n=System.IO.Path.GetFileName(path);return String.Equals(n,"filesmate-rust.exe",StringComparison.OrdinalIgnoreCase)||String.Equals(n,"filesmate_rust.exe",StringComparison.OrdinalIgnoreCase);}
  private static void Validate(CloseCandidate p,string sid,string root,ISet<string> owned){
   if(p==null||p.Id<=0||p.Started<=0||((p.HasWindow||p.HasExitContract)&&p.UserSid!=sid)||!InstallDiscovery.IsInstallProcessPath(root,p.Path)||!owned.Contains(System.IO.Path.GetFullPath(p.Path)))throw new IOException("Process ownership is not proven; no close request is allowed.");
  }
 }
 internal sealed class WindowsGracefulProcessAccess:IGracefulProcessAccess {
  private readonly string root;private readonly string sid;private readonly Dictionary<string,string> owned;private readonly Stopwatch clock=Stopwatch.StartNew();private readonly HashSet<string> verified=new HashSet<string>(StringComparer.OrdinalIgnoreCase);
  private readonly string[] names;
  private readonly string verifiedTrayExecutable;
  private readonly HashSet<string> unidentifiedNames=new HashSet<string>(StringComparer.OrdinalIgnoreCase);
  internal WindowsGracefulProcessAccess(string target,OwnerMarker marker){
   root=Path.GetFullPath(target);sid=WindowsIdentity.GetCurrent().User.Value;owned=new Dictionary<string,string>(StringComparer.OrdinalIgnoreCase);
   if (marker.HasVerifiedTrayExit) verifiedTrayExecutable = Path.Combine(root, "filesmate-rust.exe");
   foreach(var f in marker.Files.Where(f=>f.Path.EndsWith(".exe",StringComparison.OrdinalIgnoreCase))){string p=Path.GetFullPath(Path.Combine(root,f.Path.Replace('/',Path.DirectorySeparatorChar)));if(!InstallDiscovery.IsInstallProcessPath(root,p))throw new IOException("Owned executable escapes target.");owned.Add(p,f.Sha256);}
   names=owned.Keys.Select(p=>Path.GetFileNameWithoutExtension(p)).Distinct(StringComparer.OrdinalIgnoreCase).ToArray();
  }
  internal void Run(CancellationToken cancel=default(CancellationToken)){
   GracefulClosePolicy.CloseAndWait(this,sid,root,new HashSet<string>(owned.Keys,StringComparer.OrdinalIgnoreCase),120000,cancel,
    ()=>InstallDiscovery.FindExecutableBlocker(owned.Keys,unidentifiedNames));
   cancel.ThrowIfCancellationRequested();
   InstallDiscovery.RequireClosedProcesses(root,owned.Keys);
  }
  public long ElapsedMilliseconds{get{return clock.ElapsedMilliseconds;}}
  public void WaitSlice(){Thread.Sleep(100);}
  private CloseCandidate Read(Process p, bool verifyOwner)
  {
   var image = InstallDiscovery.ReadRunningInstallImage(p.Id, root, verifyOwner);
   if (image == null) return null;
   string expected;
   if (!owned.TryGetValue(image.Path, out expected))
    throw new IOException("Running executable is not owned by this installation.");
   string key = p.Id + "|" + image.Started + "|" + image.Path;
   if (!verified.Contains(key))
   {
    SetupCore.EnsureNoReparsePointsInExistingPath(image.Path);
    if (!String.Equals(SetupCore.Sha256File(image.Path), expected, StringComparison.OrdinalIgnoreCase))
     throw new IOException("Running executable no longer matches owner manifest.");
    verified.Add(key);
   }
   bool mayRequestExit = verifyOwner && image.UserSid == sid && GracefulClosePolicy.IsMainApplication(image.Path);
   bool trayExit = mayRequestExit && HasTrayExit(image.Path, expected);
   return new CloseCandidate
   {
    Id = p.Id, Started = image.Started, Path = image.Path, UserSid = image.UserSid,
    HasWindow = mayRequestExit && !trayExit && p.MainWindowHandle != IntPtr.Zero,
    HasExitContract = trayExit && FindVerifiedTray(p.Id) != IntPtr.Zero
   };
  }

  private bool HasTrayExit(string path, string sha)
  {
   return String.Equals(path, verifiedTrayExecutable, StringComparison.OrdinalIgnoreCase) || SupportsTrayExit(sha);
  }

  public IList<CloseCandidate> Snapshot()
  {
   var result = new List<CloseCandidate>();
   unidentifiedNames.Clear();
   foreach (string name in names)
   {
    bool verifyOwner = GracefulClosePolicy.IsMainApplication(name + ".exe");
    foreach (var p in Process.GetProcessesByName(name))
    {
     using (p)
     {
      try
      {
       var candidate = Read(p, verifyOwner);
       if (candidate != null) result.Add(candidate);
      }
      catch (InstallDiscovery.ProcessPathDenied) { unidentifiedNames.Add(name); }
      catch (InvalidOperationException)
      {
       try
       {
        if (InstallDiscovery.ReadRunningInstallImage(p.Id, root, false) != null) throw;
       }
       catch (InstallDiscovery.ProcessPathDenied) { unidentifiedNames.Add(name); }
      }
     }
    }
   }
   return result;
  }
  // Only binary identities reviewed against the existing tray exit implementation.
  internal static bool SupportsTrayExit(string sha) {
   return String.Equals(sha,"bd3bbb04a2c55fc2ced16d6c885630e82c333488a521cd91d9fb864e2b9cf01d",StringComparison.OrdinalIgnoreCase) || String.Equals(sha,"7629e05844fc77b13422e7165ac4db3cbd3bd46db10be0e2e91753a9fe5be38b",StringComparison.OrdinalIgnoreCase) || String.Equals(sha,"ff0ca080298cfefeb06f58efe251f8a489b7db2cac67a5a32769989e33f4fa99",StringComparison.OrdinalIgnoreCase) || String.Equals(sha,"2218463e7d3178dcc8d2c32e2d2b5c79c9f297888b0d0127e44ae4bc79e67529",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"faae76750e3b254be1b309c31f27cdbe12b1df32bdd90473244e50ea84507815",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"0ccf861d4bdab1ce43cbe071a7a9fb543f064f51be9b4ea3f0d8afbbe01e35f9",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"9b646e23ae3e8864c371ff48c44f3fd8d4d22380581d4f94d7682aeee6ef0b82",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"db2e59aee85f12da864fed9be407ad5d1327037a2f14543afa447fe835931924",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"2d556e74274a8802a77d73cd834924d1d5a007359b85edbcd63eab55332162e5",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"811fba703537cd5f521737e307ace84949ba6d8fc6aa41175fd0675423e6aa06",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"1404d9aad457076a6a87537d70681d045083a1904dbbcd0731b7321f8e407028",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"75689bb06ecdce13b363c06d22d8611880ae58096e9ae7d0eb758b1e057f9fe1",StringComparison.OrdinalIgnoreCase)
    || String.Equals(sha,"14e2c285788abbcdcf248e10585b25f318be4a3894c94e55116aac7479db45b3",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"8922655349633df98e7b93ac92a509fa42db9c692df93a9a358c8e2437a95424",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"16570ae80a274d978646e045fabda6f4a54cb4e330b9b316044683430aaef9c9",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"d65e2102fc8f29733073c5718f809774247ed7cbef86280a8feeb6ab33b6a177",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"bb387a76423ede499f2994fd292e83bc23bfd20228ffd35d3b681c78d07f5d9a",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"53c85b3b81601fed4cbbfc0e1ec0b3ebd768b2d4e12dc1223d73eda4d8dec04a",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"be29fd6881b7690444b5384d4b49dd322eba7e629063507f93f7b142e3463d6e",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"477c1bd940b17f22b3734d514692fc10daf7017780ccc316c5ee7dbb2a65c5e0",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"c0dcee36e58d99d5a44890b97f90dc5c374485fc60e256eab46f9d247c58b6be",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"b08b073541fa9acf93561fd7b0182047f02a4e335610db34468b5c7e5999cafd",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"e9c53cf1ae3c17e5fd94c4214e50dfa95e48157a0fe45d0b4c3533c836de9d74",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"df94547015bad0f065cbc2ad847e3df4e64e073ef274dae61315ea5ffc7b3134",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"6fa29e6b8aa22f368ef3cb8545d17e66b9ac41705fe2c62180c2ee0605ecb8cd",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"12166188fa08c0a412775c9f95a40736757911d2aeabc6f4a2b3d5ed64e48f00",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"d4e73b65f226df435e522c7b6b3fda558936a4dc69b269631c1f2249b6faf91b",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"907e869c361af2cb777a03c3673ab25523e6d28ed72e2065d2485ab17b1f4719",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"6b21438a24b419571c20dfea3dd485c98f3c280c29250e84e9a6a98b53533cb1",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"18816253bc4f5244cdefff1471a79a28d4ece7634ba0d9762e70956ca02c38b4",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"ce47bcd0341810a6c890c2cb37c5a319bbfea5393274bb24d4d8e01666b05f3e",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"3780b9ed759bdc51bb0dd44d6267d99c5d082214aebcbffb799da8b5d4a7eada",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"0015e2f27f15a907b494f894906a9aada618e7308c54196df6ef124b95410dcb",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"828eebe1eae799ebdc9fddf994ff86ef8d38f3707b50a512ffc9b9011952946c",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"df063d08209fd4e9cc883972bd0fd4bea65292aa7dd3a9e1100602d03262c05d",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"2de8aaa8bf1a50298d8159d76d7422ef31fcd00762c37f9baa6c38eff2fa19db",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"3e9c856efc1313ed6840b9a0a04fb3aa34160f55731ba61e6107375291c946c0",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"c62bbaca8ad1e025cffdfda435e4afb80880e1a0f9c35b4968be540ec6d0ad3c",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"3d22b10608bdb6b0294214df1dd2230e9ecf5340979ea8d428d9503b618b92e2",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"b04c9336309aec91d07dc86e3340a365f6dd1002541a25201b27f65b12b0a93a",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"ba55b8166dc8c020efbe4f5a91779c29dce08a1ef704a90443ce66919b954ed7",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"2a2f48e71ef036d59ff48a8885c6db92dea2131ba43eb70ed8c52b01504da36c",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"879628f6af4a81c8558bc09b1ce7f6e7533471b3e27335dd8e5df18c695c0088",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"35b9bddcb4813213a8e7d348139b3ed6743b7ffde506c342b87aed658c5f2962",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"185f2ac1971fecae26840d64d4e6451be9d9f89f53143eea570339f12c133b8e",StringComparison.OrdinalIgnoreCase)
     || String.Equals(sha,"7a92741081c305bfc506f00ffd67c769e14f7c5ba89116a4a93917622a9be6e2",StringComparison.OrdinalIgnoreCase);
  }
  [DllImport("user32.dll",CharSet=CharSet.Unicode,SetLastError=true)]private static extern IntPtr FindWindow(string cls,string title);
  [DllImport("user32.dll",SetLastError=true)]private static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)]private static extern int GetClassName(IntPtr hwnd,System.Text.StringBuilder text,int count);
  [DllImport("user32.dll",SetLastError=true)]private static extern IntPtr SendMessageTimeout(IntPtr hwnd,uint msg,UIntPtr w,IntPtr l,uint flags,uint timeout,out UIntPtr result);
  private static IntPtr FindVerifiedTray(int pid){
   string cls="FilesMate.Rust.Tray."+pid;IntPtr hwnd=FindWindow(cls,"FilesMate owned notification icon");uint owner;var actual=new System.Text.StringBuilder(256);
   return hwnd!=IntPtr.Zero&&GetWindowThreadProcessId(hwnd,out owner)!=0&&owner==(uint)pid&&GetClassName(hwnd,actual,actual.Capacity)!=0&&actual.ToString()==cls?hwnd:IntPtr.Zero;
  }
  public bool RequestWindowClose(CloseCandidate expected)
  {
   Process process;
   try { process = Process.GetProcessById(expected.Id); }
   catch (ArgumentException) { return false; } // It already exited.
   using (process)
   {
    var now = Read(process, true);
    if (now == null) return false;
    if (now.Started != expected.Started || now.UserSid != sid ||
        !String.Equals(now.Path, expected.Path, StringComparison.OrdinalIgnoreCase))
     throw new IOException("Process identity changed before close.");
    if (!GracefulClosePolicy.IsMainApplication(now.Path))
     throw new IOException("Background helpers may only be awaited, never sent close commands.");
    if (HasTrayExit(now.Path, owned[now.Path]))
    {
     IntPtr hwnd = FindVerifiedTray(now.Id);
     if (hwnd == IntPtr.Zero) return false;
     var latest = InstallDiscovery.ReadRunningInstallImage(now.Id, root, true);
     if (latest == null) return false;
     if (latest.Started != now.Started || latest.UserSid != sid ||
         !String.Equals(latest.Path, now.Path, StringComparison.OrdinalIgnoreCase) ||
         !String.Equals(SetupCore.Sha256File(now.Path), owned[now.Path], StringComparison.OrdinalIgnoreCase))
      throw new IOException("Application identity changed before exit request.");
     // A close request to the other FilesMate process can retire this tray
     // endpoint while the process is still finishing shutdown.
     IntPtr currentTray = FindVerifiedTray(now.Id);
     if (currentTray == IntPtr.Zero) return false;
     if (currentTray != hwnd)
      throw new IOException("Application identity changed before exit request.");
     UIntPtr result;
     if (SendMessageTimeout(hwnd, 0x0111, new UIntPtr(2), IntPtr.Zero, 0x0002 | 0x0020, 2000, out result) == IntPtr.Zero)
     {
      int error = Marshal.GetLastWin32Error();
      if (error != 5 && FindVerifiedTray(now.Id) == IntPtr.Zero) return false;
      string reason = error == 5 ? "Windows 未允许更新器请求所选安装退出" : "所选安装的 FilesMate 未响应退出请求";
      throw new IOException(reason + "（PID " + now.Id + "，Windows " + error + "）。请从该实例的通知区域菜单正常退出后重试。");
     }
     return true;
    }
    // Unknown legacy executables have no assumed private command contract.
    if (!now.HasWindow) return false;
    if (!process.CloseMainWindow())
     throw new IOException("Application did not accept normal close; close it manually and retry.");
    return true;
   }
  }
 }
}
