using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
namespace Lertaro.Core.DriveMonitoring;
internal static class ProductCommitNamespace {
 internal const string CommitName="current.source.json", GateName="writer.lock";
 [StructLayout(LayoutKind.Sequential)]struct Tags{internal uint Attributes,Tag;}
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]static extern SafeFileHandle CreateFileW(string path,uint access,uint share,IntPtr security,uint creation,uint flags,IntPtr template);
 [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandleEx(SafeFileHandle h,int cls,out Tags info,uint size);
 [DllImport("kernel32.dll")]static extern uint GetFileType(SafeFileHandle h);
 static SafeFileHandle Open(string path,uint access,uint share,uint creation,bool directory){
  var h=CreateFileW(path,access,share,IntPtr.Zero,creation,0x02200000,IntPtr.Zero);
  if(h.IsInvalid){int error=Marshal.GetLastWin32Error();h.Dispose();throw new IOException("commit_open_failed",new System.ComponentModel.Win32Exception(error));}
  try{if(GetFileType(h)!=1||!GetFileInformationByHandleEx(h,9,out var info,8)||((info.Attributes&0x10)!=0)!=directory||(info.Attributes&0x400)!=0)throw new InvalidDataException("commit_namespace_kind");return h;}catch{h.Dispose();throw;}
 }
 internal static FileStream PinFile(string path){var h=Open(path,0x80000000,1,3,false);try{return new FileStream(h,FileAccess.Read);}catch{h.Dispose();throw;}}
 internal static SafeFileHandle WriterLease(string root)=>Open(Path.Combine(root,"session-writer.lock"),0xC0000000,0,4,false);
 internal sealed class Parents:IDisposable{
  readonly List<SafeFileHandle> held=new();internal Parents(string root){try{var chain=new Stack<string>();for(var d=new DirectoryInfo(Path.GetFullPath(root));d!=null;d=d.Parent)chain.Push(d.FullName);foreach(var p in chain)held.Add(Open(p,0,3,3,true));}catch{Dispose();throw;}}
  public void Dispose(){for(int i=held.Count-1;i>=0;i--)held[i].Dispose();held.Clear();}
 }
 // Reader does not create lock or any files. Publisher uses create=true only in an approved output capability.
 internal static FileStream Gate(string root,bool create,CancellationToken cancel)=>GateAt(Path.Combine(root,GateName),create,cancel);
 internal static FileStream StorageGate(string root)=>GateAt(Path.Combine(root,"index-storage.lock"),true,CancellationToken.None);
 static FileStream GateAt(string path,bool create,CancellationToken cancel){var end=Environment.TickCount64+2000;while(true){cancel.ThrowIfCancellationRequested();try{var h=Open(path,0xC0000000,0,create?4u:3u,false);try{return new FileStream(h,FileAccess.ReadWrite);}catch{h.Dispose();throw;}}catch(IOException e)when(e.InnerException is System.ComponentModel.Win32Exception w && (w.NativeErrorCode==32||w.NativeErrorCode==33)&&Environment.TickCount64<end){if(cancel.WaitHandle.WaitOne(10))cancel.ThrowIfCancellationRequested();}}}
}
