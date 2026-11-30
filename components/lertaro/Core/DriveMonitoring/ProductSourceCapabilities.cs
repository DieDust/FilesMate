using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using Microsoft.Win32.SafeHandles;
namespace Lertaro.Core.DriveMonitoring;

internal readonly record struct ProductFileIdentity(ulong Serial64,uint Serial32,UInt128 Id);
internal static class ProductNamespace {
 [StructLayout(LayoutKind.Sequential)]struct IdInfo{public ulong Volume,Low,High;}
 [StructLayout(LayoutKind.Sequential)]struct Info{public uint Attr;public System.Runtime.InteropServices.ComTypes.FILETIME C,A,W;public uint Volume,SizeHi,SizeLo,Links,IdHi,IdLo;}
 [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandle(SafeFileHandle h,out Info info);
 [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandleEx(SafeFileHandle h,int cls,out IdInfo info,uint bytes);
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]static extern bool GetVolumeNameForVolumeMountPointW(string mount,System.Text.StringBuilder guid,uint length);
 internal static ProductFileIdentity Identity(SafeFileHandle h,bool directory){if(!GetFileInformationByHandle(h,out var a)||!GetFileInformationByHandleEx(h,18,out var i,24))throw new Win32Exception(Marshal.GetLastWin32Error());if((a.Attr&0x400)!=0||((a.Attr&0x10)!=0)!=directory)throw new InvalidDataException("namespace_kind");return new(i.Volume,a.Volume,((UInt128)i.High<<64)|i.Low);}
 internal static string LocalPath(string path){if(!Path.IsPathFullyQualified(path)||path.Length<3||!char.IsAsciiLetter(path[0])||path[1]!=':'||path[2]!='\\'||path.AsSpan(2).IndexOf(':')>=0)throw new InvalidDataException("local_path_required");return Path.GetFullPath(path);}
 internal static string VolumeGuid(string root){var result=new System.Text.StringBuilder(128);if(!GetVolumeNameForVolumeMountPointW(root,result,128))throw new Win32Exception(Marshal.GetLastWin32Error());return result.ToString();}
 internal static ulong DecodeVolumeSerial(byte[] data,uint returned){if(returned<96||returned>data.Length)throw new InvalidDataException("ntfs_volume_data_size");return BitConverter.ToUInt64(data,0);}
 internal static void VerifySerial(ulong volumeSerial,ProductFileIdentity root,uint recordSerial){if(volumeSerial!=root.Serial64||root.Serial32!=recordSerial)throw new InvalidDataException("volume_serial_mismatch");}
 internal static void VerifyVolumeHandle(SafeFileHandle volume,ProductFileIdentity root,uint recordSerial){var bytes=new byte[96];if(!Win32Api.DeviceIoControl(volume,Win32Api.FSCTL_GET_NTFS_VOLUME_DATA,IntPtr.Zero,0,bytes,96,out var returned,IntPtr.Zero))throw new Win32Exception(Marshal.GetLastWin32Error());VerifySerial(DecodeVolumeSerial(bytes,returned),root,recordSerial);}
 internal sealed class Pins:IDisposable {
 readonly List<SafeFileHandle> handles=new();internal SafeFileHandle Leaf=>handles[^1];
 internal Pins(string path,bool directory){path=LocalPath(path);try{var chain=new List<string>();for(string? p=Path.GetDirectoryName(path.TrimEnd('\\'));p!=null;p=Path.GetDirectoryName(p.TrimEnd('\\'))){chain.Add(p);if(p.Length<=3)break;}chain.Reverse();foreach(var p in chain)Add(p,true);Add(path,directory);}catch{Dispose();throw;}}
 void Add(string path,bool directory){var h=Win32Api.CreateFileW(path,0,directory?3u:1u,IntPtr.Zero,3,0x02000000|0x00200000,IntPtr.Zero);if(h.IsInvalid){var code=Marshal.GetLastWin32Error();h.Dispose();throw new Win32Exception(code);}try{Identity(h,directory);handles.Add(h);}catch{h.Dispose();throw;}}
 public void Dispose(){for(int i=handles.Count-1;i>=0;i--)handles[i].Dispose();handles.Clear();}
 }
}

// Captured by the ORDINARY launcher after it creates a dedicated directory and nonce file.
// It is separate from SourceRecord, authenticated in the launch exchange, never from a query.
internal sealed record ProductOutputBinding(string Path,ulong Serial64,UInt128 FileId,string Nonce);
internal sealed class ProductOutputCapability:IDisposable {
 readonly Action<Action> ordinary;readonly ProductNamespace.Pins pins;readonly ProductPrivateOutput.Lease lease;readonly string directory;
 int disposed;bool snapshotBudget,retainedBudget;SafeFileHandle? writerLease;
 ProductOutputCapability(Action<Action> ordinary,ProductNamespace.Pins pins,ProductPrivateOutput.Lease lease,string directory){this.ordinary=ordinary;this.pins=pins;this.lease=lease;this.directory=directory;}
 internal static ProductOutputBinding CaptureOrdinary(string path,string nonce){if(nonce.Length!=32||!nonce.All(Uri.IsHexDigit))throw new InvalidDataException("output_nonce");using var pins=new ProductNamespace.Pins(path,true);var id=ProductNamespace.Identity(pins.Leaf,true);using var markerPins=new ProductNamespace.Pins(System.IO.Path.Combine(path,"OUTPUT-NONCE"),false);using var marker=new FileStream(System.IO.Path.Combine(path,"OUTPUT-NONCE"),FileMode.Open,FileAccess.Read,FileShare.Read);if(marker.Length!=32)throw new InvalidDataException("output_nonce");using var reader=new StreamReader(marker,System.Text.Encoding.ASCII);if(reader.ReadToEnd()!=nonce)throw new InvalidDataException("output_nonce");return new(ProductNamespace.LocalPath(path),id.Serial64,id.Id,nonce);}
 internal static ProductOutputCapability Bind(ProductOutputBinding expected,Action<Action> ordinary,long? snapshotWriteBudgetBytes=null,long? volumeFreeReserveBytes=null,string? budgetSourceId=null,bool retained=false)
 {
  ProductNamespace.Pins? pins=null;
  ProductPrivateOutput.Lease? lease=null;
  SafeFileHandle? writer=null;
  bool budget=false;
  try
  {
   ordinary(()=>{
    lease=new(expected.Path);
    var actual=CaptureOrdinary(expected.Path,expected.Nonce);
    if(actual!=expected)throw new InvalidDataException("output_identity_changed");
    pins=new(expected.Path,true);
    var id=ProductNamespace.Identity(pins.Leaf,true);
    if(id.Serial64!=expected.Serial64||id.Id!=expected.FileId)throw new InvalidDataException("output_identity_changed");
    budget=ProductSnapshotBudget.Bind(expected.Path,snapshotWriteBudgetBytes,volumeFreeReserveBytes,budgetSourceId);
    if(retained)writer=ProductCommitNamespace.WriterLease(expected.Path);
    var proof=System.IO.Path.Combine(expected.Path,Guid.NewGuid().ToString("N")+".write-proof");
    using var file=new FileStream(proof,FileMode.CreateNew,FileAccess.Write,FileShare.None,4096,FileOptions.DeleteOnClose);
    file.WriteByte(1);file.Flush(true);
   });
   return new(ordinary,pins!,lease!,expected.Path){snapshotBudget=budget,retainedBudget=retained,writerLease=writer};
  }
  catch
  {
   writer?.Dispose();
   try{pins?.Dispose();}finally{lease?.Dispose();}
   throw;
  }
 }
 internal void PreflightBuild(){if(Volatile.Read(ref disposed)!=0)throw new ObjectDisposedException(nameof(ProductOutputCapability));if(!snapshotBudget)return;ordinary(()=>{ProductNamespace.Identity(pins.Leaf,true);ProductSnapshotBudget.PreflightBuild(directory);});}
 internal ProductRetirementScheduler.Report Maintain(CancellationToken cancel){ProductRetirementScheduler.Report report=new("not_started");try{if(Volatile.Read(ref disposed)!=0)return new("closed");ordinary(()=>{ProductNamespace.Identity(pins.Leaf,true);report=ProductRetirementScheduler.Run(directory,cancel);});}catch(Exception e){report=new("deferred_"+e.GetType().Name);}return report;}
 internal void Run(Action action){if(Volatile.Read(ref disposed)!=0)throw new ObjectDisposedException(nameof(ProductOutputCapability));ordinary(()=>{ProductNamespace.Identity(pins.Leaf,true);using var writeScope=new ProductSnapshotWriteScope(directory,snapshotBudget,retainedBudget);action();});}
 internal string Allocate(){if(Volatile.Read(ref disposed)!=0)throw new ObjectDisposedException(nameof(ProductOutputCapability));return System.IO.Path.Combine(directory,Guid.NewGuid().ToString("N")+".idx");}
 public void Dispose(){if(Interlocked.Exchange(ref disposed,1)==0){writerLease?.Dispose();try{pins.Dispose();}finally{lease.Dispose();}}}
}
