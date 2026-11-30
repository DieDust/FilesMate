using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using Microsoft.Win32.SafeHandles;
namespace Lertaro.Core.DriveMonitoring;
// Creation only. Never changes the security descriptor of any existing object.
internal static class ProductPrivateOutput {
 [StructLayout(LayoutKind.Sequential)]struct SecurityAttributes { public uint Length;public IntPtr Descriptor;[MarshalAs(UnmanagedType.Bool)]public bool InheritHandle; }
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)] [return:MarshalAs(UnmanagedType.Bool)]static extern bool CreateDirectoryW(string path,ref SecurityAttributes attributes);
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]static extern SafeFileHandle CreateFileW(string path,uint access,uint share,IntPtr security,uint creation,uint flags,IntPtr template);
 internal sealed class Lease:IDisposable {
  readonly List<SafeFileHandle> handles=new();
  internal Lease(string parent){try{var chain=new Stack<string>();for(var d=new DirectoryInfo(parent);d!=null;d=d.Parent)chain.Push(d.FullName);foreach(var p in chain)Add(p);}catch{Dispose();throw;}}
  internal void Add(string path){var h=CreateFileW(path,0x80000000,3,IntPtr.Zero,3,0x02200000,IntPtr.Zero);if(h.IsInvalid){var code=Marshal.GetLastWin32Error();h.Dispose();throw new Win32Exception(code);}try{ProductNamespace.Identity(h,true);handles.Add(h);}catch{h.Dispose();throw;}}
  public void Dispose(){for(int i=handles.Count-1;i>=0;i--)handles[i].Dispose();handles.Clear();}
 }
 internal static Lease Create(string path,string nonce){
  RecoverableGenerationRetirement.RequireOrdinary();
  var full=ProductNamespace.LocalPath(path);var local=Path.GetFullPath(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData)).TrimEnd(Path.DirectorySeparatorChar)+"\\";
  var leaf=Path.GetFileName(full);
  if(full!=path||(!full.StartsWith(local,StringComparison.OrdinalIgnoreCase)&&!ProductSelectedOutput.Allows(full))||!Guid.TryParseExact(leaf,"N",out var id)||id==Guid.Empty||id.ToString("N")!=leaf)throw new InvalidDataException("private_output_path");
  if(!Guid.TryParseExact(nonce,"N",out var n)||n==Guid.Empty||n.ToString("N")!=nonce)throw new InvalidDataException("output_nonce");
  var pins=new Lease(Path.GetDirectoryName(full)!);
  try{
  using var user=WindowsIdentity.GetCurrent();var sid=user.User?.Value??throw new InvalidDataException("output_user_unavailable");
  var sd=new RawSecurityDescriptor($"O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
  var bytes=new byte[sd.BinaryLength];sd.GetBinaryForm(bytes,0);var held=GCHandle.Alloc(bytes,GCHandleType.Pinned);
  try{var sa=new SecurityAttributes{Length=(uint)Marshal.SizeOf<SecurityAttributes>(),Descriptor=held.AddrOfPinnedObject(),InheritHandle=false};
   if(!CreateDirectoryW(full,ref sa)){var error=Marshal.GetLastWin32Error();if(error is 183 or 80)throw new InvalidDataException("private_output_exists");throw new Win32Exception(error);}
  }finally{held.Free();}
  // Retain the directory and ancestor pins until caller finishes constructing the plan.
  // A post-create failure deliberately leaves this unique directory in place, never repairs/removes it.
  pins.Add(full);
  ProductOutputPrivacy.Require(full);
   var acl=new DirectoryInfo(full).GetAccessControl(AccessControlSections.Access|AccessControlSections.Owner);
   if(!acl.AreAccessRulesProtected)throw new InvalidDataException("private_output_unprotected");
   using(var f=new FileStream(Path.Combine(full,"OUTPUT-NONCE"),FileMode.CreateNew,FileAccess.Write,FileShare.None)){f.Write(Encoding.ASCII.GetBytes(nonce));f.Flush(true);}
   ProductOutputPrivacy.Require(full);return pins;
  }catch{pins.Dispose();throw;}
 }
}
