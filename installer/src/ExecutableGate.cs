using System;using System.IO;using System.Text;using System.Linq;using System.Collections.Generic;using System.ComponentModel;using System.Runtime.InteropServices;using System.Security.Cryptography;using System.Security.AccessControl;using Microsoft.Win32.SafeHandles;
namespace FilesMate.Setup {
 // Transaction-owned file sharing gate. No ACL broadening, process kill or system setting.
 // Unsupported FileRenameInfoEx fails closed; never fall back to unlock-then-replace.
 internal sealed class ExecutableGate:IDisposable {
  sealed class Entry {internal FileStream Stream;internal string Hash;}
  readonly System.Threading.Mutex mutex;bool ownsMutex;
  internal ExecutableGate(string target){string key=SetupCore.Sha256(Encoding.UTF8.GetBytes(Path.GetFullPath(target).TrimEnd('\\').ToUpperInvariant()));mutex=new System.Threading.Mutex(false,"Local\\FilesMate.Install."+key);try{ownsMutex=mutex.WaitOne(0);}catch(System.Threading.AbandonedMutexException){ownsMutex=true;}if(!ownsMutex){mutex.Dispose();throw new IOException("Another installer is updating this target.");}}
  [StructLayout(LayoutKind.Sequential)]struct Info {public uint Attr;public System.Runtime.InteropServices.ComTypes.FILETIME Created,Accessed,Written;public uint Volume,SizeHigh,SizeLow,Links,IndexHigh,IndexLow;}
  [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandle(SafeFileHandle h,out Info info);
  static void SameNamedFile(string path,FileStream held){using(var named=CreateFile(path,0,7,IntPtr.Zero,3,0x00200000,IntPtr.Zero)){Info a,b;if(named.IsInvalid||!GetFileInformationByHandle(named,out a)||!GetFileInformationByHandle(held.SafeFileHandle,out b)||(a.Attr&0x400)!=0||a.Volume!=b.Volume||a.IndexHigh!=b.IndexHigh||a.IndexLow!=b.IndexLow)throw new IOException("Executable path identity changed during installation: "+path);}}
  readonly Dictionary<string,Entry> current=new Dictionary<string,Entry>(StringComparer.OrdinalIgnoreCase);
  readonly List<FileStream> held=new List<FileStream>();
  readonly Dictionary<string,FileSecurity> security=new Dictionary<string,FileSecurity>(StringComparer.OrdinalIgnoreCase);
  [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]static extern SafeFileHandle CreateFile(string path,uint access,uint share,IntPtr security,uint create,uint flags,IntPtr template);
  [DllImport("kernel32.dll",SetLastError=true)]static extern bool SetFileInformationByHandle(SafeFileHandle handle,int info,byte[] buffer,uint length);
  internal static bool IsExecutable(string path){return path.EndsWith(".exe",StringComparison.OrdinalIgnoreCase);}
  static string Digest(FileStream f){f.Position=0;using(var h=SHA256.Create()){string s=BitConverter.ToString(h.ComputeHash(f)).Replace("-","").ToLowerInvariant();f.Position=0;return s;}}
  // A read-only preflight can ask Windows for the same exclusion used by
  // the transaction, without writing bytes or changing permissions.
  private static SafeFileHandle OpenForExclusion(string path)
  {
   return CreateFile(path, 0xc0010000, 4, IntPtr.Zero, 3, 0x80, IntPtr.Zero);
  }
  internal static int ProbeIdle(string path, ExecutableGate transaction)
  {
   Entry entry;
   if (transaction != null && transaction.current.TryGetValue(path, out entry))
   {
    SameNamedFile(path, entry.Stream);
    return 0;
   }
   SetupCore.EnsureNoReparsePointsInExistingPath(path);
   using (var handle = OpenForExclusion(path))
   {
    if (!handle.IsInvalid) return 0;
    int error = Marshal.GetLastWin32Error();
    return error == 2 || error == 3 ? 0 : error;
   }
  }
  FileStream Hold(string p,string expected){SetupCore.EnsureNoReparsePointsInExistingPath(p);var handle=OpenForExclusion(p);if(handle.IsInvalid){int e=Marshal.GetLastWin32Error();handle.Dispose();throw new IOException("Executable is running or cannot be exclusively gated: "+p,new Win32Exception(e));}FileStream f=null;try{f=new FileStream(handle,FileAccess.ReadWrite);if(!String.Equals(Digest(f),expected,StringComparison.OrdinalIgnoreCase))throw new IOException("Executable changed before its launch gate was acquired: "+p);held.Add(f);return f;}catch{if(f!=null)f.Dispose();else handle.Dispose();throw;}}
  internal void Acquire(string p,string expected){if(!IsExecutable(p))return;security[p]=File.GetAccessControl(p,AccessControlSections.Access|AccessControlSections.Owner|AccessControlSections.Group);current.Add(p,new Entry{Stream=Hold(p,expected),Hash=expected});}
  internal string Hash(string p){Entry e;return current.TryGetValue(p,out e)?VerifiedHash(p,e):SetupCore.Sha256File(p);}
  static string VerifiedHash(string p,Entry e){SameNamedFile(p,e.Stream);return Digest(e.Stream);}
  internal void Publish(string temp,string destination,string expected){
   if(!IsExecutable(destination))throw new IOException("Gate publication requires an executable destination.");
   Entry existing;bool replace=current.TryGetValue(destination,out existing);if(replace)SameNamedFile(destination,existing.Stream);else if(File.Exists(destination))throw new IOException("Ungated executable appeared during transaction: "+destination);
   FileSecurity acl;if(security.TryGetValue(destination,out acl))File.SetAccessControl(temp,acl); // exact prior owner/group/DACL, not a new access grant
   var f=Hold(temp,expected);Rename(f,destination,replace);current[destination]=new Entry{Stream=f,Hash=expected};
  }
  static void Rename(FileStream f,string destination,bool replace){if(IntPtr.Size!=8)throw new IOException("Atomic executable gate requires supported 64-bit Windows.");byte[] name=Encoding.Unicode.GetBytes(Path.GetFullPath(destination));byte[] data=new byte[20+name.Length+2];Buffer.BlockCopy(BitConverter.GetBytes(replace?3u:0u),0,data,0,4);Buffer.BlockCopy(BitConverter.GetBytes(name.Length),0,data,16,4);Buffer.BlockCopy(name,0,data,20,name.Length);if(!SetFileInformationByHandle(f.SafeFileHandle,22,data,(uint)data.Length))throw new IOException("Locked atomic executable publication is unsupported or failed.",new Win32Exception(Marshal.GetLastWin32Error()));}
  internal void Remove(string path){Entry e;if(!current.TryGetValue(path,out e))throw new IOException("Ungated executable removal refused.");SameNamedFile(path,e.Stream);File.Delete(path);current.Remove(path);}
  internal List<string> WithholdOnIncompleteRollback(){var errors=new List<string>();foreach(var pair in current.ToArray()){try{if(File.Exists(pair.Key)){SameNamedFile(pair.Key,pair.Value.Stream);string recovery=pair.Key+".fm-recovery-"+Guid.NewGuid().ToString("N")+".disabled";Rename(pair.Value.Stream,recovery,false);current.Remove(pair.Key);errors.Add("Executable withheld for recovery: "+recovery);}}catch(Exception e){errors.Add("Could not withhold "+pair.Key+": "+e.Message);}}return errors;}
  public void Dispose(){for(int i=held.Count-1;i>=0;i--)held[i].Dispose();held.Clear();if(ownsMutex){mutex.ReleaseMutex();ownsMutex=false;}mutex.Dispose();}
 }
}
