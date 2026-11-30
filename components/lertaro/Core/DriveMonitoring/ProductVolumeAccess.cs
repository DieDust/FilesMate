using System.ComponentModel;
using Microsoft.Win32.SafeHandles;
using Lertaro.Core.Indexer.Mft;
using Lertaro.Core.Indexer.Usn;
namespace Lertaro.Core.DriveMonitoring;
// Internal compiled dependency injection only. No IPC/record field selects a backend.
internal abstract class ProductVolumeAccess:IDisposable {
 internal abstract UsnJournalInfo Query();
 internal abstract void Verify(ProductFileIdentity root,uint serial32);
 internal abstract UsnDriveIndexResult Scan(string drive,UInt128 root,UsnJournalInfo journal,Action<int,int> progress,CancellationToken cancel);
 internal abstract void Bind(UsnMonitor monitor,ProductFileIdentity root,uint serial32,Func<bool> rootStillValid);
 public abstract void Dispose();
 internal static ProductVolumeAccess OpenNative(string guid)=>new Native(guid);
 sealed class Native:ProductVolumeAccess {
 SafeFileHandle? handle;
 internal Native(string guid){handle=Win32Api.CreateFileW(guid.TrimEnd('\\'),Win32Api.GENERIC_READ,Win32Api.FILE_SHARE_READ|Win32Api.FILE_SHARE_WRITE,IntPtr.Zero,Win32Api.OPEN_EXISTING,0,IntPtr.Zero);if(handle.IsInvalid){var code=System.Runtime.InteropServices.Marshal.GetLastWin32Error();handle.Dispose();handle=null;throw new Win32Exception(code);}}
 internal override UsnJournalInfo Query()=>ProductLiveSourceFactory.QueryStrict(handle!);
 internal override void Verify(ProductFileIdentity root,uint serial32)=>ProductNamespace.VerifyVolumeHandle(handle!,root,serial32);
 internal override UsnDriveIndexResult Scan(string drive,UInt128 root,UsnJournalInfo journal,Action<int,int> progress,CancellationToken cancel)=>MftIndexScanner.ScanDrive(drive,handle!,root,journal.JournalId,journal.NextUsn,progress,cancel,compactProductRows:true)??throw new InvalidDataException("scanner_failed");
 internal override void Bind(UsnMonitor monitor,ProductFileIdentity root,uint serial32,Func<bool> rootStillValid){var transfer=handle??throw new InvalidOperationException("volume_already_transferred");monitor.BindReadOnlyHandle(transfer,h=>{ProductNamespace.VerifyVolumeHandle(h,root,serial32);return rootStillValid();});handle=null;}
 public override void Dispose(){Interlocked.Exchange(ref handle,null)?.Dispose();}
 }
}
