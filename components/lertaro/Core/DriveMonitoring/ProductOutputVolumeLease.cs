using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
namespace Lertaro.Core.DriveMonitoring;
// Non-owning pin only: the ordinary desktop's dedicated thread owns the mutex.
// Never create or acquire it here. Parent death leaves the old object abandoned
// until every helper's actual resource lifetime has ended.
internal static class ProductOutputVolumeLease {
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]static extern SafeWaitHandle OpenMutexW(uint access,bool inherit,string name);
 internal static string Name(ulong serial)=>$"Global\\FilesMate-IndexOutput-v1-{serial:x16}";
 internal static IDisposable Open(ulong serial){var h=OpenMutexW(0x00100000,false,Name(serial));if(h.IsInvalid){var code=Marshal.GetLastWin32Error();h.Dispose();throw new IOException("output_volume_lease_missing",new Win32Exception(code));}return h;}
 [DllImport("kernel32.dll",SetLastError=true)]static extern SafeProcessHandle OpenProcess(uint access,bool inherit,uint pid);
 [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetProcessTimes(SafeProcessHandle h,out ulong created,out ulong exit,out ulong kernel,out ulong user);
 [DllImport("kernel32.dll")]static extern uint WaitForSingleObject(SafeProcessHandle h,uint millis);
 internal static IDisposable OpenForCapture(ulong serial,uint? pid,ulong? creation){if(pid is null or 0||creation is null or 0)throw new InvalidDataException("output_lease_parent_required");var parent=OpenProcess(0x00101000,false,pid.Value);IDisposable? pin=null;try{void Check(){if(parent.IsInvalid||WaitForSingleObject(parent,0)!=258||!GetProcessTimes(parent,out var actual,out _,out _,out _)||actual!=creation.Value)throw new InvalidDataException("output_lease_parent_changed");}Check();pin=Open(serial);Check();return new CapturePin(pin,parent);}catch{pin?.Dispose();parent.Dispose();throw;}}
 sealed class CapturePin:IDisposable{readonly IDisposable mutex,parent;internal CapturePin(IDisposable mutex,IDisposable parent){this.mutex=mutex;this.parent=parent;}public void Dispose(){mutex.Dispose();parent.Dispose();}}
}
