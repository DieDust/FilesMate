// Independent draft: no volume/service operations. Call only after a bounded
// request has been read from the connected pipe. Never await while impersonating.
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
namespace FilesMate.Lertaro.ProductContract;

public readonly record struct VisibleCandidate(string Path, ulong VolumeSerial, UInt128 FileId);
public enum MetadataVisibilityMode { OrdinaryVisible, ExplicitOwnerAuthorizedMetadata }
public sealed class OrdinaryPipeVisibility : IDisposable
{
    readonly SafeProcessHandle process;
    readonly uint pid;
    readonly string sid;
    readonly Luid authentication;
    readonly ulong creation;
    readonly string root;
    readonly ulong rootVolume;
    readonly UInt128 rootId;
    readonly MetadataVisibilityMode mode;
    // Caller obtains these parameters from the authorized launch, never a search request.
    public OrdinaryPipeVisibility(uint ordinaryPid,string expectedSid):this(ordinaryPid,expectedSid,null,0,0){}
    public OrdinaryPipeVisibility(uint ordinaryPid, string expectedSid, string? scopeRoot,
                                  ulong expectedRootVolume, UInt128 expectedRootId,
                                  MetadataVisibilityMode visibilityMode=MetadataVisibilityMode.OrdinaryVisible)
    {
        if (ordinaryPid==0 || (scopeRoot!=null&&expectedRootId==0)) throw Denied();
        pid=ordinaryPid;sid=expectedSid;root=scopeRoot==null?"":Normalize(scopeRoot);
        rootVolume=expectedRootVolume;rootId=expectedRootId;
        if(!Enum.IsDefined(visibilityMode))throw Denied();mode=visibilityMode;
        process=OpenProcess(0x1000|0x00100000,false,pid); // query limited + synchronize
        try {
            if(process.IsInvalid || !GetProcessTimes(process,out var c,out _,out _,out _))throw Denied();
            creation=c.Value;
            if(!OpenProcessToken(process,8,out var token))throw Denied();
            using(token) authentication=CheckToken(token,expectedSid,false);
            AssertProcessAlive();
        } catch {process.Dispose();throw;}
    }

    // Materialized rows only. No unfiltered path/count is returned on failure.
    // Source/owner incarnation must still be rechecked before serializing the reply.
    public VisibleCandidate[] Filter(NamedPipeServerStream pipe, IReadOnlyList<VisibleCandidate> candidates)
    {
        if(candidates.Count>1000 || (candidates.Count>0&&root.Length==0))throw Denied();
        AssertProcessAlive();
        if(!pipe.IsConnected || !GetNamedPipeClientProcessId(pipe.SafePipeHandle,out var client)||client!=pid)throw Denied();
        using var ordinary=CaptureClientToken(pipe.SafePipeHandle);
        AssertProcessAlive();
        // RunImpersonated restores context; no async/threadpool callback inside.
        return WindowsIdentity.RunImpersonated(ordinary,()=>{
            AssertProcessAlive();
            var visible=new List<VisibleCandidate>();
            foreach(var candidate in candidates) {
                try { if(mode==MetadataVisibilityMode.ExplicitOwnerAuthorizedMetadata?InScope(candidate):CanSee(candidate))visible.Add(candidate); }
                catch(Exception e) when(e is IOException or UnauthorizedAccessException or ArgumentException or System.ComponentModel.Win32Exception) { }
            }
            AssertProcessAlive();return visible.ToArray();
        });
    }
    public void AuthenticateRequest(NamedPipeServerStream pipe)=>Filter(pipe,Array.Empty<VisibleCandidate>());
    // Optional ordinary-visible names policy; this checks visibility, not indexed
    // object freshness. File operations still independently validate fresh identity.
    public string[] FilterPaths(NamedPipeServerStream pipe,IReadOnlyList<string> paths)
    {
        if(root.Length==0||paths.Count>1000)throw Denied();
        AssertProcessAlive();
        if(!pipe.IsConnected||!GetNamedPipeClientProcessId(pipe.SafePipeHandle,out var actual)||actual!=pid)throw Denied();
        using var token=CaptureClientToken(pipe.SafePipeHandle);
        return WindowsIdentity.RunImpersonated(token,()=>{
            AssertProcessAlive();var result=new List<string>();
            foreach(var path in paths)try{
                using var file=OpenMetadata(Normalize(path),false);var id=Identity(file);
                if(CanSee(new(path,id.Volume,id.Id)))result.Add(path);
            }catch(Exception e)when(e is IOException or UnauthorizedAccessException or ArgumentException or System.ComponentModel.Win32Exception){}
            AssertProcessAlive();return result.ToArray();
        });
    }
    public OrdinaryWriter CaptureOrdinaryWriter(NamedPipeServerStream pipe)
    {
        AssertProcessAlive();
        if(!pipe.IsConnected||!GetNamedPipeClientProcessId(pipe.SafePipeHandle,out var actual)||actual!=pid)throw Denied();
        var token=CaptureClientToken(pipe.SafePipeHandle);
        try{AssertProcessAlive();return new OrdinaryWriter(token,()=>{
            AssertProcessAlive();var auth=CheckToken(token,sid,true);
            if(auth.Low!=authentication.Low||auth.High!=authentication.High)throw Denied();
        });}
        catch{token.Dispose();throw;}
    }
    public sealed class OrdinaryWriter : IDisposable
    {
        readonly object gate=new();readonly SafeAccessTokenHandle token;readonly Action authority;
        bool disposed;
        internal OrdinaryWriter(SafeAccessTokenHandle token,Action authority){this.token=token;this.authority=authority;}
        // Only trusted synchronous checkpoint code. No async void, Task or callbacks
        // supplied over IPC. Parent crash denies further writes; previous durable
        // generation remains the recovery point. Graceful Stop keeps parent alive.
        public void Run(Action write)
        {
            lock(gate){ObjectDisposedException.ThrowIf(disposed,this);authority();
                WindowsIdentity.RunImpersonated(token,()=>{authority();write();});}
        }
        public void Dispose(){lock(gate){if(disposed)return;disposed=true;token.Dispose();}}
    }
    // Lifetime source consumes this exact retained process handle, never reopens a
    // PID. Cancel the waiter only when the application session is already closing.
    public Task WaitForParentExitAsync(CancellationToken stopping)
    {
        bool added=false;
        try {
            process.DangerousAddRef(ref added);var handle=process.DangerousGetHandle();
            var task=WaitRetained(handle,stopping);added=false;return task;
        } finally {if(added)process.DangerousRelease();}
    }
    async Task WaitRetained(IntPtr handle,CancellationToken stopping)
    {
        try {
            while(true){stopping.ThrowIfCancellationRequested();uint result=WaitForSingleObjectRaw(handle,0);
                if(result==0)return;if(result!=258)throw Denied();await Task.Delay(250,stopping).ConfigureAwait(false);}
        } finally {process.DangerousRelease();}
    }

    // Selection is fixed by the approved launch, NEVER by incoming request fields.
    // The current single-user whole-volume QA has explicit metadata authorization.
    // Do not imply ordinary read access; file actions still require fresh checks.
    bool InScope(VisibleCandidate candidate)
    {
        string path=Normalize(candidate.Path);
        return candidate.VolumeSerial==rootVolume && candidate.FileId!=0 &&
            (path.Equals(root,StringComparison.OrdinalIgnoreCase)||
             path.StartsWith(root.TrimEnd('\\')+"\\",StringComparison.OrdinalIgnoreCase));
    }

    SafeAccessTokenHandle CaptureClientToken(SafePipeHandle pipe)
    {
        // Impersonation is tied to last successfully read message, so caller must
        // not call this before request read or concurrently read another client.
        if(!ImpersonateNamedPipeClient(pipe))throw Denied();
        SafeAccessTokenHandle? token=null;
        try {
            // QUERY + DUPLICATE + IMPERSONATE for RunImpersonated. This is the
            // client's existing token, not privilege enabling or token elevation.
            if(!OpenThreadToken(GetCurrentThread(),8|2|4,false,out token))throw Denied();
            var auth=CheckToken(token,sid,true);
            if(auth.Low!=authentication.Low||auth.High!=authentication.High)throw Denied();
            var result=token;token=null;return result;
        } finally {
            token?.Dispose();
            // Continuing on a pooled thread with an unknown security context is unsafe.
            // Dedicated helper must fail closed rather than serve another request.
            if(!RevertToSelf())Environment.FailFast("pipe_identity_revert_failed");
        }
    }

    bool CanSee(VisibleCandidate candidate)
    {
        string path=Normalize(candidate.Path);
        if(!path.Equals(root,StringComparison.OrdinalIgnoreCase)&&
           !path.StartsWith(root.TrimEnd('\\')+"\\",StringComparison.OrdinalIgnoreCase))return false;
        var pins=new List<SafeFileHandle>();
        try {
            // Pin every ancestor from filesystem root; parent listing permission is
            // required so FILE_READ_ATTRIBUTES alone cannot reveal a hidden name.
            var chain=new List<string>();
            for(string? p=System.IO.Path.GetDirectoryName(path);p!=null;p=System.IO.Path.GetDirectoryName(p.TrimEnd('\\'))){chain.Add(p);if(p.Length<=3)break;}
            chain.Reverse();bool scopeSeen=false;
            foreach(var dir in chain) {
                var h=OpenMetadata(dir,true);pins.Add(h);
                var id=Identity(h);
                if(dir.TrimEnd('\\').Equals(root.TrimEnd('\\'),StringComparison.OrdinalIgnoreCase)){
                    if(id.Volume!=rootVolume||id.Id!=rootId)return false;scopeSeen=true;
                }
            }
            if(path.Equals(root,StringComparison.OrdinalIgnoreCase)) {
                using var scope=OpenMetadata(path,true);var id=Identity(scope);
                return id.Volume==rootVolume&&id.Id==rootId&&id.Volume==candidate.VolumeSerial&&id.Id==candidate.FileId;
            }
            if(!scopeSeen)return false;
            // Unknown kind: request attribute read then check type, reopening dirs
            // with LIST_DIRECTORY. No backup privilege semantics are requested.
            using var leaf=OpenMetadata(path,false);
            var info=Attributes(leaf);var actual=Identity(leaf);
            if((info&0x10)!=0){using var listing=OpenMetadata(path,true);var again=Identity(listing);if(again!=actual)return false;}
            return actual.Volume==candidate.VolumeSerial&&actual.Id==candidate.FileId;
        } finally {for(int i=pins.Count-1;i>=0;i--)pins[i].Dispose();}
    }

    static string Normalize(string path)
    {
        // First shipping contract: local drive paths only, no UNC, ADS or device namespace.
        if(path.Length<3||!char.IsAsciiLetter(path[0])||path[1]!=':'||path[2]!='\\'||path.AsSpan(2).IndexOf(':')>=0)throw Denied();
        var full=System.IO.Path.GetFullPath(path);
        if(!full.Equals(path,StringComparison.OrdinalIgnoreCase))throw Denied();
        return full.Length==3?full:full.TrimEnd('\\');
    }
    static SafeFileHandle OpenMetadata(string path,bool directory)
    {
        var h=CreateFileW(path,0x80u|(directory?1u:0u),3,IntPtr.Zero,3,0x02000000|0x00200000,IntPtr.Zero);
        if(h.IsInvalid){h.Dispose();throw Denied();}
        try{var attr=Attributes(h);if((attr&0x400)!=0||(directory&&(attr&0x10)==0))throw Denied();return h;}
        catch{h.Dispose();throw;}
    }
    static uint Attributes(SafeFileHandle h){if(!GetFileInformationByHandle(h,out var i))throw Denied();return i.Attr;}
    static (ulong Volume,UInt128 Id) Identity(SafeFileHandle h){if(!GetFileInformationByHandleEx(h,18,out var i,24))throw Denied();return(i.Volume,((UInt128)i.High<<64)|i.Low);}
    static Luid CheckToken(SafeAccessTokenHandle token,string expectedSid,bool impersonated)
    {
        using var identity=new WindowsIdentity(token.DangerousGetHandle());
        if(identity.User?.Value!=expectedSid)throw Denied();
        if(ReadInt(token,20)!=0)throw Denied(); // TokenElevation: ordinary token only
        if(impersonated&&(ReadInt(token,8)!=2||ReadInt(token,9)<2))throw Denied(); // impersonation / >= SecurityImpersonation
        if(!GetTokenStatistics(token,10,out var stats,(uint)Marshal.SizeOf<TokenStats>(),out _))throw Denied();
        return stats.AuthenticationId;
    }
    static int ReadInt(SafeAccessTokenHandle token,int cls){if(!GetTokenInt(token,cls,out int value,4,out _))throw Denied();return value;}
    void AssertProcessAlive(){if(WaitForSingleObject(process,0)!=258||!GetProcessTimes(process,out var c,out _,out _,out _)||c.Value!=creation)throw Denied();}
    static UnauthorizedAccessException Denied()=>new("ordinary_visibility_unverified");
    public void Dispose()=>process.Dispose();
    [StructLayout(LayoutKind.Sequential)] struct Luid { public uint Low;public int High; }
    [StructLayout(LayoutKind.Sequential)] struct Time {public uint Low,High;public ulong Value=>((ulong)High<<32)|Low;}
    [StructLayout(LayoutKind.Sequential)] struct TokenStats {public Luid TokenId,AuthenticationId;public long Expiration;public int Type,Level;public uint DynamicCharged,DynamicAvailable,GroupCount,PrivilegeCount;public Luid Modified;}
    [StructLayout(LayoutKind.Sequential)] struct Id {public ulong Volume,Low,High;}
    [StructLayout(LayoutKind.Sequential)] struct Info {public uint Attr;public Time C,A,W;public uint Volume,SizeHigh,SizeLow,Links,IdHigh,IdLow;}
    [DllImport("kernel32.dll",SetLastError=true)]static extern SafeProcessHandle OpenProcess(uint access,bool inherit,uint pid);
    [DllImport("kernel32.dll",SetLastError=true)]static extern uint WaitForSingleObject(SafeProcessHandle process,uint ms);
    [DllImport("kernel32.dll",EntryPoint="WaitForSingleObject",SetLastError=true)]static extern uint WaitForSingleObjectRaw(IntPtr process,uint ms);
    [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetProcessTimes(SafeProcessHandle p,out Time c,out Time e,out Time k,out Time u);
    [DllImport("kernel32.dll")]static extern IntPtr GetCurrentThread();
    [DllImport("advapi32.dll",SetLastError=true)]static extern bool OpenProcessToken(SafeProcessHandle p,uint access,out SafeAccessTokenHandle token);
    [DllImport("advapi32.dll",SetLastError=true)]static extern bool OpenThreadToken(IntPtr thread,uint access,bool self,out SafeAccessTokenHandle token);
    [DllImport("advapi32.dll",SetLastError=true)]static extern bool ImpersonateNamedPipeClient(SafePipeHandle pipe);
    [DllImport("advapi32.dll",SetLastError=true)]static extern bool RevertToSelf();
    [DllImport("advapi32.dll",EntryPoint="GetTokenInformation",SetLastError=true)]static extern bool GetTokenInt(SafeAccessTokenHandle t,int cls,out int value,uint size,out uint required);
    [DllImport("advapi32.dll",EntryPoint="GetTokenInformation",SetLastError=true)]static extern bool GetTokenStatistics(SafeAccessTokenHandle t,int cls,out TokenStats value,uint size,out uint required);
    [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetNamedPipeClientProcessId(SafePipeHandle p,out uint pid);
    [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]static extern SafeFileHandle CreateFileW(string path,uint access,uint share,IntPtr security,uint creation,uint flags,IntPtr template);
    [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandle(SafeFileHandle h,out Info i);
    [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandleEx(SafeFileHandle h,int cls,out Id i,uint size);
}
